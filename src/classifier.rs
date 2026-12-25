//! The chat model the configuration names, asked over the gateway's chat route for an answer in JSON.

use std::collections::BTreeSet;
use std::time::Duration;

use bmo_brain_client::HttpClient;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::base::ClassifierConfig;
use crate::gateway;

/// The model and the client that asks it.
#[derive(Debug)]
pub(crate) struct Model {
  http: HttpClient,
  pub(crate) config: ClassifierConfig,
}

/// An answer's JSON, out of a code fence where it stands in one.
fn unfenced(content: &str) -> &str {
  let content = content.trim();
  match (content.find('{'), content.rfind('}')) {
    (Some(start), Some(end)) if start < end => &content[start..=end],
    _ => content,
  }
}

impl Model {
  /// The model asked, each ask waited for at most `patience`.
  pub(crate) fn new(config: ClassifierConfig, patience: Duration) -> Result<Self, String> {
    let http = HttpClient::builder()
      .no_proxy()
      .timeout(patience)
      .build()
      .map_err(|why| format!("no HTTP client: {why}"))?;
    Ok(Self { http, config })
  }

  /// One ask of the words, under the system message where one is given, the answer at most `ceiling` tokens.
  pub(crate) async fn ask<T: DeserializeOwned>(
    &self,
    system: Option<&str>,
    words: &str,
    ceiling: i64,
  ) -> Result<T, String> {
    let config = &self.config;
    let address = gateway::address(&config.address, "/v1/chat/completions");
    let system = system.map(|content| json!({ "role": "system", "content": content }));
    let messages: Vec<Value> =
      system.into_iter().chain([json!({ "role": "user", "content": words })]).collect();
    let ask = json!({
      "model": config.model,
      "messages": messages,
      "max_tokens": ceiling,
      "temperature": 0,
      "response_format": { "type": "json_object" },
      "chat_template_kwargs": { "enable_thinking": false },
    });
    let answer =
      gateway::post(&self.http, &address, config.unit_key.as_deref(), &config.key_file, None, &ask).await?;
    let status = answer.status();
    if !status.is_success() {
      let said = answer.text().await.unwrap_or_default();
      return Err(gateway::refusal(&address, status, gateway::sentence(&said).as_deref()));
    }
    let body: Value = answer
      .json()
      .await
      .map_err(|why| format!("{address}: the answer does not read: {why}"))?;
    if body["choices"][0]["finish_reason"] == "length" {
      return Err("the answer was cut at its ceiling".to_owned());
    }
    let content = body["choices"][0]["message"]["content"]
      .as_str()
      .ok_or_else(|| format!("{address}: the answer holds no message"))?;
    // Read as a value first, where a field a model wrote twice keeps its last instead of failing the answer.
    serde_json::from_str::<Value>(unfenced(content))
      .and_then(serde_json::from_value)
      .map_err(|why| format!("the answer is not the JSON asked: {why}"))
  }
}

/// The numbers a listed answer names, of items numbered below `count`, each given as a number or its digits.
/// None where any of them is something else, so a mistaken answer is not read as naming nothing.
pub(crate) fn numbers(listed: &[Value], count: usize) -> Option<BTreeSet<usize>> {
  listed.iter().map(|one| number(one, count)).collect()
}

/// One number of a listed answer, below `count`, given as a number or its digits.
pub(crate) fn number(one: &Value, count: usize) -> Option<usize> {
  let number = one.as_u64().or_else(|| one.as_str()?.trim().parse().ok())?;
  usize::try_from(number).ok().filter(|number| *number < count)
}
