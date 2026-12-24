//! `bmo-brain holder declare <file>` and `holder withdraw <key>` (docs/boundary-api.md, 「Declarations and
//! holders」): a service's standing set read from a TOML file in its own repository and stood through the brain's
//! routes, at the address and with the token the data root's env file holds, the file the brain's tool reads.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bmo_brain_client::{BrainClient, ClientFailure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};

use crate::tool_env::{ADDRESS_VARIABLE, ENV_FILE, TOKEN_VARIABLE};

// Outlasts the restart a brain's own deployment makes, several times over.
const UNANSWERED_LIMIT: Duration = Duration::from_secs(60);
// Short beside a restart, so a step goes on soon after the brain is back.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// A holder's set as its file declares it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HolderFile {
  pub held_by: String,
  #[serde(rename = "memory", default)]
  pub memories: Vec<HeldMemory>,
}

/// One row of a holder's set.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldMemory {
  pub key: String,
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  pub recall_condition: Option<String>,
  pub importance: Option<i64>,
  pub situations: Option<Vec<String>>,
  pub matters: Option<Vec<String>>,
  pub always: Option<bool>,
}

impl HolderFile {
  /// The body `POST /declarations` takes.
  pub fn declaration(&self) -> Value {
    let memories: Vec<Value> = self
      .memories
      .iter()
      .map(|memory| {
        let mut row = json!({
          "key": memory.key,
          "type": memory.kind,
          "text": memory.text,
        });

        if let Some(condition) = &memory.recall_condition {
          row["recallCondition"] = json!(condition);
        }
        if let Some(situations) = &memory.situations {
          row["situations"] = json!(situations);
        }
        if let Some(matters) = &memory.matters {
          row["matters"] = json!(matters);
        }
        if let Some(always) = memory.always {
          row["always"] = json!(always);
        }

        if let Some(importance) = memory.importance {
          row["importance"] = importance.into();
        }

        row
      })
      .collect();

    json!({ "heldBy": self.held_by, "memories": memories })
  }
}

/// Where the brain stands and the token it takes, as the data root's env file holds them; none where the file
/// does not stand.
pub struct Reach {
  pub address: String,
  pub token: String,
}

/// The data root: the one `BMO_DATA_DIR` names, else the conventional one under `HOME`; refused where neither is set.
pub fn data_root() -> Result<PathBuf, String> {
  let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
  set("BMO_DATA_DIR")
    .or_else(|| set("HOME").map(|home| home.join(".local/share/bmo/data")))
    .ok_or_else(|| "no data root: neither BMO_DATA_DIR nor HOME is set".to_owned())
}

/// The brain's reach read off the env file under `root`, each line's key before its first `=` and its value
/// verbatim after it; none where the file does not stand. A file that stands but does not read, or names either
/// value nowhere, is refused naming what is missing.
pub fn reach(root: &Path) -> Result<Option<Reach>, String> {
  let path = root.join(ENV_FILE);
  let text = match std::fs::read_to_string(&path) {
    Ok(text) => text,
    Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
    Err(why) => return Err(format!("{} does not read: {why}", path.display())),
  };
  let value = |name: &str| {
    text
      .lines()
      .find_map(|line| {
        line
          .split_once('=')
          .filter(|(key, _)| key.trim() == name)
          .map(|(_, value)| value.to_owned())
      })
      .ok_or_else(|| format!("{} names no {name}", path.display()))
  };

  Ok(Some(Reach {
    address: value(ADDRESS_VARIABLE)?.trim_end_matches('/').to_owned(),
    token: value(TOKEN_VARIABLE)?,
  }))
}

/// What a step came to: the line it prints and its exit code.
pub struct Outcome {
  pub line: String,
  pub code: u8,
}

fn said(line: impl Into<String>, code: u8) -> Outcome {
  Outcome {
    line: line.into(),
    code,
  }
}

/// What a holder presents to the brain: the key of its own unit where the data root holds one (`env/identity`), which
/// the brain admits for that holder's set alone, else the token the env file holds, the one a unit without a key
/// still calls under.
pub fn bearer(root: &Path, holder: &str, reach: &Reach) -> String {
  crate::chain::holder_key(root, holder).unwrap_or_else(|| reach.token.clone())
}

/// The token a call goes once more under where the brain refuses the holder's key: the env file's, which a release
/// that takes no key still knows; none where the holder presents that token already.
pub fn fallback(root: &Path, holder: &str, reach: &Reach) -> Option<String> {
  crate::chain::holder_key(root, holder).map(|_| reach.token.clone())
}

