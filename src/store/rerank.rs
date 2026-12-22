//! Recall's searched part ranked again (docs/design.md, 「Recall」): the reranker the configuration names, asked
//! over the gateway's rerank route with the turn's words and each row's text, where its scores cut the rows, and
//! the count of the recalls it ranked and of those it did not.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use bmo_brain_client::{HttpClient, RerankerHealth};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::vectors::{PATIENCE_HEADER, cut, gateway_sentence};

/// How long no recall asks the reranker after a failure; each failed ask after a pause doubles it.
const PAUSE: Duration = Duration::from_secs(10);

/// The most that pause grows to.
const PAUSE_MOST: Duration = Duration::from_secs(300);

/// What a recall keeps of its time for what follows the reranker's answer.
const KEPT_AFTER: Duration = Duration::from_millis(100);

/// The least of a recall's time the reranker is asked in.
const WAIT_LEAST: Duration = Duration::from_millis(100);

/// The reranker's settings (docs/boundary-api.md, 「Configuration」).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RerankerConfig {
  /// The LLM gateway's base address, whose `/v1/rerank` is asked.
  pub address: String,
  /// The file holding the gateway's bearer key, read at each ask.
  pub key_file: PathBuf,
  /// Whether the gateway takes a unit's key: the brain's own is asked under first, the file's key where refused.
  /// Unsaid, it is so where `key_file` is the platform gateway's own under the data root.
  #[serde(default)]
  pub keyed: Option<bool>,
  /// The brain's key, read as the configuration is, where the gateway takes one.
  #[serde(skip)]
  pub unit_key: Option<String>,
  /// The model name; `reranker` where none is given.
  #[serde(default = "default_model")]
  pub model: String,
  /// Where the words and each row's text are cut, by the conservative count of `estimated_tokens`.
  #[serde(default = "default_max_tokens")]
  pub max_tokens: usize,
  /// The most a recall waits for the reranker's answer, in milliseconds.
  #[serde(default = "default_timeout_ms")]
  pub timeout_ms: u64,
}

fn default_model() -> String {
  "reranker".to_owned()
}

fn default_max_tokens() -> usize {
  480
}

fn default_timeout_ms() -> u64 {
  500
}

#[derive(Serialize)]
struct RerankAsk<'a> {
  model: &'a str,
  query: &'a str,
  documents: &'a [String],
}

#[derive(Deserialize)]
struct RerankAnswer {
  results: Vec<RerankResult>,
}

#[derive(Deserialize)]
struct RerankResult {
  index: usize,
  relevance_score: f64,
}

/// The pause standing after a failed ask.
#[derive(Debug)]
struct Pause {
  until: Instant,
  length: Duration,
}

/// One ask a recall was let make: how long it waits, and whether it is the one sent first after a pause.
#[derive(Debug)]
pub(crate) struct Turn {
  patience: Duration,
  after_pause: bool,
}

/// The reranker named, if any, and what the recalls came to.
#[derive(Debug)]
pub struct Reranker {
  config: Option<RerankerConfig>,
  http: Option<HttpClient>,
  reranked_asks: AtomicI64,
  unreranked_asks: AtomicI64,
  last_error: Mutex<Option<String>>,
  pause: Mutex<Option<Pause>>,
}

impl Reranker {
  /// The reranker the configuration names, or none where it names none.
  pub fn new(config: Option<RerankerConfig>) -> Self {
    let http = config.as_ref().and_then(|_| HttpClient::builder().no_proxy().build().ok());
    Self {
      config,
      http,
      reranked_asks: AtomicI64::new(0),
      unreranked_asks: AtomicI64::new(0),
      last_error: Mutex::new(None),
      pause: Mutex::new(None),
    }
  }

  /// Whether the configuration names a reranker.
  pub(crate) fn configured(&self) -> bool {
    self.config.is_some()
  }

  /// The ask a recall of these words with `left` of its time may make; none where no reranker is named, there
  /// are no words, too little time is left, or a pause stands. Past a pause one recall is let ask, the pause
  /// standing again for the others until its answer.
  pub(crate) fn admit(&self, words: &str, left: Duration) -> Option<Turn> {
    let config = self.config.as_ref()?;
    let left = left.saturating_sub(KEPT_AFTER);
    if words.trim().is_empty() || left < WAIT_LEAST {
      return None;
    }
    let patience = left.min(Duration::from_millis(config.timeout_ms));
    let mut pause = self.pause.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let after_pause = match pause.as_mut() {
      None => false,
      Some(stood) => {
        let now = Instant::now();
        if now < stood.until {
          return None;
        }
        stood.until = now + stood.length;
        true
      }
    };
    Some(Turn {
      patience,
      after_pause,
    })
  }

