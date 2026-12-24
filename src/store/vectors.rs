//! A memory searched by its meaning (docs/design.md, 「Vectors」): the embedding model the configuration names,
//! asked over the gateway's embeddings route; each live row's vector of the current model kept beside it and
//! read into the process; the embedder that fills the rows lacking one; and the nearest rows to a query by
//! cosine.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use bmo_brain_client::{EmbeddingHealth, HttpClient};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use super::{Held, Store, now};
use crate::gateway;

/// How long the embedder waits before it asks the gateway again after an answer that gave no vectors, where the
/// configuration names no `retry_pause_ms`.
const RETRY_PAUSE: Duration = Duration::from_secs(30);

/// How long the embedder waits before it looks again after the first answer that the gateway does not know the
/// model, where the configuration names no `unknown_model_pause_ms`.
const UNKNOWN_MODEL_PAUSE: Duration = Duration::from_secs(60);

/// The most the embedder's pause for a model the gateway does not know grows to, where the configuration names
/// no `unknown_model_pause_most_ms`.
const UNKNOWN_MODEL_PAUSE_MOST: Duration = Duration::from_secs(3600);

/// The text the gateway is asked to embed before a refused text is recorded as the model's to refuse.
const PROBE: &str = "ok";

/// The fewest tokens a refused text is cut to before it is recorded as one the model does not embed.
const TOKENS_LEAST: f64 = 64.0;

/// The embedding model's settings (docs/boundary-api.md, 「Configuration」).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingConfig {
  /// The LLM gateway's base address, whose `/v1/embeddings` is asked.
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
  /// The model name; `embedding` where none is given.
  #[serde(default = "default_model")]
  pub model: String,
  /// The vectors' length.
  #[serde(default = "default_dims")]
  pub dims: usize,
  /// The most texts one ask carries.
  #[serde(default = "default_batch")]
  pub batch: usize,
  /// Where a text is cut, by the conservative count of `estimated_tokens`, held under the engine's context.
  #[serde(default = "default_max_tokens")]
  pub max_tokens: usize,
  /// How long an ask waits for its query's vector before it goes by words alone, in milliseconds.
  #[serde(default = "default_query_timeout_ms")]
  pub query_timeout_ms: u64,
  /// The instruction a search's query is embedded after; none where it is empty.
  #[serde(default = "default_query_instruction")]
  pub query_instruction: String,
  /// The instruction a recall's words are embedded after; none where it is empty.
  #[serde(default = "default_recall_instruction")]
  pub recall_instruction: String,
  /// How long the embedder waits before it asks the gateway again after an answer that gave no vectors, in
  /// milliseconds.
  #[serde(default = "default_retry_pause_ms")]
  pub retry_pause_ms: u64,
  /// How long the embedder waits before it looks again after the first answer that the gateway does not know
  /// the model, in milliseconds. Each answer that still does not know it doubles the wait.
  #[serde(default = "default_unknown_model_pause_ms")]
  pub unknown_model_pause_ms: u64,
  /// The most the wait for a model the gateway does not know grows to, in milliseconds.
  #[serde(default = "default_unknown_model_pause_most_ms")]
  pub unknown_model_pause_most_ms: u64,
}

fn default_max_tokens() -> usize {
  480
}

fn default_query_timeout_ms() -> u64 {
  500
}

fn default_query_instruction() -> String {
  "Given a question, retrieve memories that answer it".to_owned()
}

fn default_recall_instruction() -> String {
  "Given what an assistant is asked or about to do, retrieve the rules, lessons, facts and current state it \
   needs to do it right"
    .to_owned()
}

fn default_model() -> String {
  "embedding".to_owned()
}

fn default_dims() -> usize {
  1024
}

fn default_batch() -> usize {
  32
}

fn default_retry_pause_ms() -> u64 {
  u64::try_from(RETRY_PAUSE.as_millis()).unwrap_or(u64::MAX)
}

fn default_unknown_model_pause_ms() -> u64 {
  u64::try_from(UNKNOWN_MODEL_PAUSE.as_millis()).unwrap_or(u64::MAX)
}

fn default_unknown_model_pause_most_ms() -> u64 {
  u64::try_from(UNKNOWN_MODEL_PAUSE_MOST.as_millis()).unwrap_or(u64::MAX)
}

/// One row's vector as the index holds it: its brain, and the vector scaled to length one.
struct Entry {
  brain_id: i64,
  unit: Vec<f32>,
}