// The brain's client at the reach presenting `bearer`, with `fallback` behind it, or the line saying why none
// stands.
fn client(
  reach: &Reach,
  bearer: String,
  fallback: Option<String>,
  verb: &str,
) -> Result<BrainClient, Outcome> {
  BrainClient::new(&reach.address, bearer)
    .map(|client| client.with_fallback(fallback))
    .map_err(|why| said(format!("holder {verb}: the brain's address does not read: {why}"), 1))
}

// The call made as the holder, again while nothing answers it and the limit has not passed, each time through a
// new client: the road to the brain is chosen as a client is built.
async fn asked<T>(
  root: &Path,
  holder: &str,
  reach: &Reach,
  verb: &str,
  call: impl AsyncFn(BrainClient) -> Result<T, ClientFailure>,
) -> Result<Result<T, ClientFailure>, Outcome> {
  let started = Instant::now();
  let mut waiting_said = false;

  loop {
    let client = client(reach, bearer(root, holder, reach), fallback(root, holder, reach), verb)?;

    match call(client).await {
      Err(why @ ClientFailure::Unreachable(_)) if started.elapsed() < UNANSWERED_LIMIT => {
        if !waiting_said {
          waiting_said = true;
          eprintln!("holder {verb}: {why}; asking again for up to {}s", UNANSWERED_LIMIT.as_secs());
        }
        sleep(ASK_AGAIN_AFTER).await;
      }
      answer => return Ok(answer),
    }
  }
}

/// The holder's set the file declares, stood on the brain.
pub async fn declare(file: &Path) -> Outcome {
  match data_root() {
    Ok(root) => declare_at(&root, file).await,
    Err(why) => said(format!("holder declare: {why}"), 1),
  }
}

/// As `declare`, over the data root `root`.
pub async fn declare_at(root: &Path, file: &Path) -> Outcome {
  let text = match std::fs::read_to_string(file) {
    Ok(text) => text,
    Err(why) => return said(format!("holder declare: {} could not be read: {why}", file.display()), 1),
  };
  let held: HolderFile = match toml::from_str(&text) {
    Ok(held) => held,
    Err(why) => return said(format!("holder declare: {} is no holder's set: {why}", file.display()), 1),
  };
  let body: bmo_brain_client::Declaration = match serde_json::from_value(held.declaration()) {
    Ok(body) => body,
    Err(why) => return said(format!("holder declare: {} is no holder's set: {why}", file.display()), 1),
  };
  let reach = match reach(root) {
    Ok(reach) => reach,
    Err(why) => return said(format!("holder declare: {why}"), 1),
  };
  let Some(reach) = reach else {
    return said(
      format!(
        "holder declare: no brain is reached from this machine ({ENV_FILE} stands nowhere); nothing declared"
      ),
      0,
    );
  };
  let answer =
    match asked(root, &held.held_by, &reach, "declare", async |client| client.declare(&body).await).await {
      Ok(answer) => answer,
      Err(outcome) => return outcome,
    };

  match answer {
    Ok(_) => said(
      format!("holder declare: {} stands with {} memories", held.held_by, held.memories.len()),
      0,
    ),
    // No brain the declaration reaches stands yet, as on a machine just installed: nothing holds the set, and the
    // service declares it again at its next deployment, so the deployment goes on.
    Err(why @ bmo_brain_client::ClientFailure::Answered { status: 409, .. }) => {
      said(format!("holder declare: {why}; nothing declared yet"), 0)
    }
    Err(why) => said(format!("holder declare: {why}"), 1),
  }
}

/// The holder withdrawn from every brain.
pub async fn withdraw(key: &str) -> Outcome {
  match data_root() {
    Ok(root) => withdraw_at(&root, key).await,
    Err(why) => said(format!("holder withdraw: {why}"), 1),
  }
}

/// As `withdraw`, over the data root `root`.
pub async fn withdraw_at(root: &Path, key: &str) -> Outcome {
  let reach = match reach(root) {
    Ok(reach) => reach,
    Err(why) => return said(format!("holder withdraw: {why}"), 1),
  };
  let Some(reach) = reach else {
    return said(
      format!(
        "holder withdraw: no brain is reached from this machine ({ENV_FILE} stands nowhere); nothing withdrawn"
      ),
      0,
    );
  };
  let answer =
    match asked(root, key, &reach, "withdraw", async |client| client.holder_withdraw(key).await).await {
      Ok(answer) => answer,
      Err(outcome) => return outcome,
    };

  match answer {
    Ok(_) => said(format!("holder withdraw: {key} withdrawn"), 0),
    Err(why) => said(format!("holder withdraw: {why}"), 1),
  }
}
