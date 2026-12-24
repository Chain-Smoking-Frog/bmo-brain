//! The service's configuration (docs/boundary-api.md, 「Configuration」): the TOML file the binary's `--config`
//! names, read once at start and held for the process's life.

use std::path::{Path, PathBuf};

use bmo_brain_client::Rules;
use serde::Deserialize;

/// The configuration, key by key as the file writes it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
  pub listen: String,
  pub token: String,
  pub database: String,
  /// The numbers the brain reads by (docs/design.md); each has a default.
  #[serde(default)]
  pub rules: Rules,
  /// The data root whose env file the brain's tool reads the service's address from; none where the brain
  /// ships no tool env.
  #[serde(default)]
  pub data_root: Option<PathBuf>,
  /// The embedding model the brain searches by meaning with; none where it searches by words alone.
  #[serde(default)]
  pub embedding: Option<crate::store::vectors::EmbeddingConfig>,
  /// The reranker recall's searched part is ranked again by; none where the threshold alone cuts it.
  #[serde(default)]
  pub reranker: Option<crate::store::rerank::RerankerConfig>,
  /// The chat model the candidates of the base are judged by; none where nothing is judged.
  #[serde(default)]
  pub classifier: Option<crate::base::ClassifierConfig>,
  /// What a schedule takes where it names no zone or country.
  #[serde(default)]
  pub schedule: Option<ScheduleConfig>,
  /// The console the brain serves its bundle to; none where it serves none.
  #[serde(default)]
  pub console: Option<ConsoleConfig>,
}

/// The defaults of a memory's schedule (docs/boundary-api.md, 「Configuration」).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleConfig {
  /// The IANA time zone; the machine's where none is given.
  #[serde(default)]
  pub zone: Option<String>,
  /// The two-letter country whose public holidays count; none where none is given.
  #[serde(default)]
  pub country: Option<String>,
}

/// The file under the data root holding the platform gateway's own key.
pub const PLATFORM_GATEWAY_KEY: &str = "env/llm-gateway.key";

/// The console bundle's settings (docs/boundary-api.md, 「The console bundle」).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleConfig {
  /// The console's bearer token, which reaches what the screen uses.
  pub token: String,
  /// The folder the build of `client/` wrote the bundle into; the release's `console` where none is given.
  #[serde(default)]
  pub bundle: Option<PathBuf>,
  /// The other services the screen calls through the console, each by the service name its own manifest gives
  /// it; none where none is given.
  #[serde(default)]
  pub calls: Vec<String>,
}

impl Config {
  /// The configuration a file holds, or why it could not be read.
  pub fn read(path: &Path) -> Result<Self, String> {
    let text = std::fs::read_to_string(path).map_err(|why| format!("{}: {why}", path.display()))?;
    let mut config: Self = toml::from_str(&text).map_err(|why| format!("{}: {why}", path.display()))?;
    let key = config
      .data_root
      .as_deref()
      .and_then(|root| bmo_chain::identity_key(root, crate::chain::NAMESPACE).ok());

    // A setting that says nothing of `keyed`, as one written before the setting was, takes the key where its key
    // file is the platform gateway's own under the data root.
    let platform = config.data_root.as_deref().map(|root| root.join(PLATFORM_GATEWAY_KEY));
    let unit_key = |said: Option<bool>, key_file: &Path| {
      key.clone().filter(|_| said.unwrap_or_else(|| platform.as_deref() == Some(key_file)))
    };

    if let Some(embedding) = &mut config.embedding {
      embedding.unit_key = unit_key(embedding.keyed, &embedding.key_file);
    }

    if let Some(reranker) = &mut config.reranker {
      reranker.unit_key = unit_key(reranker.keyed, &reranker.key_file);
    }

    if let Some(classifier) = &mut config.classifier {
      classifier.unit_key = unit_key(classifier.keyed, &classifier.key_file);
    }

    let zone = config.schedule.as_ref().and_then(|schedule| schedule.zone.as_deref());
    if let Some(zone) = zone
      && zone.parse::<chrono_tz::Tz>().is_err()
    {
      return Err(format!("{}: schedule.zone is no IANA time zone.", path.display()));
    }

    // Recall's walk ends only where each push keeps some of its mass and no residual is too small to stop at.
    let rules = &config.rules;
    if !(rules.ppr_restart > 0.0 && rules.ppr_restart <= 1.0 && rules.ppr_epsilon > 0.0) {
      return Err(format!(
        "{}: rules.ppr_restart is above 0 and at most 1, and rules.ppr_epsilon above 0.",
        path.display()
      ));
    }

    if !(rules.rerank_candidates >= 1 && rules.rerank_cliff > 0.0) {
      return Err(format!(
        "{}: rules.rerank_candidates is at least 1, and rules.rerank_cliff above 0.",
        path.display()
      ));
    }

    if !(rules.rank_rows >= 0 && rules.rank_turn >= 1) {
      return Err(format!(
        "{}: rules.rank_rows is at least 0, and rules.rank_turn at least 1.",
        path.display()
      ));
    }

    if !(rules.reads_at_once >= 1
      && rules.reads_waiting >= 0
      && rules.read_keep_ms >= 0
      && rules.read_wait_ms >= 0
      && rules.read_retry_ms >= 0)
    {
      return Err(format!(
        "{}: rules.reads_at_once is at least 1, and rules.reads_waiting, rules.read_keep_ms, \
         rules.read_wait_ms and rules.read_retry_ms at least 0.",
        path.display()
      ));
    }

    if rules.read_batch < 1 {
      return Err(format!("{}: rules.read_batch is at least 1.", path.display()));
    }

    if !(rules.answer_reserve_ms >= 0
      && rules.answer_before_ms >= 0
      && rules.short_before_ms >= rules.answer_before_ms)
    {
      return Err(format!(
        "{}: rules.answer_reserve_ms and rules.answer_before_ms are at least 0, and rules.short_before_ms at \
         least rules.answer_before_ms.",
        path.display()
      ));
    }

    if !(0.0..=1.0).contains(&rules.searched_share) {
      return Err(format!("{}: rules.searched_share is from 0 to 1.", path.display()));
    }

    Ok(config)
  }

  /// How a console reaches the service, as the testbed's console probe asks it; it holds both credentials.
  pub fn console_reach(&self) -> Result<serde_json::Value, String> {
    let console = self.console.as_ref().ok_or("the configuration names no [console]")?;
    Ok(serde_json::json!({
      "address": self.base_address(),
      "consoleToken": console.token,
      "token": self.token,
    }))
  }

  /// The address the service answers at, as a caller on this machine reaches it: an unspecified host is asked
  /// at the loopback one.
  pub fn base_address(&self) -> String {
    let listen = self.listen.trim();
    let (host, port) = listen.rsplit_once(':').unwrap_or((listen, "80"));
    let host = match host {
      "" | "0.0.0.0" => "127.0.0.1",
      "[::]" | "::" => "[::1]",
      host => host,
    };
    format!("http://{host}:{port}")
  }
}
