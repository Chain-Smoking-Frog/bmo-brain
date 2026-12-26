//! The brain's store: its database, the rules every member is held to, and the events each change publishes
//! in the same transaction as the change. Each resource is a module of its own; the routes and the clock both
//! work through them.

pub mod addressing;
mod anchors;
pub mod base;
pub mod baseline;
mod block;
pub mod brains;
mod conflicts;
pub mod consolidation;
mod cues;
pub mod duplicates;
pub mod events;
mod experience;
pub mod files;
mod filter;
pub mod held;
mod layers;
pub mod learning;
mod matching;
pub mod misses;
pub mod moves;
pub(crate) mod nodes;
pub mod orgs;
pub mod people;
mod persona;
pub mod ranking;
pub(crate) mod reading;
mod readings;
pub mod recall;
mod recall_times;
pub(crate) mod recalls;
pub mod rerank;
pub mod rooms;
mod rows;
pub mod rules;
mod schedules;
pub mod score;
pub(crate) mod shared;
pub mod sheets;
mod signals;
pub mod spread;
mod subjects;
pub mod tallies;
pub(crate) mod tending;
mod types;
mod uses;
pub mod vectors;
pub mod versions;
pub mod waking;
pub mod words;

use std::time::{SystemTime, UNIX_EPOCH};

use bmo_brain_client::{NodeRef, Page};
use serde::Serialize;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use tokio::sync::watch;

use versions::{MEMORY_COLUMNS, MemoryRow};

use crate::base::ClassifierConfig;

/// The migrations, built into the binary.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Why a request was not carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
  /// The request is not the shape the route takes; the sentence names what is wrong.
  BadRequest(String),
  /// The writer's standing does not allow the change.
  Forbidden(String),
  /// Nothing stands at the key named.
  NotFound(String),
  /// The member's state does not allow the change, which includes a row a holder keeps from every other
  /// writer: only that holder's own next declaration or a withdrawal of its key ends it.
  Conflict(String),
  /// A node near the one a write would make stands already.
  SimilarNode(String, Vec<NodeRef>),
  /// A schedule reads the public holidays of a country none are known for.
  HolidaysUnknown(String),
  /// The member stood once and is let go of.
  Gone(String),
  /// The store failed.
  Failed(String),
}

impl std::fmt::Display for Fault {
  fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::BadRequest(why)
      | Self::Forbidden(why)
      | Self::NotFound(why)
      | Self::Conflict(why)
      | Self::SimilarNode(why, _)
      | Self::HolidaysUnknown(why)
      | Self::Gone(why)
      | Self::Failed(why) => out.write_str(why),
    }
  }
}

impl From<sqlx::Error> for Fault {
  fn from(error: sqlx::Error) -> Self {
    Self::Failed(format!("The brain's database failed: {error}."))
  }
}

/// What a store call answers.
pub type Held<T> = Result<T, Fault>;

pub use rules::Rules;

/// The database, the rules the brain reads by, and the signal every committed change raises so waiting
/// readers look again.
#[derive(Debug, Clone)]
pub struct Store {
  pub pool: PgPool,
  pub rules: Rules,
  pub vectors: std::sync::Arc<vectors::Vectors>,
  pub reranker: std::sync::Arc<rerank::Reranker>,
  reading: std::sync::Arc<reading::Kept>,
  recalls: std::sync::Arc<recalls::Recalls>,
  readings: std::sync::Arc<readings::Readings>,
  experience: std::sync::Arc<experience::Experience>,
  /// Whether a recall gathers the rows a tending checks: every row the words or nodes match stands, past no
  /// threshold and no scoring place.
  gathering: bool,
  /// Whether a recall answers the rows a reading would judge, to measure what a checked ask reaches.
  measuring: bool,
  /// What a schedule takes where it names no zone or country.
  pub(crate) scheduling: std::sync::Arc<schedules::Scheduling>,
  /// The brains a tending is running over.
  pub(crate) tending: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<i64>>>,
  moved: watch::Sender<u64>,
}

