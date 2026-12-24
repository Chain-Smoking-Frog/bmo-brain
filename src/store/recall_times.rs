//! The time each counted recall took, kept for reading later (docs/design.md, 「Recall」): a row written once the
//! recall is answered, or left, holding no words of the ask, and what the rows of a span of time come to.

use bmo_brain_client::{KeptRecall, RecallReport, RecallReportQuery};
use sqlx::FromRow;

use super::{Held, Store, now};

/// The slowest recalls a report names.
const SLOWEST: i64 = 10;

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// One recall as it is kept, its times in milliseconds.
pub(crate) struct Timed {
  pub(crate) brain_id: i64,
  pub(crate) purpose: &'static str,
  pub(crate) total_ms: i64,
  /// The time of reading, of embedding, of ranking and of choosing.
  pub(crate) stages: [i64; 4],
  /// The rows the reranker was to score within the recall, and those it did.
  pub(crate) to_rank: usize,
  pub(crate) ranked: usize,
  pub(crate) by_meaning: Option<bool>,
  pub(crate) outcome: &'static str,
}

#[derive(FromRow)]
struct Sums {
  recalls: i64,
  over: i64,
  short: i64,
  cut: i64,
  median_ms: Option<i64>,
  p95_ms: Option<i64>,
  max_ms: Option<i64>,
  reading_median_ms: Option<i64>,
  embedding_median_ms: Option<i64>,
  ranking_median_ms: Option<i64>,
  choosing_median_ms: Option<i64>,
  ranked_all: i64,
  ranked_some: i64,
  ranked_none: i64,
}

#[derive(FromRow)]
struct Row {
  brain_id: i64,
  at: i64,
  purpose: String,
  total_ms: i64,
  reading_ms: i64,
  embedding_ms: i64,
  ranking_ms: i64,
  choosing_ms: i64,
  to_rank: i32,
  ranked: i32,
  by_meaning: Option<bool>,
  outcome: String,
}

fn median(column: &str, share: &str) -> String {
  format!("round(percentile_cont({share}) WITHIN GROUP (ORDER BY {column}))::bigint")
}

impl Store {
  /// The recall's row written on a task of its own, which no answer waits for; a brain gone meanwhile keeps
  /// none.
  pub(crate) fn keep_recall_time(&self, timed: Timed) {
    let (pool, at) = (self.pool.clone(), now());
    tokio::spawn(async move {
      let rows = |count: usize| i32::try_from(count).unwrap_or(i32::MAX);
      let [reading, embedding, ranking, choosing] = timed.stages;
      let written = sqlx::query(
        "INSERT INTO recall_times (brain_id, at, purpose, total_ms, reading_ms, embedding_ms, ranking_ms, \
         choosing_ms, to_rank, ranked, by_meaning, outcome) \
         SELECT id, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12 FROM brains WHERE id = $1",
      )
      .bind(timed.brain_id)
      .bind(at)
      .bind(timed.purpose)
      .bind(timed.total_ms)
      .bind(reading)
      .bind(embedding)
      .bind(ranking)
      .bind(choosing)
      .bind(rows(timed.to_rank))
      .bind(rows(timed.ranked))
      .bind(timed.by_meaning)
      .bind(timed.outcome)
      .execute(&pool)
      .await;
      if let Err(why) = written {
        eprintln!("bmo-brain: a recall's times are not kept: {why}");
      }
    });
  }

  /// What the recalls kept from `since` to `until` came to; the day up to now where neither is said.
  pub async fn recall_report(&self, query: &RecallReportQuery) -> Held<RecallReport> {
    let until = query.until.unwrap_or_else(now);
    let since = query.since.unwrap_or_else(|| until.saturating_sub(DAY_MS));
    let mut conn = self.connection().await?;
    let sums: Sums = sqlx::query_as(&format!(
      "SELECT count(*) AS recalls, count(*) FILTER (WHERE total_ms > $3) AS over, \
       count(*) FILTER (WHERE outcome = 'short') AS short, count(*) FILTER (WHERE outcome = 'cut') AS cut, \
       {} AS median_ms, {} AS p95_ms, max(total_ms) AS max_ms, {} AS reading_median_ms, \
       {} AS embedding_median_ms, {} AS ranking_median_ms, {} AS choosing_median_ms, \
       count(*) FILTER (WHERE to_rank > 0 AND ranked >= to_rank) AS ranked_all, \
       count(*) FILTER (WHERE ranked > 0 AND ranked < to_rank) AS ranked_some, \
       count(*) FILTER (WHERE to_rank > 0 AND ranked = 0) AS ranked_none \
       FROM recall_times WHERE at >= $1 AND at <= $2",
      median("total_ms", "0.5"),
      median("total_ms", "0.95"),
      median("reading_ms", "0.5"),
      median("embedding_ms", "0.5"),
      median("ranking_ms", "0.5"),
      median("choosing_ms", "0.5"),
    ))
    .bind(since)
    .bind(until)
    .bind(self.rules.recall_ms)
    .fetch_one(&mut *conn)
    .await?;
    let slowest: Vec<Row> = sqlx::query_as(
      "SELECT brain_id, at, purpose, total_ms, reading_ms, embedding_ms, ranking_ms, choosing_ms, to_rank, \
       ranked, by_meaning, outcome FROM recall_times WHERE at >= $1 AND at <= $2 \
       ORDER BY total_ms DESC, id DESC LIMIT $3",
    )
    .bind(since)
    .bind(until)
    .bind(SLOWEST)
    .fetch_all(&mut *conn)
    .await?;
    Ok(RecallReport {
      since,
      until,
      recalls: sums.recalls,
      over: sums.over,
      short: sums.short,
      cut: sums.cut,
      median_ms: sums.median_ms,
      p95_ms: sums.p95_ms,
      max_ms: sums.max_ms,
      reading_median_ms: sums.reading_median_ms,
      embedding_median_ms: sums.embedding_median_ms,
      ranking_median_ms: sums.ranking_median_ms,
      choosing_median_ms: sums.choosing_median_ms,
      ranked_all: sums.ranked_all,
      ranked_some: sums.ranked_some,
      ranked_none: sums.ranked_none,
      reads_waiting: self.reads_waiting(),
      slowest: slowest
        .into_iter()
        .map(|row| KeptRecall {
          brain_id: row.brain_id,
          at: row.at,
          purpose: row.purpose,
          total_ms: row.total_ms,
          reading_ms: row.reading_ms,
          embedding_ms: row.embedding_ms,
          ranking_ms: row.ranking_ms,
          choosing_ms: row.choosing_ms,
          to_rank: i64::from(row.to_rank),
          ranked: i64::from(row.ranked),
          by_meaning: row.by_meaning,
          outcome: row.outcome,
        })
        .collect(),
    })
  }
}