/// The gateway's answer that it does not know the model the configuration names, standing until an answer
/// carries vectors.
struct UnknownModel {
  /// What the answer that opened the state said. The answers that find the state standing leave it alone, so
  /// the journal's notice and the health answer stand from the first of them.
  said: String,
  /// How long the embedder waits before it looks again: the configuration's first pause at the state's opening,
  /// doubled by each answer that still does not know the model, up to the ceiling.
  pause: Duration,
}

/// The vectors of the current model, the embedder's wake, and what the asks came to.
pub struct Vectors {
  pub(crate) config: Option<EmbeddingConfig>,
  http: Option<HttpClient>,
  index: RwLock<HashMap<i64, Entry>>,
  wake: Notify,
  embedded: watch::Sender<u64>,
  vector_asks: AtomicI64,
  word_asks: AtomicI64,
  skipped: AtomicI64,
  last_error: Mutex<Option<String>>,
  unknown_model: Mutex<Option<UnknownModel>>,
}

impl std::fmt::Debug for Vectors {
  fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    out.debug_struct("Vectors").field("config", &self.config).finish_non_exhaustive()
  }
}

impl Vectors {
  /// The vectors of the model the configuration names, or none where it names none.
  pub fn new(config: Option<EmbeddingConfig>) -> Self {
    let http = config.as_ref().and_then(|_| HttpClient::builder().no_proxy().build().ok());
    Self {
      config,
      http,
      index: RwLock::new(HashMap::new()),
      wake: Notify::new(),
      embedded: watch::Sender::new(0),
      vector_asks: AtomicI64::new(0),
      word_asks: AtomicI64::new(0),
      skipped: AtomicI64::new(0),
      last_error: Mutex::new(None),
      unknown_model: Mutex::new(None),
    }
  }

  /// Whether an embedding model is named.
  pub fn configured(&self) -> bool {
    self.config.is_some()
  }

  /// The model the configuration names.
  pub(crate) fn model(&self) -> Option<&str> {
    self.config.as_ref().map(|config| config.model.as_str())
  }

  /// How long one ask waits for its query vectors.
  pub(crate) fn patience(&self) -> Option<Duration> {
    self.config.as_ref().map(|config| Duration::from_millis(config.query_timeout_ms))
  }

  /// The embedder woken: a row may lack a vector.
  pub fn wake(&self) {
    if self.config.is_some() {
      self.wake.notify_one();
    }
  }

  /// A signal raised after every batch the embedder stores.
  pub fn embedded(&self) -> watch::Receiver<u64> {
    self.embedded.subscribe()
  }

  fn failed(&self, why: &str) {
    if let Ok(mut last) = self.last_error.lock() {
      *last = Some(why.to_owned());
    }
  }

  fn answered(&self) {
    if let Ok(mut last) = self.last_error.lock() {
      *last = None;
    }
  }

  /// The gateway answered that it does not know the model the configuration names: the state stands, its pause
  /// grown towards the ceiling by each answer that finds it standing. `true` is where this answer opened the
  /// state; only that answer is said in the journal, so the notice stands once and never on every ask.
  fn note_the_model_unknown(&self, said: &str) -> bool {
    let (first, most) = self.unknown_model_pauses();
    let mut standing = self.unknown_model.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match standing.as_mut() {
      None => {
        *standing = Some(UnknownModel {
          said: said.to_owned(),
          pause: first,
        });
        true
      }
      Some(stood) => {
        stood.pause = stood.pause.mul_f32(2.0).min(most);
        false
      }
    }
  }

  /// An answer came that carries vectors, so the gateway knows the model after all: the state ends. `true` is
  /// where it stood, and that ending is said in the journal once.
  fn note_the_model_known(&self) -> bool {
    let stood = self.unknown_model.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
    stood.is_some()
  }

  /// Why the brain searches by words alone because of the gateway's own table of models: what the answer that
  /// opened the state said, where one stands.
  pub(crate) fn unknown_model(&self) -> Option<String> {
    let standing = self.unknown_model.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    standing.as_ref().map(|stood| stood.said.clone())
  }

  /// How long the embedder waits before it asks the gateway again after an answer that gave no vectors.
  fn retry_pause(&self) -> Duration {
    match &self.config {
      Some(config) => Duration::from_millis(config.retry_pause_ms),
      None => RETRY_PAUSE,
    }
  }

  /// How long the embedder waits before it asks the gateway again while the state that the gateway does not know
  /// the model stands: the pause the answers so far have grown to. Where none stands, the pause the
  /// configuration names for the first answer of a state.
  pub fn unknown_model_pause(&self) -> Duration {
    let (first, _) = self.unknown_model_pauses();
    let standing = self.unknown_model.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    standing.as_ref().map_or(first, |stood| stood.pause)
  }

