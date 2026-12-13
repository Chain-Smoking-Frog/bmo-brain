//! The brain's kinds of the delegation chain (docs/design.md, 「The layers a reading takes」;
//! docs/boundary-api.md, 「Declaring the chain's kinds」): whether the base and the org brains are read for the
//! people under a link, declared on the account service by the deployment's command. The service itself never
//! asks the chain; its callers resolve the kinds as they act. It also declares the relations its design allows and
//! asks the account service what the unit behind a key may do (docs/boundary-api.md, 「Who may call」).

use std::path::{Path, PathBuf};
use std::time::Duration;

use bmo_brain_client::HttpClient;
use bmo_chain::{CALLER_KEY, Chain, Designed, Verdict};
use serde_json::{Value, json};

/// The unit name the kinds are declared under.
pub const DECLARED_BY: &str = "brain";

/// The namespace of the brain's objects, and of the key it calls the account service under (`env/identity`).
pub const NAMESPACE: &str = "brain";

/// The relations the brain's design allows, each with why (docs/boundary-api.md, 「Who may call」); compiled in, and
/// declared on the account service as the service starts.
pub const RELATIONS: &str = include_str!("../relations.toml");

/// How long the account service is asked again after it did not answer a declaration.
pub const DECLARE_PAUSE: Duration = Duration::from_secs(5);

/// How long one ask of the account service waits.
const ASK_WAIT: Duration = Duration::from_secs(10);

/// The kind saying whether the base is read.
pub const GLOBAL: &str = "brain.global";

/// The kind saying whether the org brains are read.
pub const ORGANISATION: &str = "brain.organisation";

/// The env file under the data root naming the account service, and its variables.
pub const WEB_ENV_FILE: &str = "env/web.env";
pub const WEB_ADDRESS: &str = "WEB_ADDRESS";
pub const WEB_TOKEN: &str = "WEB_TOKEN";
pub const WEB_TOKEN_FILE: &str = "WEB_TOKEN_FILE";

/// Each kind's key and what it says.
pub const KINDS: [(&str, &str); 2] = [
  (
    GLOBAL,
    "Whether the platform's base of shared memories is read for the people under this link.",
  ),
  (
    ORGANISATION,
    "Whether the organisation's shared memories are read for the people under this link.",
  ),
];

/// The body a kind is declared with: a flag, narrowing, read by default, with rules, at the platform and at units,
/// written by a unit's heads.
pub fn declaration(key: &str, description: &str) -> Value {
  json!({
    "key": key,
    "declaredBy": DECLARED_BY,
    "description": description,
    "shape": "flag",
    "mode": "narrowing",
    "default": true,
    "rules": true,
    "levels": ["platform", "unit"],
    "unitPermission": "manage",
    "personWriter": "heads",
  })
}

/// The `KEY=value` lines of an env file, each value verbatim after its first `=`; none where it does not read.
fn env_lines(path: &Path) -> Vec<(String, String)> {
  std::fs::read_to_string(path)
    .map(|text| {
      text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.to_owned()))
        .collect()
    })
    .unwrap_or_default()
}

/// Where the account service stands: its address and its token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountService {
  pub address: String,
  pub token: String,
  /// The key the brain calls the account service under, where the data root holds one.
  pub key: Option<String>,
}

/// The account service the environment names, else the data root's env file; none where neither names an
/// address, and refused where it names an address but no token.
pub fn account_service(data_root: Option<&Path>) -> Result<Option<AccountService>, String> {
  let file = data_root.map(|root| env_lines(&root.join(WEB_ENV_FILE))).unwrap_or_default();
  let named = |name: &str| {
    std::env::var(name)
      .ok()
      .or_else(|| file.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()))
      .filter(|value| !value.trim().is_empty())
  };
  let Some(address) = named(WEB_ADDRESS) else {
    return Ok(None);
  };
  let token = match (named(WEB_TOKEN), named(WEB_TOKEN_FILE)) {
    (Some(token), _) => token,
    (None, Some(path)) => std::fs::read_to_string(PathBuf::from(path.trim()))
      .map(|token| token.trim().to_owned())
      .map_err(|why| format!("{WEB_TOKEN_FILE} does not read: {why}"))?,
    (None, None) => {
      return Err(format!(
        "the account service {address} names no token: {WEB_TOKEN} and {WEB_TOKEN_FILE} are both unset"
      ));
    }
  };
  let key = data_root.and_then(|root| bmo_chain::identity_key(root, NAMESPACE).ok());
  Ok(Some(AccountService {
    address: address.trim().trim_end_matches('/').to_owned(),
    token,
    key,
  }))
}

