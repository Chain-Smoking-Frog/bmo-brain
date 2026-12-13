//! `bmo-brain health` (docs/boundary-api.md, 「Configuration」): the service the configuration names asked whether
//! it is ready, under the brain's key where the data root holds one, the deployment's check of a release it has
//! started.

use bmo_brain_client::{BrainClient, ClientFailure, Health, HttpClient};

use crate::chain::NAMESPACE;
use crate::config::Config;

/// Whether the service answers ready, or why not.
pub async fn ask(config: &Config) -> Result<(), String> {
  let base = config.base_address();
  let http = HttpClient::builder()
    .no_proxy()
    .build()
    .map_err(|why| format!("no HTTP client: {why}"))?;
  let under = |bearer: &str| BrainClient::new(&base, bearer).map(|client| client.with_http(http.clone()));
  let key = config
    .data_root
    .as_deref()
    .and_then(|root| bmo_chain::identity_key(root, NAMESPACE).ok());
  let by_token = under(&config.token)?;
  let answered = match key {
    Some(key) => match under(&key)?.health().await {
      // A key is judged by the account service, and the deployment's check waits neither on that one answering
      // nor on the brain's relations being declared there.
      Err(ClientFailure::Answered {
        status: 401 | 403 | 500,
        ..
      }) => by_token.health().await,
      answered => answered,
    },
    None => by_token.health().await,
  };
  let health: Health = answered.map_err(|why| format!("{base}: {why}"))?;

  if health.ready {
    Ok(())
  } else {
    Err(format!(
      "the service is not ready: {}",
      health.reason.as_deref().unwrap_or("it gave no reason")
    ))
  }
}