  /// The pause the configuration names for a model the gateway does not know, and the ceiling it grows to.
  fn unknown_model_pauses(&self) -> (Duration, Duration) {
    match &self.config {
      Some(config) => (
        Duration::from_millis(config.unknown_model_pause_ms),
        Duration::from_millis(config.unknown_model_pause_most_ms),
      ),
      None => (UNKNOWN_MODEL_PAUSE, UNKNOWN_MODEL_PAUSE_MOST),
    }
  }

  /// The texts embedded by the gateway, in their order, or why not: the model unknown, where the gateway
  /// answered that the name it was given is not one it holds, refused where it answered that the ask is not one
  /// it takes, or down otherwise. An answer that carries vectors ends the state the first kind opens, and both
  /// endings of that state are said in the journal, once each.
  async fn embed(
    &self,
    texts: &[String],
    patience: Option<Duration>,
  ) -> Result<Vec<Vec<f32>>, GatewayFault> {
    let (Some(config), Some(http)) = (&self.config, &self.http) else {
      return Err(GatewayFault::Down("no embedding model is named".to_owned()));
    };
    let address = gateway::address(&config.address, "/v1/embeddings");
    let ask = EmbeddingAsk {
      model: &config.model,
      input: texts,
    };
    let answer =
      gateway::post(http, &address, config.unit_key.as_deref(), &config.key_file, patience, &ask)
        .await
        .map_err(GatewayFault::Down)?;
    let status = answer.status();
    if !status.is_success() {
      // The answer's own words say which refusal this is: one naming a model the gateway does not hold is no
      // refusal of the text, and cutting the text is not the answer to it.
      let said = gateway::sentence(&answer.text().await.unwrap_or_default());
      let unknown = status.as_u16() == 400 && said.as_deref().is_some_and(says_the_model_is_unknown);
      let why = gateway::refusal(&address, status, said.as_deref());
      if unknown {
        if self.note_the_model_unknown(&why) {
          eprintln!(
            "bmo-brain: search is by words only: the gateway does not know the model {}: {why}",
            config.model
          );
        }
        return Err(GatewayFault::UnknownModel(why));
      }
      return Err(match status.as_u16() {
        400 => GatewayFault::Refused(why),
        _ => GatewayFault::Down(why),
      });
    }
    if self.note_the_model_known() {
      eprintln!("bmo-brain: search is by meaning again: the gateway knows the model {}", config.model);
    }
    let mut answered: EmbeddingAnswer =
      answer.json().await.map_err(|why| GatewayFault::Down(format!("{address}: {why}")))?;
    answered.data.sort_by_key(|datum| datum.index);
    if answered.data.len() != texts.len() {
      return Err(GatewayFault::Down(format!(
        "{address} answered {} vectors for {} texts",
        answered.data.len(),
        texts.len()
      )));
    }
    let vectors: Vec<Vec<f32>> = answered.data.into_iter().map(|datum| datum.embedding).collect();
    if let Some(wrong) = vectors.iter().find(|vector| vector.len() != config.dims) {
      return Err(GatewayFault::Down(format!(
        "{address} answered {} dimensions; the configuration names {}",
        wrong.len(),
        config.dims
      )));
    }
    Ok(vectors)
  }

  /// `embed` given up on after `patience`, the whole of it, a second key's ask and the answer's body too.
  pub(crate) async fn embed_within(
    &self,
    texts: &[String],
    patience: Duration,
  ) -> Result<Vec<Vec<f32>>, GatewayFault> {
    tokio::time::timeout(patience, self.embed(texts, Some(patience)))
      .await
      .unwrap_or_else(|_| {
        Err(GatewayFault::Down(format!("no query vector within {} ms", patience.as_millis())))
      })
  }

  /// One text embedded, cut to half as many tokens each time the gateway refuses it, down to the fewest: its
  /// vector, none where it was refused even then, or why the gateway gave it no vector.
  async fn embed_one(&self, text: &str, most: f64) -> Result<Option<Vec<f32>>, EmbedFailure> {
    let mut budget = most;
    loop {
      match self.embed(&[cut(text, budget)], None).await {
        Ok(mut vectors) => return Ok(vectors.pop()),
        // An answer that the model is out of the gateway's table ends the ask: cutting the text answers nothing.
        Err(GatewayFault::UnknownModel(why)) => return Err(EmbedFailure::UnknownModel(why)),
        Err(GatewayFault::Refused(_)) if budget > TOKENS_LEAST => budget = (budget / 2.0).max(TOKENS_LEAST),
        // Refused even at the fewest tokens: the text is the model's to refuse only where the gateway takes a
        // text of two letters, else the gateway itself refuses every ask, and nothing is recorded.
        Err(GatewayFault::Refused(why)) => {
          return match self.embed(&[PROBE.to_owned()], None).await {
            Ok(_) => Ok(None),
            Err(_) => Err(EmbedFailure::Failed(format!("{why}, and it refuses a text of two letters too"))),
          };
        }
        Err(GatewayFault::Down(why)) => return Err(EmbedFailure::Failed(why)),
      }
    }
  }
}

