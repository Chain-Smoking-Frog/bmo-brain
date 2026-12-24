//! The times a recall leaves (docs/design.md, 「Recall」) and what `GET /recall-times` makes of them.

use std::sync::atomic::Ordering;

use bmo_brain_client::{RecallAsk, RecallReportQuery, Rules};
use sqlx::PgPool;

use crate::support::{Served, TOKEN, brain_of, later, until};
use crate::vectors::Gateway;

fn ask(words: &str) -> RecallAsk {
  RecallAsk {
    words: words.to_owned(),
    record: Some(false),
    ..RecallAsk::default()
  }
}

/// The outcomes and purposes of the rows kept, once there are this many.
async fn kept(pool: &PgPool, rows: usize) -> Vec<(String, String)> {
  let from = std::time::Instant::now();
  loop {
    let kept: Vec<(String, String)> = sqlx::query_as("SELECT outcome, purpose FROM recall_times")
      .fetch_all(pool)
      .await
      .unwrap();
    if kept.len() >= rows {
      return kept;
    }
    assert!(from.elapsed().as_secs() < 60, "{kept:?}");
    tokio::task::yield_now().await;
  }
}

fn one(outcome: &str) -> Vec<(String, String)> {
  vec![(outcome.to_owned(), "turn".to_owned())]
}

#[tokio::test]
async fn an_answered_recall_leaves_one_row() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;

  served.client.recall(brain, &ask("orchard")).await.unwrap();

  assert_eq!(kept(&served.store.pool, 1).await, one("whole"));
}

#[tokio::test]
async fn a_recall_answered_short_leaves_one_row() {
  let gateway = Gateway::new().await;
  gateway.gate.hanging.store(true, Ordering::SeqCst);
  let rules = Rules {
    recall_ms: 300,
    answer_reserve_ms: 0,
    short_before_ms: 250,
    answer_before_ms: 200,
    ..Rules::default()
  };
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  let brain = brain_of(&served.client).await;

  served.client.recall(brain, &ask("orchard")).await.unwrap();

  assert_eq!(kept(&served.store.pool, 1).await, one("short"));
}

#[tokio::test]
async fn a_recall_its_caller_left_leaves_one_row() {
  let gateway = Gateway::new().await;
  gateway.gate.hanging.store(true, Ordering::SeqCst);
  let rules = Rules {
    recall_ms: 60_000,
    ..Rules::default()
  };
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  let brain = brain_of(&served.client).await;
  let client = served.with_token(TOKEN);
  let caller = tokio::spawn(async move { client.recall(brain, &ask("orchard")).await });
  until(|| gateway.gate.asks.load(Ordering::SeqCst) == 1).await;
  later(5).await;
  caller.abort();

  assert_eq!(kept(&served.store.pool, 1).await, one("cut"));
}

#[tokio::test]
async fn the_report_reads_the_median_and_the_count_past_the_time_of_the_span_asked() {
  let rules = Rules {
    recall_ms: 1_000,
    ..Rules::default()
  };
  let served = Served::ruled(rules).await;
  let brain = brain_of(&served.client).await;
  // A time, how it ended and the rows to rank and ranked; the last is before the span.
  for (at, total, outcome, to_rank, ranked) in [
    (1_000, 100, "whole", 0, 0),
    (1_001, 200, "whole", 48, 48),
    (1_002, 300, "whole", 48, 16),
    (1_003, 400, "cut", 48, 0),
    (1_004, 1_500, "short", 48, 0),
    (10, 9_000, "whole", 48, 0),
  ] {
    sqlx::query(
      "INSERT INTO recall_times (brain_id, at, purpose, total_ms, reading_ms, embedding_ms, ranking_ms, \
       choosing_ms, to_rank, ranked, by_meaning, outcome) VALUES ($1, $2, 'turn', $3, $3, 0, 0, 0, $4, $5, \
       NULL, $6)",
    )
    .bind(brain)
    .bind(i64::from(at))
    .bind(i64::from(total))
    .bind(to_rank)
    .bind(ranked)
    .bind(outcome)
    .execute(&served.store.pool)
    .await
    .unwrap();
  }
  let span = RecallReportQuery {
    since: Some(1_000),
    until: Some(2_000),
  };

  let report = served.client.recall_times(&span).await.unwrap();

  assert_eq!((report.recalls, report.over, report.short, report.cut), (5, 1, 1, 1));
  assert_eq!(
    (report.median_ms, report.max_ms, report.reading_median_ms),
    (Some(300), Some(1_500), Some(300))
  );
  assert_eq!((report.ranked_all, report.ranked_some, report.ranked_none), (1, 1, 2));
  assert_eq!(
    report.slowest.iter().map(|kept| kept.total_ms).collect::<Vec<_>>(),
    [1_500, 400, 300, 200, 100]
  );
}
