//! The model gateway (docs/boundary-api.md, 「Configuration」) as the embedder, the reranker and the classifier
//! ask it: the bearer key read from its file at each ask, the brain's own key tried first where the gateway takes
//! one, and the sentence of a refusal.

use std::path::Path;
use std::time::Duration;

use bmo_brain_client::HttpClient;
use reqwest::{Response, StatusCode};
use serde::Serialize;

/// The header telling the gateway how many seconds an ask is waited for.
const PATIENCE_HEADER: &str = "x-litellm-timeout";

/// The most characters of a gateway's refusal that are kept.
const SAID_MOST: usize = 400;

/// The address of one of the gateway's routes under its base address.
pub(crate) fn address(base: &str, route: &str) -> String {
  format!("{}{route}", base.trim_end_matches('/'))
}

/// One ask posted under the brain's `unit_key` where it holds one, and under the key file's key where there is none
/// or the gateway answers 401 or 403 to it; `patience` is told to the gateway. Why no answer came otherwise.
pub(crate) async fn post(
  http: &HttpClient,
  address: &str,
  unit_key: Option<&str>,
  key_file: &Path,
  patience: Option<Duration>,
  ask: &impl Serialize,
) -> Result<Response, String> {
  let key = std::fs::read_to_string(key_file).map_err(|why| format!("{}: {why}", key_file.display()))?;
  let old = key.trim();
  let asking = |bearer: &str| {
    let mut asked = http.post(address).bearer_auth(bearer);
    if let Some(patience) = patience {
      asked = asked.header(PATIENCE_HEADER, patience.as_secs_f64().to_string());
    }
    asked.json(ask).send()
  };
  let failed = |why: reqwest::Error| format!("{address}: {why}");

  let answer = asking(unit_key.unwrap_or(old)).await.map_err(failed)?;
  if unit_key.is_some() && matches!(answer.status().as_u16(), 401 | 403) {
    return asking(old).await.map_err(failed);
  }

  Ok(answer)
}

/// The line saying the gateway refused an ask, with its own sentence where it gave one.
pub(crate) fn refusal(address: &str, status: StatusCode, said: Option<&str>) -> String {
  match said {
    Some(said) => format!("{address} answered {status}: {said}"),
    None => format!("{address} answered {status}"),
  }
}

/// The gateway's own sentence of an answer: its `error.message` where it answers in the shape it serves errors
/// in, that sentence where its `error` is one outright, else its answer entire, and none where it said nothing.
pub(crate) fn sentence(body: &str) -> Option<String> {
  let read: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
  let said = match read.get("error") {
    Some(serde_json::Value::String(sentence)) => sentence.clone(),
    Some(error) => error.get("message").and_then(serde_json::Value::as_str).unwrap_or(body).to_owned(),
    None => body.to_owned(),
  };
  let said = said.trim();
  (!said.is_empty()).then(|| said.chars().take(SAID_MOST).collect())
}