/// Why the gateway gave no vectors.
pub(crate) enum GatewayFault {
  /// It answered that the ask is not one it takes: a text too long for the engine's context among them.
  Refused(String),
  /// It answered that the model the ask names is not one it holds.
  UnknownModel(String),
  /// It did not answer, or answered otherwise than with the vectors.
  Down(String),
}

impl GatewayFault {
  fn said(self) -> String {
    match self {
      Self::Refused(why) | Self::UnknownModel(why) | Self::Down(why) => why,
    }
  }
}

/// Why a pass of the embedder came to an end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbedFailure {
  /// The gateway answered that it does not know the model: every search goes by words alone until an answer
  /// says otherwise, and the embedder waits its longer pause, which no write cuts short.
  UnknownModel(String),
  /// The gateway refused an ask, did not answer, or the brain's own reading of it failed.
  Failed(String),
}

impl EmbedFailure {
  fn said(&self) -> &str {
    match self {
      Self::UnknownModel(why) | Self::Failed(why) => why,
    }
  }
}

impl std::fmt::Display for EmbedFailure {
  fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(out, "{}", self.said())
  }
}

/// Whether the gateway's own words say a model is not one it holds. Matched on what the words say about the
/// model rather than on any whole sentence, which the gateway chose before the brain did and may choose again:
/// the words must name a model and say it is not there, so a refusal of a text, which says the text is too long
/// or of the wrong shape, never reads as one.
pub fn says_the_model_is_unknown(said: &str) -> bool {
  let words = said.to_lowercase().replace(['_', '-'], " ");
  words.contains("model") && UNKNOWN_MODEL_SAYS.iter().any(|says| words.contains(says))
}

/// What a gateway's answer may say of a model it does not hold, each read within words that name a model.
const UNKNOWN_MODEL_SAYS: [&str; 7] = [
  "invalid model",
  "unknown model",
  "no such model",
  "model not found",
  "not a valid model",
  "does not exist",
  "not supported",
];

/// A conservative count of a text's tokens, never asking the engine: a CJK or Hangul character counts as one
/// token, any other three characters as one.
pub fn estimated_tokens(text: &str) -> f64 {
  text.chars().map(thirds).sum::<u64>() as f64 / 3.0
}

/// A character's share of the count in thirds of a token, so the count adds up exactly.
fn thirds(c: char) -> u64 {
  if is_cjk(c) { 3 } else { 1 }
}

/// Whether a character is of the CJK scripts or Hangul, each about a token of its own.
fn is_cjk(c: char) -> bool {
  matches!(c as u32,
    0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x3000..=0x303F | 0x3040..=0x30FF | 0x3100..=0x31FF | 0x3200..=0x9FFF
    | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF
    | 0x20000..=0x3FFFF)
}

/// A text cut where the conservative count reaches `budget` tokens; the whole text where it stays under.
pub fn cut(text: &str, budget: f64) -> String {
  let most = (budget * 3.0).floor().max(0.0) as u64;
  let mut spent = 0;
  let mut kept = String::new();
  for c in text.chars() {
    spent += thirds(c);
    if spent > most {
      break;
    }
    kept.push(c);
  }
  kept
}

#[derive(Serialize)]
struct EmbeddingAsk<'a> {
  model: &'a str,
  input: &'a [String],
}

#[derive(Deserialize)]
struct EmbeddingAnswer {
  data: Vec<EmbeddingDatum>,
}

#[derive(Deserialize)]
struct EmbeddingDatum {
  embedding: Vec<f32>,
  #[serde(default)]
  index: usize,
}

/// A vector scaled to length one; none where it has no length.
pub(super) fn unit(vector: &[f32]) -> Option<Vec<f32>> {
  let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
  (length > 0.0).then(|| vector.iter().map(|x| x / length).collect())
}

pub(super) fn dot(a: &[f32], b: &[f32]) -> f32 {
  let length = a.len().min(b.len());
  let ((a, a_rest), (b, b_rest)) = (a[..length].as_chunks::<8>(), b[..length].as_chunks::<8>());
  let tail: f32 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
  // Eight sums apart, which the compiler adds at once where one running sum keeps it to one at a time.
  let mut lanes = [0.0_f32; 8];
  for (x, y) in a.iter().zip(b) {
    for ((lane, x), y) in lanes.iter_mut().zip(x).zip(y) {
      *lane += x * y;
    }
  }
  lanes.iter().sum::<f32>() + tail
}

