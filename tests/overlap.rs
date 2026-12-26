//! A merge under way beside a read of the same brain: both succeed. Each test holds the middle row of a merge,
//! starts both sides so that they meet on the rows around it, and lets it go.

use crate::support;

use bmo_brain::store::Store;
use bmo_brain_client::{
  Answer, DuplicatesQuery, Memory, MemoryMerge, NewMemory, RecallAsk, Rules, SimilarAsk,
  UnconsolidatedQuery,
};
use sqlx::{PgPool, Postgres, Transaction};
use support::{Served, TOKEN, backends, brain_for, until_backends};
use tokio::task::JoinHandle;

const WAITING: &str = "wait_event_type = 'Lock'";

async fn row(served: &Served, brain: i64, text: &str) -> i64 {
  let memory = NewMemory {
    kind: "note".to_owned(),
    text: text.to_owned(),
    importance: Some(5),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  served.client.memory_add(brain, &memory).await.unwrap().id
}

async fn held(pool: &PgPool, id: i64) -> Transaction<'static, Postgres> {
  let mut holder = pool.begin().await.unwrap();
  sqlx::query("SELECT 1 FROM memories WHERE id = $1 FOR UPDATE")
    .bind(id)
    .execute(&mut *holder)
    .await
    .unwrap();
  holder
}

/// A merge of these rows, started and waiting for the held one of them.
async fn merging(served: &Served, brain: i64, ids: &[i64]) -> JoinHandle<Answer<Memory>> {
  let client = served.with_token(TOKEN);
  let merge = MemoryMerge {
    memory_ids: ids.to_vec(),
    kind: "note".to_owned(),
    text: "One note of three.".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let merging = tokio::spawn(async move { client.memory_merge(brain, &merge).await });
  until_backends(&served.store.pool, WAITING, |waiting| waiting == 1).await;
  merging
}

async fn unindexed(store: &Store, brain: i64) -> Vec<i64> {
  sqlx::query_scalar("SELECT id FROM memories WHERE brain_id = $1 AND words IS NULL ORDER BY id")
    .bind(brain)
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_recall_beside_a_merge_fails_neither_and_counts_its_use() {
  let served = Served::ruled(Rules {
    recall_ms: 30_000,
    ..Rules::default()
  })
  .await;
  let brain = brain_for(&served.client, "agent-a").await;
  let pool = &served.store.pool;
  let first = row(&served, brain, "The ladder is in the loft.").await;
  let middle = row(&served, brain, "The kiln fires at dawn.").await;
  let ask = RecallAsk {
    words: "ladder".to_owned(),
    record: Some(false),
    ..Default::default()
  };
  served.client.recall(brain, &ask).await.unwrap();
  let last = row(&served, brain, "The well is deep.").await;
  assert_eq!(unindexed(&served.store, brain).await, [last]);

  let holder = held(pool, middle).await;
  let merge = merging(&served, brain, &[first, middle, last]).await;
  let recorded = RecallAsk {
    record: None,
    ..ask
  };
  served.client.recall(brain, &recorded).await.unwrap();
  until_backends(pool, WAITING, |waiting| waiting == 2).await;
  holder.commit().await.unwrap();

  let merged = merge.await.unwrap();
  until_backends(pool, "state <> 'idle'", |busy| busy == 0).await;
  let hits: i64 = sqlx::query_scalar("SELECT hits::bigint FROM memories WHERE id = $1")
    .bind(first)
    .fetch_one(pool)
    .await
    .unwrap();
  assert!(merged.is_ok() && hits == 1, "merge: {merged:?}, hits: {hits}");
}

#[derive(Clone, Copy, Debug)]
enum Read {
  Similar,
  Duplicates,
  Unconsolidated,
}

#[tokio::test]
async fn the_reads_that_index_words_beside_a_merge_fail_neither() {
  let served = Served::new().await;
  let pool = &served.store.pool;
  let mut failed = Vec::new();
  for (agent, read) in [
    ("agent-a", Read::Similar),
    ("agent-b", Read::Duplicates),
    ("agent-c", Read::Unconsolidated),
  ] {
    let brain = brain_for(&served.client, agent).await;
    let first = row(&served, brain, "The ladder is in the loft.").await;
    let middle = row(&served, brain, "The kiln fires at dawn.").await;
    let last = row(&served, brain, "The well is deep.").await;
    sqlx::query("UPDATE memories SET words = '{}' WHERE id = $1")
      .bind(middle)
      .execute(pool)
      .await
      .unwrap();
    // The first row is written anew, so a scan of the table meets it after the last.
    for status in ["pending", "active"] {
      sqlx::query("UPDATE memories SET status = $2 WHERE id = $1")
        .bind(first)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
    }
    assert_eq!(unindexed(&served.store, brain).await, [first, last]);

    let holder = held(pool, middle).await;
    let merge = merging(&served, brain, &[first, middle, last]).await;
    let client = served.with_token(TOKEN);
    let reading = tokio::spawn(async move {
      match read {
        Read::Similar => {
          let ask = SimilarAsk {
            text: "ladder".to_owned(),
            subjects: vec![],
            limit: None,
            as_of: None,
          };
          client.similar(brain, &ask).await.map(drop)
        }
        Read::Duplicates => client.duplicates(brain, &DuplicatesQuery::default()).await.map(drop),
        Read::Unconsolidated => {
          client.unconsolidated(brain, &UnconsolidatedQuery { limit: None }).await.map(drop)
        }
      }
    });
    // The read either waits beside the merge or has answered already.
    let from = std::time::Instant::now();
    while !reading.is_finished() && backends(pool, WAITING).await < 2 {
      assert!(from.elapsed().as_secs() < 60, "{read:?} neither waits nor answers");
      tokio::task::yield_now().await;
    }
    holder.commit().await.unwrap();
    let (merged, answered) = (merge.await.unwrap(), reading.await.unwrap());
    if merged.is_err() || answered.is_err() {
      failed.push(format!("{read:?}: merge: {merged:?}, read: {answered:?}"));
    }
  }
  assert!(failed.is_empty(), "{failed:#?}");
}
