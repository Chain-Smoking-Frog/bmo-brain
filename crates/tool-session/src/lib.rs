//! What the brain's two tools share (docs/boundary-api.md, 「Its tool」 and 「The memory tool」): the call the tool
//! host hands an executable on standard input and the answer it writes on standard output, the brain the call
//! reaches through the data root's env file and key file, and the agent's brain there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bmo_brain_client::{BrainClient, BrainKind, BrainsQuery, SubjectKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The protocol version the tool speaks.
pub const PROTOCOL: u32 = 1;

/// The variables the tool reads: the data root, and the run's agent and room.
pub const DATA_ROOT_VARIABLE: &str = "BMO_DATA_DIR";
pub const AGENT_VARIABLE: &str = "BMO_RUN_AGENT";
pub const CHAT_VARIABLE: &str = "BMO_RUN_CHAT";
/// The env file under the data root the brain's `tool-env` verb writes, and its variables.
pub const ENV_FILE: &str = "env/brain.env";
pub const ADDRESS_VARIABLE: &str = "BRAIN_ADDRESS";
pub const TOKEN_VARIABLE: &str = "BRAIN_TOKEN";

/// The key file under the data root the tool presents to the brain. The tool runs inside a session of the tool
/// host, a process of the agency unit, so it calls under that unit's key (`env/identity/agency.token`).
pub const KEY_FILE: &str = "env/identity/agency.token";

/// What the host hands the executable.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handed {
  pub protocol: u32,
  pub kind: String,
  #[serde(default)]
  pub entry: String,
  #[serde(default)]
  pub arguments: Value,
  #[serde(default)]
  pub session: Session,
}

/// The parts of the session record the tools read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
  #[serde(default)]
  pub holder_name: String,
  #[serde(default)]
  pub capabilities: Vec<String>,
  #[serde(default)]
  pub variables: BTreeMap<String, String>,
  #[serde(default)]
  pub labels: Labels,
}

/// The labels of the session record the tools read.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Labels {
  /// The folder of the session's place, whose `run.json` names the run in progress.
  #[serde(default)]
  pub place: Option<PathBuf>,
}

impl Session {
  /// A variable of the send the call is made in: the one of the run the record's place names, none for a person's
  /// send, else the record's own; a blank one is none.
  pub fn run_variable(&self, name: &str) -> Option<String> {
    let named = |value: &String| !value.trim().is_empty();
    let placed = self.labels.place.as_ref().and_then(|place| {
      let run: Value = serde_json::from_slice(&std::fs::read(place.join("run.json")).ok()?).ok()?;

      if run.get("person").and_then(Value::as_bool) == Some(true) {
        return None;
      }

      run.get("env")?.get(name)?.as_str().map(str::to_owned)
    });

    placed.filter(named).or_else(|| self.variables.get(name).cloned().filter(named))
  }
}

impl Handed {
  /// The entry the call names, one of the tool's own; an error for anything else the host hands.
  pub fn entry_among(&self, entries: &[&str]) -> Result<&str, String> {
    if self.protocol != PROTOCOL {
      return Err(format!("the tool speaks protocol {PROTOCOL}, and was handed {}", self.protocol));
    }
    if self.kind != "call" {
      return Err(format!("the tool answers calls alone, not {}", self.kind));
    }
    let name = self.entry.rsplit('/').next().unwrap_or(&self.entry);
    if !entries.contains(&name) {
      return Err(format!("the tool holds no entry {}", self.entry));
    }
    Ok(name)
  }
}

/// A tool result.
#[derive(Clone, Debug, Serialize)]
pub struct Answer {
  pub content: Vec<Value>,
  #[serde(rename = "isError")]
  pub is_error: bool,
  #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
  pub structured: Option<Value>,
}

impl Answer {
  pub fn structured(value: Value) -> Self {
    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
    Self {
      content: vec![json!({ "type": "text", "text": text })],
      is_error: false,
      structured: Some(value),
    }
  }

  /// A success whose text is the caller's own words, beside the structured value.
  pub fn with_text(text: impl Into<String>, value: Value) -> Self {
    Self {
      content: vec![json!({ "type": "text", "text": text.into() })],
      is_error: false,
      structured: Some(value),
    }
  }

  pub fn refusal(text: impl Into<String>) -> Self {
    Self {
      content: vec![json!({ "type": "text", "text": text.into() })],
      is_error: true,
      structured: None,
    }
  }
}

/// A variable of this process's environment, else of the env file's lines.
pub fn variable(name: &str, file: &[(String, String)]) -> Option<String> {
  std::env::var(name)
    .ok()
    .or_else(|| file.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()))
    .map(|value| value.trim().to_owned())
    .filter(|value| !value.is_empty())
}