/// What of a row is embedded, before it is cut: its text, with its recall condition after it.
pub(crate) fn row_text(text: &str, recall_condition: Option<&str>) -> String {
  match recall_condition {
    Some(condition) => format!("{text}\n{condition}"),
    None => text.to_owned(),
  }
}

/// What of a query is embedded: its words after the model's instruction where one is named, the words cut so the
/// whole stays within `budget` tokens by the conservative count.
pub fn query_text(words: &str, instruction: &str, budget: f64) -> String {
  if instruction.trim().is_empty() {
    return cut(words, budget);
  }
  let head = format!("Instruct: {}\nQuery:", instruction.trim());
  let left = (budget - estimated_tokens(&head)).max(0.0);
  format!("{head}{}", cut(words, left))
}

/// What a query's words are embedded for, which decides the instruction they go after.
#[derive(Clone, Copy)]
pub(crate) enum Asking {
  Search,
  Recall,
}

/// A query embedded for one ask: its unit vector, where the model answered.
pub(crate) struct Query {
  pub unit: Vec<f32>,
}

impl Store {
  /// The vectors of the current model of every live row, read into the process.
  pub async fn load_vectors(&self) -> Held<usize> {
    let Some(config) = &self.vectors.config else {
      return Ok(0);
    };
    let rows: Vec<(i64, i64, Vec<f32>)> = sqlx::query_as(
      "SELECT v.memory_id, m.brain_id, v.vector FROM memory_vectors v JOIN memories m ON m.id = v.memory_id \
       WHERE v.model = $1 AND m.status IN ('active', 'pending')",
    )
    .bind(&config.model)
    .fetch_all(&self.pool)
    .await?;
    let count = {
      let mut index = self.vectors.index.write().unwrap_or_else(|poisoned| poisoned.into_inner());
      index.clear();
      for (memory_id, brain_id, vector) in rows {
        if let Some(unit) = unit(&vector) {
          index.insert(memory_id, Entry { brain_id, unit });
        }
      }
      index.len()
    };
    self.load_experience().await?;
    Ok(count)
  }

  /// Every live row lacking a vector of the current model embedded and kept, a batch at a time; once none
  /// lacks one, the other models' vectors deleted. How many rows it embedded, or why the gateway gave it no
  /// vectors, the answer that the model is not one the gateway holds standing apart from the rest.
  pub async fn embed_backlog(&self) -> Result<i64, EmbedFailure> {
    let Some(config) = self.vectors.config.clone() else {
      return Ok(0);
    };
    let mut embedded = 0;
    let most = config.max_tokens as f64;
    self.embed_phrasings(&config).await?;
    loop {
      let lacking: Vec<(i64, i64, String, Option<String>)> = sqlx::query_as(
        "SELECT m.id, m.brain_id, m.text, m.recall_condition FROM memories m WHERE m.status IN ('active', 'pending') AND NOT m.node \
         AND NOT EXISTS (SELECT 1 FROM memory_vectors v WHERE v.memory_id = m.id AND v.model = $1) \
         AND NOT EXISTS (SELECT 1 FROM memory_vector_rejections r WHERE r.memory_id = m.id AND r.model = $1) \
         ORDER BY m.id LIMIT $2",
      )
      .bind(&config.model)
      .bind(i64::try_from(config.batch.max(1)).unwrap_or(32))
      .fetch_all(&self.pool)
      .await
      .map_err(|why| EmbedFailure::Failed(why.to_string()))?;
      if lacking.is_empty() {
        for table in ["memory_vectors", "memory_vector_rejections"] {
          sqlx::query(&format!("DELETE FROM {table} WHERE model <> $1"))
            .bind(&config.model)
            .execute(&self.pool)
            .await
            .map_err(|why| EmbedFailure::Failed(why.to_string()))?;
        }
        return Ok(embedded);
      }
      let texts: Vec<String> = lacking
        .iter()
        .map(|(_, _, text, condition)| cut(&row_text(text, condition.as_deref()), most))
        .collect();
      // A batch the gateway refuses is embedded one text at a time, each cut shorter while it is refused; a text
      // refused even at the fewest tokens is recorded as one the model does not embed.
      let vectors: Vec<Option<Vec<f32>>> = match self.vectors.embed(&texts, None).await {
        Ok(vectors) => vectors.into_iter().map(Some).collect(),
        // An answer that the gateway does not know the model ends the pass at once: the texts are the same
        // texts the next ask would carry, and every one of them would come back the same way.
        Err(GatewayFault::UnknownModel(why)) => {
          self.vectors.failed(&why);
          return Err(EmbedFailure::UnknownModel(why));
        }
        Err(GatewayFault::Refused(_)) => {
          let mut each = Vec::with_capacity(lacking.len());
          for (_, _, text, condition) in &lacking {
            match self.vectors.embed_one(&row_text(text, condition.as_deref()), most).await {
              Ok(vector) => each.push(vector),
              Err(failure) => {
                self.vectors.failed(failure.said());
                return Err(failure);
              }
            }
          }
          each
        }
        Err(GatewayFault::Down(why)) => {
          self.vectors.failed(&why);
          return Err(EmbedFailure::Failed(why));
        }
      };
      self.vectors.answered();
      let at = now();
      for ((memory_id, brain_id, _, _), vector) in lacking.iter().zip(&vectors) {
        let Some(vector) = vector else {
          sqlx::query(
            "INSERT INTO memory_vector_rejections (memory_id, model, rejected_at) VALUES ($1, $2, $3) \
             ON CONFLICT (memory_id, model) DO NOTHING",
          )
          .bind(memory_id)
          .bind(&config.model)
          .bind(at)
          .execute(&self.pool)
          .await
          .map_err(|why| EmbedFailure::Failed(why.to_string()))?;
          continue;
        };
        sqlx::query(
          "INSERT INTO memory_vectors (memory_id, model, dims, vector, embedded_at) VALUES ($1, $2, $3, $4, $5) \
           ON CONFLICT (memory_id, model) DO UPDATE SET dims = $3, vector = $4, embedded_at = $5",
        )
        .bind(memory_id)
        .bind(&config.model)
        .bind(i32::try_from(vector.len()).unwrap_or(i32::MAX))
        .bind(vector)
        .bind(at)
        .execute(&self.pool)
        .await
        .map_err(|why| EmbedFailure::Failed(why.to_string()))?;
        if let Some(unit) = unit(vector) {
          let mut index = self.vectors.index.write().unwrap_or_else(|poisoned| poisoned.into_inner());
          index.insert(
            *memory_id,
            Entry {
              brain_id: *brain_id,
              unit,
            },
          );
        }
        embedded += 1;
      }
      self.vectors.embedded.send_modify(|count| *count = count.wrapping_add(1));
    }
  }