impl Store {
  /// The store over a database address, not yet connected: it connects on its first use.
  pub fn lazy(address: &str) -> Result<Self, String> {
    let options: PgConnectOptions =
      address.parse().map_err(|why| format!("the database address: {why}"))?;
    Ok(Self::over(PgPoolOptions::new().max_connections(16).connect_lazy_with(options)))
  }

  /// The store over a pool already made, reading by the default rules.
  pub fn over(pool: PgPool) -> Self {
    Self {
      pool,
      rules: Rules::default(),
      vectors: std::sync::Arc::new(vectors::Vectors::new(None)),
      reranker: std::sync::Arc::new(rerank::Reranker::new(None)),
      reading: std::sync::Arc::default(),
      recalls: std::sync::Arc::default(),
      readings: std::sync::Arc::default(),
      experience: std::sync::Arc::default(),
      gathering: false,
      measuring: false,
      scheduling: std::sync::Arc::default(),
      tending: std::sync::Arc::default(),
      moved: watch::Sender::new(0),
    }
  }

  /// The same store searching by meaning with the embedding model named, or by words alone where none is.
  pub fn embedding(mut self, config: Option<vectors::EmbeddingConfig>) -> Self {
    self.vectors = std::sync::Arc::new(vectors::Vectors::new(config));
    self
  }

  /// The same store ranking a recall's searched part again by the reranker named, or by no reranker.
  pub fn reranking(mut self, config: Option<rerank::RerankerConfig>) -> Self {
    self.reranker = std::sync::Arc::new(rerank::Reranker::new(config));
    self
  }

  /// The same store reading each answered ask's best rows again by the chat model named, or by none.
  pub fn classifying(mut self, config: Option<ClassifierConfig>) -> Self {
    self.readings = std::sync::Arc::new(readings::Readings::new(config));
    self
  }

  /// The same store settling schedules by these defaults.
  pub fn scheduling(mut self, config: Option<crate::config::ScheduleConfig>) -> Self {
    self.scheduling = std::sync::Arc::new(schedules::Scheduling::of(config));
    self
  }

  /// The same store reading by these rules.
  pub fn by(mut self, rules: Rules) -> Self {
    self.rules = rules;
    self
  }

  /// The migrations run, from the baseline (docs/design.md, 「The schema」).
  pub async fn migrate(&self) -> Result<(), String> {
    baseline::migrate(&self.pool).await
  }

  /// Why the store cannot answer, or nothing where it can.
  pub async fn unready(&self) -> Option<String> {
    match sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&self.pool).await {
      Ok(_) => None,
      Err(why) => Some(format!("The database does not answer: {why}.")),
    }
  }

  /// A signal raised after every committed change.
  pub fn moved(&self) -> watch::Receiver<u64> {
    self.moved.subscribe()
  }

  pub(crate) async fn begin(&self) -> Held<Transaction<'static, Postgres>> {
    Ok(self.pool.begin().await?)
  }

  /// A recall's transaction, whose commit waits for no write to disk: what it records is a use, a mark and a
  /// count, lost at most with the database's own crash.
  pub(crate) async fn begin_recall(&self) -> Held<Transaction<'static, Postgres>> {
    let mut tx = self.begin().await?;
    sqlx::query("SET LOCAL synchronous_commit = off").execute(&mut *tx).await?;
    Ok(tx)
  }

  /// A recall's transaction committed. It publishes no event and writes nothing to embed, so no reader and no
  /// embedder is told.
  pub(crate) async fn commit_recall(&self, tx: Transaction<'static, Postgres>) -> Held<()> {
    Ok(tx.commit().await?)
  }

  /// A transaction committed, and every waiting reader told.
  pub(crate) async fn commit(&self, tx: Transaction<'static, Postgres>) -> Held<()> {
    tx.commit().await?;
    self.moved.send_modify(|count| *count = count.wrapping_add(1));
    self.vectors.wake();
    Ok(())
  }

  pub(crate) async fn connection(&self) -> Held<sqlx::pool::PoolConnection<Postgres>> {
    Ok(self.pool.acquire().await?)
  }
}

/// Now, in epoch milliseconds.
pub fn now() -> i64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
    .unwrap_or(0)
}

/// The types a new row is compared with no other in: an episode records what happened, and a persona is rendered
/// whole.
const UNCOMPARED: [&str; 2] = ["episode", "persona"];