/// The `KEY=value` lines of an env file, none where there is no such file.
pub fn env_lines(path: &Path) -> Vec<(String, String)> {
  std::fs::read_to_string(path)
    .map(|text| {
      text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect()
    })
    .unwrap_or_default()
}

/// The key the unit stands under, read from the data root's key file; none where there is no such file or it is
/// empty.
pub fn unit_key(root: &Path) -> Option<String> {
  std::fs::read_to_string(root.join(KEY_FILE))
    .ok()
    .map(|key| key.trim().to_owned())
    .filter(|key| !key.is_empty())
}

/// The brain the call reaches, from the tool's environment or the data root's env file.
pub fn brain_at(session: &Session) -> Result<BrainClient, String> {
  let root = data_root(session);
  let file = root.as_deref().map(|root| env_lines(&root.join(ENV_FILE))).unwrap_or_default();
  let missing = |name: &str| match &root {
    Some(root) => format!("no {name} in this tool's environment or in {}", root.join(ENV_FILE).display()),
    None => format!(
      "no {name} in this tool's environment, and no data root to read {ENV_FILE} under: neither {DATA_ROOT_VARIABLE} nor HOME is set"
    ),
  };
  let address = variable(ADDRESS_VARIABLE, &file).ok_or_else(|| missing(ADDRESS_VARIABLE))?;
  // The unit's key where the data root holds one, with the token the env file or the environment gives behind it for
  // a brain still on a release that knows no key; else that token alone.
  let old = variable(TOKEN_VARIABLE, &file);
  let (token, fallback) = match root.as_deref().and_then(unit_key) {
    Some(key) => (key, old),
    None => (old.ok_or_else(|| missing(TOKEN_VARIABLE))?, None),
  };
  BrainClient::new(&address, token).map(|client| client.with_fallback(fallback))
}

/// The data root: the record's `BMO_DATA_DIR`, else this process's, else the deployment's conventional one under
/// the home the host passes through; none where neither variable nor `HOME` is set.
pub fn data_root(session: &Session) -> Option<PathBuf> {
  let set = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
  session
    .variables
    .get(DATA_ROOT_VARIABLE)
    .and_then(|root| set(root))
    .or_else(|| std::env::var(DATA_ROOT_VARIABLE).ok().and_then(|root| set(&root)))
    .map(PathBuf::from)
    .or_else(|| {
      std::env::var("HOME")
        .ok()
        .and_then(|home| set(&home))
        .map(|home| PathBuf::from(home).join(".local/share/bmo/data"))
    })
}

/// The run's room, where the run has one; room `0` is no room.
pub fn room_of(session: &Session) -> Option<String> {
  session.run_variable(CHAT_VARIABLE).filter(|room| room != "0")
}

/// The agent's brain: the one brain registered for the agent's key.
pub async fn brain_id(client: &BrainClient, agent: &str) -> Result<i64, String> {
  let page = client
    .brains(&BrainsQuery {
      kind: Some(BrainKind::Agent),
      agent_key: Some(agent.to_owned()),
      limit: Some(2),
      ..Default::default()
    })
    .await
    .map_err(|why| why.to_string())?;
  match page.items.as_slice() {
    [brain] => Ok(brain.id),
    [] => Err(format!("the agent {agent:?} has no brain")),
    _ => Err(format!("the agent {agent:?} has more than one brain; the tool cannot choose")),
  }
}

/// The subject of one kind and key.
pub fn subject(kind: &str, key: &str) -> SubjectKey {
  SubjectKey {
    kind: kind.to_owned(),
    key: key.to_owned(),
  }
}

/// The one request on standard input answered on standard output; the exit code. A failure is said on standard
/// error under the tool's name.
pub async fn answer_standard_io(
  tool: &str,
  answer: impl AsyncFnOnce(Handed) -> Result<Answer, String>,
) -> std::process::ExitCode {
  let handed: Result<Handed, String> = serde_json::from_reader(std::io::stdin().lock())
    .map_err(|why| format!("the request did not read: {why}"));
  let said = match handed {
    Ok(handed) => answer(handed).await,
    Err(why) => Err(why),
  };
  match said.and_then(|answer| {
    serde_json::to_writer(std::io::stdout().lock(), &answer)
      .map_err(|why| format!("the answer could not be written: {why}"))
  }) {
    Ok(()) => std::process::ExitCode::SUCCESS,
    Err(why) => {
      eprintln!("{tool}: {why}");
      std::process::ExitCode::FAILURE
    }
  }
}