  /// Every phrasing of a live node lacking a vector of the current model embedded, a batch at a time. One the
  /// model refuses keeps the model's name and no vector, so it is not asked again.
  async fn embed_phrasings(&self, config: &EmbeddingConfig) -> Result<(), EmbedFailure> {
    let failed = |why: sqlx::Error| EmbedFailure::Failed(why.to_string());
    let most = config.max_tokens as f64;
    loop {
      let lacking: Vec<(i64, String)> = sqlx::query_as(
        "SELECT p.node_id, p.text FROM node_phrasings p JOIN memories m ON m.id = p.node_id \
         WHERE m.status IN ('active', 'pending') AND p.model IS DISTINCT FROM $1 ORDER BY p.node_id, p.text LIMIT $2",
      )
      .bind(&config.model)
      .bind(i64::try_from(config.batch.max(1)).unwrap_or(32))
      .fetch_all(&self.pool)
      .await
      .map_err(failed)?;
      if lacking.is_empty() {
        return Ok(());
      }
      let texts: Vec<String> = lacking.iter().map(|(_, text)| cut(text, most)).collect();
      let vectors: Vec<Option<Vec<f32>>> = match self.vectors.embed(&texts, None).await {
        Ok(vectors) => vectors.into_iter().map(Some).collect(),
        Err(GatewayFault::UnknownModel(why)) => {
          self.vectors.failed(&why);
          return Err(EmbedFailure::UnknownModel(why));
        }
        Err(GatewayFault::Refused(_)) => {
          let mut each = Vec::with_capacity(lacking.len());
          for (_, text) in &lacking {
            each.push(self.vectors.embed_one(text, most).await?);
          }
          each
        }
        Err(GatewayFault::Down(why)) => {
          self.vectors.failed(&why);
          return Err(EmbedFailure::Failed(why));
        }
      };
      self.vectors.answered();
      for ((node_id, text), vector) in lacking.iter().zip(&vectors) {
        sqlx::query("UPDATE node_phrasings SET model = $3, vector = $4 WHERE node_id = $1 AND text = $2")
          .bind(node_id)
          .bind(text)
          .bind(&config.model)
          .bind(vector)
          .execute(&self.pool)
          .await
          .map_err(failed)?;
      }
      self.vectors.embedded.send_modify(|count| *count = count.wrapping_add(1));
    }
  }