/// Every kind declared, `PUT /chain/kinds/{key}`, the keys declared in order; the first refusal is the error.
pub async fn declare(service: &AccountService) -> Result<Vec<String>, String> {
  // The road is the base's: the account service's socket beside its port where one answers here.
  let http = bmo_app_transport::apply(HttpClient::builder().no_proxy(), &service.address)
    .build()
    .map_err(|why| format!("no HTTP client: {why}"))?;
  let mut declared = vec![];
  for (key, description) in KINDS {
    let mut ask = http
      .put(format!("{}/chain/kinds/{key}", service.address))
      .bearer_auth(&service.token)
      .json(&declaration(key, description));
    if let Some(own) = &service.key {
      ask = ask.header(CALLER_KEY, own);
    }
    let answer = ask.send().await.map_err(|why| format!("the account service was not reached: {why}"))?;
    let status = answer.status();
    if !status.is_success() {
      let said = answer.text().await.unwrap_or_default();
      return Err(format!("the account service refused the kind {key} with {}: {said}", status.as_u16()));
    }
    declared.push(key.to_owned());
  }
  Ok(declared)
}

/// The relations of the brain's design, read from the file compiled in.
pub fn designed() -> Result<Vec<Designed>, String> {
  bmo_chain::read_designed(RELATIONS)
}

/// The account service as it judges the callers that present a key instead of a token: `POST /callers/check`.
#[derive(Clone, Debug)]
pub struct Keys {
  chain: Chain,
}

impl Keys {
  /// The account service at the address, asked over the road the base's transport gives it, under the service
  /// token and the brain's key where it holds one.
  pub fn over(service: &AccountService) -> Self {
    let chain = Chain::new(&service.address, &service.token, DECLARED_BY, ASK_WAIT)
      .with_road(|builder, address| bmo_app_transport::apply(builder.no_proxy(), address))
      .keyed(service.key.clone());
    Self { chain }
  }

  /// Whether the unit the key belongs to holds `relation` on `object`, and which unit that is; the error says why
  /// the account service did not answer.
  pub async fn judge(&self, key: &str, relation: &str, object: &str) -> Result<Verdict, String> {
    self.chain.check_caller(key, relation, object, None).await
  }
}

/// The brain's relations declared on the account service under its key, once it answers; the line it prints says
/// how it ended. Nothing is declared where no account service is named, which a standalone brain is.
pub async fn declare_relations(service: &AccountService, data_root: Option<&Path>) -> String {
  let lines = match designed() {
    Ok(lines) => lines,
    Err(why) => return format!("the brain's relations were not declared: {why}"),
  };
  let key = match (&service.key, data_root) {
    (Some(key), _) => key.clone(),
    (None, Some(root)) => match bmo_chain::identity_key(root, NAMESPACE) {
      Ok(key) => key,
      Err(why) => return format!("the brain's relations were not declared: {why}"),
    },
    (None, None) => {
      return "the brain's relations were not declared: no data root names its key".to_owned();
    }
  };
  let keys = Keys::over(service);
  match keys.chain.declare_when_answered(&key, &lines, DECLARE_PAUSE).await {
    Ok(()) => format!("the brain's {} relations are declared", lines.len()),
    Err(why) => format!("the brain's relations were not declared: {why}"),
  }
}

/// The key the unit `namespace` calls under, where the data root holds one; a holder's own unit presents it to the
/// brain for its set.
pub fn holder_key(data_root: &Path, namespace: &str) -> Option<String> {
  let named = !namespace.is_empty()
    && namespace
      .bytes()
      .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_'));

  named.then(|| bmo_chain::identity_key(data_root, namespace).ok()).flatten()
}
