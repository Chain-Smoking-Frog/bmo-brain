//! Recall's searched part ranked again (docs/design.md, 「Recall」): the reranker the configuration names, asked
//! over the gateway's rerank route with the turn's words and each row's text, where its scores cut the rows, and
//! the count of the recalls it ranked and of those it did not.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bmo_brain_client::{HttpClient, RerankerHealth};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::vectors::cut;
use crate::gateway;

/// The failures in a row after which no recall asks the reranker.
const FAILURES: u32 = 3;

/// How long a pause waits before each probe of the reranker.
const PAUSE: Duration = Duration::from_secs(2);

/// The words and the one document a probe asks with.
const PROBE: &str = "ping";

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
  /// The most one ask waits for the reranker's answer, in milliseconds.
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

/// The failures counted, the pause they opened and why the reranker last failed.
#[derive(Debug, Default)]
struct Standing {
  failures: u32,
  /// When the last failure counted was: only an ask sent since then counts.
  counted: Option<Instant>,
  paused: bool,
  last_error: Option<String>,
}

/// One ask of the reranker that was let: how long it waits, and when it was let.
#[derive(Debug)]
pub(crate) struct Turn {
  patience: Duration,
  /// Whether the time of who asks allows less than the reranker's own wait.
  cut: bool,
  sent: Instant,
}

/// The reranker named, if any, and what the recalls came to.
#[derive(Debug)]
pub struct Reranker {
  config: Option<RerankerConfig>,
  http: Option<HttpClient>,
  reranked_asks: AtomicI64,
  unreranked_asks: AtomicI64,
  standing: Mutex<Standing>,
  /// Held by the one ask made past an answer.
  behind: tokio::sync::Mutex<()>,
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
      standing: Mutex::default(),
      behind: tokio::sync::Mutex::default(),
    }
  }

  /// Whether the configuration names a reranker.
  pub(crate) fn configured(&self) -> bool {
    self.config.is_some()
  }

  fn standing(&self) -> MutexGuard<'_, Standing> {
    self.standing.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  /// The turn among the asks made past an answer, one at a time in the process.
  pub(crate) async fn behind(&self) -> tokio::sync::MutexGuard<'_, ()> {
    self.behind.lock().await
  }

  /// The ask of these words with `left` of the asker's time that may be made; none where no reranker is named, there
  /// are no words, too little time is left, or a pause stands.
  pub(crate) fn admit(&self, words: &str, left: Duration) -> Option<Turn> {
    let config = self.config.as_ref()?;
    if words.trim().is_empty() || left < WAIT_LEAST || self.standing().paused {
      return None;
    }
    let most = Duration::from_millis(config.timeout_ms);
    Some(Turn {
      patience: left.min(most),
      cut: left < most,
      sent: Instant::now(),
    })
  }

  /// A failed ask, counted where it was sent since the last one counted; enough of them in a row open
  /// the pause.
  fn failed(self: &Arc<Self>, sent: Instant, why: String) {
    let mut standing = self.standing();
    // Said in the journal where the failures begin, not on every recall after.
    if standing.last_error.is_none() {
      eprintln!("bmo-brain: recall is not reranked: {why}");
    }
    standing.last_error = Some(why);
    if standing.paused || standing.counted.is_some_and(|counted| sent < counted) {
      return;
    }
    standing.counted = Some(Instant::now());
    standing.failures += 1;
    if standing.failures >= FAILURES {
      standing.paused = true;
      self.clone().probe();
    }
  }

  /// Asks the reranker apart from any recall until it answers, which alone ends the pause.
  fn probe(self: Arc<Self>) {
    let Some(patience) = self.config.as_ref().map(|config| Duration::from_millis(config.timeout_ms)) else {
      return;
    };
    let mut next = Instant::now() + PAUSE;
    tokio::spawn(async move {
      let documents = [PROBE.to_owned()];
      loop {
        tokio::time::sleep_until(next).await;
        match self.ask_within(PROBE, &documents, patience).await {
          Ok(_) => break,
          Err(why) => self.standing().last_error = Some(why),
        }
        next = Instant::now() + PAUSE;
      }
      let mut standing = self.standing();
      standing.paused = false;
      standing.failures = 0;
      standing.last_error = None;
    });
  }

  /// A recall counted as one whose rows the reranker ranked, or did not.
  pub(crate) fn counted(&self, ranked: bool) {
    let asks = if ranked { &self.reranked_asks } else { &self.unreranked_asks };
    asks.fetch_add(1, Ordering::Relaxed);
  }

  /// Each document's score against the words, in the documents' order; none where the reranker refused, did not
  /// answer in time or answered otherwise than with a score for each. An ask that ran out a wait shorter than the
  /// reranker's own says nothing of the reranker.
  pub(crate) async fn scores(
    self: &Arc<Self>,
    turn: Turn,
    words: &str,
    documents: &[String],
  ) -> Option<Vec<f64>> {
    match self.ask_within(words, documents, turn.patience).await {
      Ok(scores) => {
        let mut standing = self.standing();
        // A pause opened meanwhile is the probe's to end.
        if !standing.paused {
          standing.failures = 0;
          standing.last_error = None;
        }
        Some(scores)
      }
      Err(why) => {
        if !(turn.cut && turn.sent.elapsed() >= turn.patience) {
          self.failed(turn.sent, why);
        }
        None
      }
    }
  }

  async fn ask_within(
    &self,
    words: &str,
    documents: &[String],
    patience: Duration,
  ) -> Result<Vec<f64>, String> {
    tokio::time::timeout(patience, self.ask(words, documents, patience))
      .await
      .unwrap_or_else(|_| Err(format!("no answer within {} ms", patience.as_millis())))
  }

  async fn ask(&self, words: &str, documents: &[String], patience: Duration) -> Result<Vec<f64>, String> {
    let (Some(config), Some(http)) = (&self.config, &self.http) else {
      return Err("no reranker is named".to_owned());
    };
    let address = gateway::address(&config.address, "/v1/rerank");
    let most = config.max_tokens as f64;
    let documents: Vec<String> = documents.iter().map(|document| cut(document, most)).collect();
    let query = cut(words, most);
    let ask = RerankAsk {
      model: &config.model,
      query: &query,
      documents: &documents,
    };
    let unit_key = config.unit_key.as_deref();
    let answer = gateway::post(http, &address, unit_key, &config.key_file, Some(patience), &ask).await?;
    let status = answer.status();
    if !status.is_success() {
      let said = gateway::sentence(&answer.text().await.unwrap_or_default());
      return Err(gateway::refusal(&address, status, said.as_deref()));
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
      last_error: self.standing().last_error.clone(),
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
