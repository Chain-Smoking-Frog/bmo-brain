//! The agents the turn's agent is paired with, asked of agency on every call, so that a pairing taken off
//! hands nothing from the next call on (docs/boundary-api.md, 「Its tool」).

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use brain_tool_session::{Session, data_root, env_lines, unit_key, variable};

/// The env file under the data root that names agency's control port, and the variable.
pub const ENV_FILE: &str = "env/agency.env";
pub const PORT_VARIABLE: &str = "AGENCY_CONTROL_PORT";
const PORT: &str = "3220";

/// How long agency is waited for: a reading answers with the agent's own memories rather than hang on it, well
/// inside the 5 seconds agency's step hook waits for a recall.
const WAIT: Duration = Duration::from_secs(1);

/// One agent whose brain this one reads: its name, and the account its brain is filed under.
pub struct Partner {
  pub name: String,
  pub account: String,
}

#[derive(Deserialize)]
struct Shares {
  reads: Vec<Read>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Read {
  name: String,
  #[serde(default)]
  owner_account: Value,
}

/// The partners `agent` reads; none where the data root names no agency or holds no key, or agency does not
/// answer them.
pub async fn partners(session: &Session, agent: &str) -> Vec<Partner> {
  read(session, agent).await.unwrap_or_default()
}

async fn read(session: &Session, agent: &str) -> Option<Vec<Partner>> {
  let root = data_root(session)?;
  let file = root.join(ENV_FILE);

  if !file.is_file() {
    return None;
  }

  let port = variable(PORT_VARIABLE, &env_lines(&file)).unwrap_or_else(|| PORT.to_owned());
  let key = unit_key(&root)?;
  let base = format!("http://127.0.0.1:{port}");
  let mut url = reqwest::Url::parse(&base).ok()?;

  url.path_segments_mut().ok()?.extend(["supervisors", agent, "memory-shares"]);

  let http = bmo_app_transport::apply(reqwest::Client::builder().timeout(WAIT), &base).build().ok()?;
  let answer = http.get(url).bearer_auth(key).send().await.ok()?.error_for_status().ok()?;
  let shares: Shares = answer.json().await.ok()?;

  Some(
    shares
      .reads
      .into_iter()
      .filter_map(|read| {
        let account = match read.owner_account {
          Value::Number(number) => number.to_string(),
          Value::String(text) if !text.is_empty() => text,
          _ => return None,
        };

        Some(Partner {
          name: read.name,
          account,
        })
      })
      .collect(),
  )
}