  /// A failed ask opens a pause, or doubles the one it was sent after; the other asks in flight as it opened
  /// leave it as it is.
  fn pause_after(&self, turn: &Turn) {
    let mut pause = self.pause.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let length = match pause.as_ref() {
      None => PAUSE,
      Some(stood) if turn.after_pause => (stood.length * 2).min(PAUSE_MOST),
      Some(_) => return,
    };
    *pause = Some(Pause {
      until: Instant::now() + length,
      length,
    });
  }

  /// A recall counted whose rows the reranker did not rank.
  pub(crate) fn passed(&self) {
    self.unreranked_asks.fetch_add(1, Ordering::Relaxed);
  }

  /// Each document's score against the words, in the documents' order, the recall counted as ranked; none where
  /// the reranker refused, did not answer in time or answered otherwise than with a score for each.
  pub(crate) async fn scores(&self, turn: Turn, words: &str, documents: &[String]) -> Option<Vec<f64>> {
    let answered = tokio::time::timeout(turn.patience, self.ask(words, documents, turn.patience))
      .await
      .unwrap_or_else(|_| Err(format!("no answer within {} ms", turn.patience.as_millis())));
    match &answered {
      Ok(_) => *self.pause.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None,
      Err(_) => self.pause_after(&turn),
    }
    let mut last = self.last_error.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match answered {
      Ok(scores) => {
        *last = None;
        self.reranked_asks.fetch_add(1, Ordering::Relaxed);
        Some(scores)
      }
      // Said in the journal where the failures begin, not on every recall after.
      Err(why) => {
        if last.is_none() {
          eprintln!("bmo-brain: recall is not reranked: {why}");
        }
        *last = Some(why);
        self.passed();
        None
      }
    }
  }

  async fn ask(&self, words: &str, documents: &[String], patience: Duration) -> Result<Vec<f64>, String> {
    let (Some(config), Some(http)) = (&self.config, &self.http) else {
      return Err("no reranker is named".to_owned());
    };
    let key = std::fs::read_to_string(&config.key_file)
      .map_err(|why| format!("{}: {why}", config.key_file.display()))?;
    let address = format!("{}/v1/rerank", config.address.trim_end_matches('/'));
    let most = config.max_tokens as f64;
    let documents: Vec<String> = documents.iter().map(|document| cut(document, most)).collect();
    let query = cut(words, most);
    let ask = RerankAsk {
      model: &config.model,
      query: &query,
      documents: &documents,
    };
    let asking = |bearer: &str| {
      let asked = http.post(&address).bearer_auth(bearer);
      asked.header(PATIENCE_HEADER, patience.as_secs_f64().to_string()).json(&ask).send()
    };
    let answer = crate::config::under_keys(config.unit_key.as_deref(), key.trim(), asking)
      .await
      .map_err(|why| format!("{address}: {why}"))?;
    let status = answer.status();
    if !status.is_success() {
      return Err(match gateway_sentence(&answer.text().await.unwrap_or_default()) {
        Some(said) => format!("{address} answered {status}: {said}"),
        None => format!("{address} answered {status}"),
      });
    }
    let answered: RerankAnswer = answer.json().await.map_err(|why| format!("{address}: {why}"))?;
    let mut scores = vec![None; documents.len()];
    for result in answered.results {
      if let Some(score) = scores.get_mut(result.index) {
        *score = Some(result.relevance_score);
      }
    }
    scores
      .into_iter()
      .collect::<Option<Vec<f64>>>()
      .ok_or_else(|| format!("{address} did not score each of {} documents", documents.len()))
  }

  /// The reranker's settings and what the recalls came to, for the health answer.
  pub fn health(&self) -> RerankerHealth {
    let config = self.config.as_ref();
    RerankerHealth {
      address: config.map(|config| config.address.clone()),
      key_file: config.map(|config| config.key_file.display().to_string()),
      model: config.map(|config| config.model.clone()),
      reranked_asks: self.reranked_asks.load(Ordering::Relaxed),
      unreranked_asks: self.unreranked_asks.load(Ordering::Relaxed),
      last_error: self.last_error.lock().ok().and_then(|last| last.clone()),
    }
  }
}

/// How many of these scores, highest first, stand before the largest drop between two neighbours, where that drop
/// is at least `cliff`; all of them where no drop is.
pub(crate) fn before_cliff(scores: &[f64], cliff: f64) -> usize {
  scores
    .windows(2)
    .enumerate()
    .map(|(index, pair)| (index + 1, pair[0] - pair[1]))
    .filter(|(_, drop)| *drop >= cliff)
    .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
    .map_or(scores.len(), |(kept, _)| kept)
}