/// How many items a page holds where the caller names none, and at most.
pub const PAGE: i64 = 50;
pub const MOST: i64 = 500;

/// The memory rows of these numbers, in no order of its own.
pub(crate) async fn rows_of(conn: &mut PgConnection, ids: &[i64]) -> Held<Vec<MemoryRow>> {
  Ok(
    sqlx::query_as(&format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ANY($1)"))
      .bind(ids)
      .fetch_all(conn)
      .await?,
  )
}

/// The page size asked for, or why it is refused.
pub(crate) fn limit(asked: Option<i64>) -> Held<i64> {
  limit_within(asked, PAGE, MOST)
}

/// The limit asked for, `unasked` where none is, or why one outside 1 to `most` is refused.
pub(crate) fn limit_within(asked: Option<i64>, unasked: i64, most: i64) -> Held<i64> {
  match asked {
    None => Ok(unasked),
    Some(limit) if (1..=most).contains(&limit) => Ok(limit),
    Some(limit) => Err(Fault::BadRequest(format!("limit is {limit}; it is 1 to {most}."))),
  }
}

/// A page of `limit` items out of `limit + 1` read, saying whether more stand.
pub(crate) fn page<T>(mut items: Vec<T>, limit: i64) -> Page<T> {
  let limit = usize::try_from(limit).unwrap_or(usize::MAX);
  let more = items.len() > limit;
  items.truncate(limit);
  Page { items, more }
}

/// The lock every event is published under, so event numbers are committed in the order they grow.
const EVENT_ORDER: i64 = 0x0062_7261_696e;

/// An event published in the transaction of the change it tells of.
pub(crate) async fn publish<T: Serialize>(
  conn: &mut PgConnection,
  kind: &str,
  scope: Option<&str>,
  data: &T,
) -> Held<()> {
  let data = serde_json::to_value(data).map_err(|why| Fault::Failed(why.to_string()))?;
  sqlx::query("SELECT pg_advisory_xact_lock($1)")
    .bind(EVENT_ORDER)
    .execute(&mut *conn)
    .await?;
  sqlx::query("INSERT INTO events (kind, scope, at, data) VALUES ($1, $2, $3, $4)")
    .bind(kind)
    .bind(scope)
    .bind(now())
    .bind(sqlx::types::Json(data))
    .execute(&mut *conn)
    .await?;
  Ok(())
}

/// A key: 1 to 200 characters, none of them a control character or whitespace. A key never stands in a
/// path, so a slash is as good a character as any other.
pub(crate) fn key(field: &str, value: &str) -> Held<()> {
  let length = value.chars().count();
  let fits = (1..=200).contains(&length) && !value.chars().any(|c| c.is_control() || c.is_whitespace());
  if fits {
    Ok(())
  } else {
    Err(Fault::BadRequest(format!(
      "{field} {value:?} is no key: 1 to 200 characters, none of them a control character or whitespace."
    )))
  }
}

/// A text that is not blank and at most `most` characters.
pub(crate) fn text(field: &str, value: &str, most: usize) -> Held<()> {
  if value.trim().is_empty() {
    return Err(Fault::BadRequest(format!("{field} is blank.")));
  }
  let length = value.chars().count();
  if length > most {
    return Err(Fault::BadRequest(format!("{field} is {length} characters; it is at most {most}.")));
  }
  Ok(())
}

/// The most characters a row's text holds.
pub const TEXT_MOST: usize = 64_000;

/// A comma-separated list as its items, blanks left out.
pub(crate) fn listed(value: Option<&str>) -> Vec<String> {
  value
    .unwrap_or_default()
    .split(',')
    .map(str::trim)
    .filter(|item| !item.is_empty())
    .map(str::to_owned)
    .collect()
}

/// How many rows a statement changed.
pub(crate) fn count(done: &sqlx::postgres::PgQueryResult) -> i64 {
  i64::try_from(done.rows_affected()).unwrap_or(i64::MAX)
}

/// A pattern matching a text holding these words, any case, with LIKE's own marks taken literally.
pub(crate) fn holding(words: &str) -> String {
  let escaped = words.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
  format!("%{escaped}%")
}