  /// A query's words embedded for one ask, counted as an ask with vectors, by words alone, or skipped where the
  /// gateway gave no vectors; none where it was not embedded. Where the state that the gateway does not know
  /// the model stands, the gateway is asked nothing at all and the ask is one by words alone.
  pub(crate) async fn query_vector(&self, words: &str, asking: Asking) -> Option<Query> {
    if words.trim().is_empty() {
      return None;
    }
    let vectors = &self.vectors;
    // No model named, or one the gateway's answers say it does not hold: the ask goes by words alone and the
    // gateway is asked nothing.
    if !vectors.configured() || vectors.unknown_model().is_some() {
      vectors.word_asks.fetch_add(1, Ordering::Relaxed);
      return None;
    }
    let Some(config) = &vectors.config else {
      return None;
    };
    let instruction = match asking {
      Asking::Search => &config.query_instruction,
      Asking::Recall => &config.recall_instruction,
    };
    let text = query_text(words, instruction, config.max_tokens as f64);
    let patience = Duration::from_millis(config.query_timeout_ms);
    match vectors.embed_within(&[text], patience).await {
      Ok(mut answered) => {
        vectors.answered();
        match answered.pop().as_deref().and_then(unit) {
          Some(unit) => {
            vectors.vector_asks.fetch_add(1, Ordering::Relaxed);
            Some(Query { unit })
          }
          None => {
            vectors.word_asks.fetch_add(1, Ordering::Relaxed);
            None
          }
        }
      }
      // An answer that the gateway does not know the model is no skipped ask: it is the answer that opens the
      // state in which every further search asks the gateway nothing at all.
      Err(GatewayFault::UnknownModel(why)) => {
        vectors.failed(&why);
        vectors.word_asks.fetch_add(1, Ordering::Relaxed);
        None
      }
      Err(fault) => {
        vectors.failed(&fault.said());
        vectors.skipped.fetch_add(1, Ordering::Relaxed);
        vectors.word_asks.fetch_add(1, Ordering::Relaxed);
        None
      }
    }
  }

  /// The rows of a brain nearest any of these unit vectors, nearest first, each with the greatest of its cosines
  /// with them; none where no vector is given.
  pub(crate) fn nearest(&self, brain_id: i64, units: &[Vec<f32>]) -> Vec<(i64, f64)> {
    let index = self.vectors.index.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut near: Vec<(i64, f64)> = index
      .iter()
      .filter(|(_, entry)| entry.brain_id == brain_id)
      .filter_map(|(id, entry)| {
        let greatest = units.iter().map(|unit| dot(&entry.unit, unit)).reduce(f32::max);
        greatest.map(|cosine| (*id, f64::from(cosine)))
      })
      .collect();
    near.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    near
  }

  /// The unit vectors the index holds of these rows under the current model; a row holding none is absent.
  pub(crate) fn units_of(&self, ids: &[i64]) -> std::collections::HashMap<i64, Vec<f32>> {
    let index = self.vectors.index.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    ids
      .iter()
      .filter_map(|id| index.get(id).map(|entry| (*id, entry.unit.clone())))
      .collect()
  }

  /// These rows let go of the index: they are no longer live.
  pub(crate) fn forget_vectors(&self, ids: &[i64]) {
    if ids.is_empty() {
      return;
    }
    let mut index = self.vectors.index.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    for id in ids {
      index.remove(id);
    }
  }

  /// The embedding model's settings and what its vectors and asks came to, for the health answer.
  pub async fn embedding_health(&self) -> Option<EmbeddingHealth> {
    let config = self.vectors.config.as_ref()?;
    let counts: Result<(i64, i64), sqlx::Error> = sqlx::query_as(
      "SELECT COUNT(*) FILTER (WHERE EXISTS (SELECT 1 FROM memory_vectors v WHERE v.memory_id = m.id \
       AND v.model = $1)), COUNT(*) FILTER (WHERE NOT EXISTS (SELECT 1 FROM memory_vectors v \
       WHERE v.memory_id = m.id AND v.model = $1) AND NOT EXISTS (SELECT 1 FROM memory_vector_rejections r \
       WHERE r.memory_id = m.id AND r.model = $1)) FROM memories m WHERE m.status IN ('active', 'pending') \
       AND NOT m.node",
    )
    .bind(&config.model)
    .fetch_one(&self.pool)
    .await;
    let (vectorised, lacking) = counts.unwrap_or_default();
    let rejected: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM memory_vector_rejections r JOIN memories m ON m.id = r.memory_id \
       WHERE r.model = $1 AND m.status IN ('active', 'pending')",
    )
    .bind(&config.model)
    .fetch_one(&self.pool)
    .await
    .unwrap_or_default();
    let vectors = &self.vectors;
    let unknown_model = vectors.unknown_model();
    Some(EmbeddingHealth {
      address: config.address.clone(),
      key_file: config.key_file.display().to_string(),
      model: config.model.clone(),
      dims: i64::try_from(config.dims).unwrap_or(i64::MAX),
      batch: i64::try_from(config.batch).unwrap_or(i64::MAX),
      vectorised,
      lacking,
      rejected,
      max_tokens: i64::try_from(config.max_tokens).unwrap_or(i64::MAX),
      query_instruction: config.query_instruction.clone(),
      vector_asks: vectors.vector_asks.load(Ordering::Relaxed),
      word_asks: vectors.word_asks.load(Ordering::Relaxed),
      vector_skipped: vectors.skipped.load(Ordering::Relaxed),
      searches_by: if unknown_model.is_some() { "words-only" } else { "meaning" }.to_owned(),
      unknown_model,
      last_error: vectors.last_error.lock().ok().and_then(|last| last.clone()),
    })
  }
}

