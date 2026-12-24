//! The receiver as the brain tells a promise through it (docs/design.md, 「Schedules」): found afresh for every
//! call from the data root's env file, under the brain's own key where the data root holds one, else the token
//! that file names.

use std::path::PathBuf;
use std::time::Duration;

use bmo_brain_client::HttpClient;
use reqwest::{Method, RequestBuilder};
use serde_json::Value;

use crate::chain::{NAMESPACE, env_lines};

const ENV_FILE: &str = "env/receiver.env";
const ADDRESS: &str = "RECEIVER_ADDRESS";
const TOKEN: &str = "RECEIVER_TOKEN";

/// How long one call is waited for.
pub const WAIT: Duration = Duration::from_secs(30);

/// The most characters of a refusal that are kept.
const SAID_MOST: usize = 400;

#[derive(Debug, Clone)]
pub struct Receiver {
  pub data_root: PathBuf,
  pub wait: Duration,
}

impl Receiver {
  /// An instruction queued.
  pub async fn instruct(&self, body: &Value) -> Result<(), String> {
    self.call(Method::POST, "/instructions", |request| request.json(body)).await.map(drop)
  }

  /// The private room of the person who sends as `sender`.
  pub async fn private_room(&self, sender: i64) -> Result<i64, String> {
    let path = format!("/senders/{sender}/private-room");
    let answer = self.call(Method::GET, &path, |request| request).await?;
    let read: Value = serde_json::from_str(&answer).map_err(|why| format!("{path}: {why}"))?;
    read["room"].as_i64().ok_or_else(|| format!("{path} answered no room"))
  }

  async fn call(
    &self,
    method: Method,
    path: &str,
    with: impl FnOnce(RequestBuilder) -> RequestBuilder,
  ) -> Result<String, String> {
    let file = env_lines(&self.data_root.join(ENV_FILE));
    let named = |name: &str| {
      let value = file.iter().find(|(key, _)| key == name).map(|(_, value)| value.trim().to_owned());
      value.filter(|value| !value.is_empty())
    };
    let address = named(ADDRESS).ok_or_else(|| format!("{ENV_FILE} names no {ADDRESS}"))?;
    let address = address.trim_end_matches('/');
    let bearer = bmo_chain::identity_key(&self.data_root, NAMESPACE)
      .ok()
      .or_else(|| named(TOKEN))
      .ok_or_else(|| {
        format!("the data root holds no key of the brain's, and {ENV_FILE} names no {TOKEN}")
      })?;
    let http = bmo_app_transport::apply(HttpClient::builder().no_proxy(), address)
      .timeout(self.wait)
      .build()
      .map_err(|why| format!("no HTTP client: {why}"))?;
    let failed = |why: reqwest::Error| format!("the receiver did not answer {path}: {why}");
    let request = http.request(method, format!("{address}{path}")).bearer_auth(bearer);
    let answer = with(request).send().await.map_err(failed)?;
    let status = answer.status();
    let said = answer.text().await.map_err(failed)?;
    if status.is_success() {
      return Ok(said);
    }

    let said: String = said.chars().take(SAID_MOST).collect();
    Err(format!("the receiver answered {path} with {status}: {said}"))
  }
}