/// The embedder, running until it is aborted: it fills the rows lacking a vector whenever a write wakes it, and
/// after a pause where the gateway gave no vectors. Where the gateway's answers say it does not know the model,
/// the pause is the longer one that grows towards its ceiling, and a wake asks the gateway nothing at all.
pub fn stand(store: Store) -> JoinHandle<()> {
  tokio::spawn(async move {
    if !store.vectors.configured() {
      return;
    }
    loop {
      match store.embed_backlog().await {
        Ok(_) => store.vectors.wake.notified().await,
        Err(EmbedFailure::Failed(why)) => {
          eprintln!("bmo-brain: the embedder could not embed: {why}");
          tokio::select! {
            () = tokio::time::sleep(store.vectors.retry_pause()) => {}
            () = store.vectors.wake.notified() => {}
          }
        }
        Err(EmbedFailure::UnknownModel(_)) => {
          // The journal already says search is by words only and why. A write wakes the embedder to no ask: the
          // wake is taken and the pause runs out, and only then does it look at the gateway's table again.
          let again = tokio::time::Instant::now() + store.vectors.unknown_model_pause();
          loop {
            tokio::select! {
              () = tokio::time::sleep_until(again) => break,
              () = store.vectors.wake.notified() => {}
            }
          }
        }
      }
    }
  })
}

/// How many of the nearest rows a search reads past the ones it keeps, for the rows its own filters leave out.
const SCANNED_PER_KEPT: usize = 10;

/// Reciprocal Rank Fusion of ranked lists of ids, each id with the score it is ranked by, highest first: each
/// id's sum over the lists it stands in of 1 / (k + its rank there), a rank counted from one and shared by the
/// ids of equal score, so rows a list cannot tell apart stay equal.
pub(crate) fn fuse(lists: &[&[(i64, f64)]], k: f64) -> HashMap<i64, f64> {
  let mut fused: HashMap<i64, f64> = HashMap::new();
  for list in lists {
    let mut rank = 0;
    for (place, (id, score)) in list.iter().enumerate() {
      if place == 0 || list[place - 1].1 != *score {
        rank = place + 1;
      }
      *fused.entry(*id).or_default() += 1.0 / (k + rank as f64);
    }
  }
  fused
}

impl Store {
  /// The live rows of a brain nearest any of these unit vectors (`nearest`), nearest first with their cosine,
  /// as many as a search keeping `kept` of them reads; rows found no longer live let go of the index.
  pub(crate) async fn nearest_live(
    &self,
    conn: &mut sqlx::PgConnection,
    brain_id: i64,
    units: &[Vec<f32>],
    kept: usize,
  ) -> Held<Vec<(i64, f64)>> {
    let mut near = self.nearest(brain_id, units);
    near.truncate(kept.saturating_mul(SCANNED_PER_KEPT));
    let ids: Vec<i64> = near.iter().map(|(id, _)| *id).collect();
    let dead = self.forget_dead(conn, &ids).await?;
    near.retain(|(id, _)| !dead.contains(id));
    Ok(near)
  }

  /// Those of these rows that are no longer live, let go of the index.
  async fn forget_dead(&self, conn: &mut sqlx::PgConnection, ids: &[i64]) -> Held<Vec<i64>> {
    let dead: Vec<i64> = sqlx::query_scalar(
      "SELECT id FROM memories WHERE id = ANY($1) AND status NOT IN ('active', 'pending')",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    self.forget_vectors(&dead);
    Ok(dead)
  }
}
