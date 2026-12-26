//! What past asks teach (docs/design.md, 「Recall」), over stand-in gateways that embed and chat: a row an ask
//! like this one needed comes up, one it had no need of goes down, and a merge keeps what was learned.

use bmo_brain::store::Store;
use bmo_brain_client::{MemoryMerge, NewMemory, RecallAsk, RecallChoice, Rules};

use crate::support::{Chat, Served, brain_of, until};
use crate::tending::tended;
use crate::vectors::Gateway;

/// A service whose answers hand every found row, so each row's score is read.
async fn served(gateway: &Gateway, chat: &Chat) -> Served {
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    ..Rules::default()
  };
  Served::reading(gateway.config("stand-in"), chat.config(), rules).await
}

async fn added(served: &Served, brain: i64, text: &str) -> i64 {
  let memory = NewMemory {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let id = served.client.memory_add(brain, &memory).await.unwrap().id;
  served.store.embed_backlog().await.unwrap();
  id
}

/// An ask of a session, read after its answer, and waited for.
async fn asked_and_read(served: &Served, brain: i64, words: &str, count: i64) {
  let ask = RecallAsk {
    words: words.to_owned(),
    session_key: Some("session-a".to_owned()),
    ..RecallAsk::default()
  };
  served.client.recall(brain, &ask).await.unwrap();
  until(|| served.store.recall_health().read == count).await;
}

/// What an ask that keeps nothing answers.
async fn looked(served: &Served, brain: i64, words: &str) -> Vec<RecallChoice> {
  let ask = RecallAsk {
    words: words.to_owned(),
    record: Some(false),
    ..RecallAsk::default()
  };
  served.client.recall(brain, &ask).await.unwrap().chosen
}

fn score_of(chosen: &[RecallChoice], id: i64) -> f64 {
  let row = chosen.iter().find(|choice| choice.memory_id == id);
  row.unwrap_or_else(|| panic!("no score of {id} in {chosen:?}")).score
}

#[tokio::test]
async fn a_like_ask_lifts_what_was_needed_and_lowers_what_was_not() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let served = served(&gateway, &chat).await;
  let brain = brain_of(&served.client).await;
  let shed = added(&served, brain, "The car is in the shed.").await;
  let red = added(&served, brain, "The car is red.").await;
  let before = looked(&served, brain, "where is the automobile").await;

  asked_and_read(&served, brain, "where is the car", 1).await;

  let after = looked(&served, brain, "where is the automobile").await;
  assert!(score_of(&after, shed) > score_of(&before, shed) + 1.0, "{before:?} {after:?}");
  assert!(score_of(&after, red) < score_of(&before, red) - 0.5, "{before:?} {after:?}");
}

#[tokio::test]
async fn a_row_a_like_ask_needed_is_found_after_a_restart_though_nothing_else_brings_it() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    recall_nearest: 0,
    ..Rules::default()
  };
  let served = Served::reading(gateway.config("stand-in"), chat.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served, brain, "The car is in the shed.").await;
  asked_and_read(&served, brain, "where is the car", 1).await;
  let spare = added(&served, brain, "Spare ones hang beside a boiler.").await;
  let found = |chosen: Vec<RecallChoice>| chosen.iter().any(|choice| choice.memory_id == spare);
  assert!(!found(looked(&served, brain, "where is the automobile").await));

  sqlx::query("UPDATE asks SET needed = needed || $1")
    .bind(spare)
    .execute(&served.store.pool)
    .await
    .unwrap();
  served.store.load_vectors().await.unwrap();

  assert!(found(looked(&served, brain, "where is the automobile").await));
}

#[tokio::test]
async fn a_row_a_check_verified_is_brought_after_newer_asks_and_after_a_restart() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["Automobile", "tomato"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    recall_nearest: 0,
    asks_kept: 1,
    ..Rules::default()
  };
  let served = Served::reading(gateway.config("stand-in"), chat.config(), rules.clone()).await;
  let brain = brain_of(&served.client).await;
  let row = added(&served, brain, "Automobile parked nowhere.").await;
  // Rows the words do find, without which an ask has nothing to read and is not kept.
  added(&served, brain, "A car voucher, nowhere another.").await;
  added(&served, brain, "A garden tomato, nowhere another.").await;
  asked_and_read(&served, brain, "car", 1).await;
  tended(&served.client, brain).await;
  asked_and_read(&served, brain, "garden", 2).await;

  let found = |chosen: &[RecallChoice]| chosen.iter().any(|choice| choice.memory_id == row);
  assert!(found(&looked(&served, brain, "car").await));
  let restarted = Store::over(served.store.pool.clone())
    .embedding(Some(gateway.config("stand-in")))
    .by(rules);
  restarted.load_vectors().await.unwrap();
  let ask = RecallAsk {
    words: "car".to_owned(),
    record: Some(false),
    ..RecallAsk::default()
  };
  assert!(found(&restarted.recall(brain, &ask).await.unwrap().chosen));
}

#[tokio::test]
async fn what_was_needed_of_merged_rows_is_needed_of_the_row_they_became() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let served = served(&gateway, &chat).await;
  let brain = brain_of(&served.client).await;
  let one = added(&served, brain, "The car is in the shed.").await;
  let other = added(&served, brain, "The car stands in the shed.").await;
  asked_and_read(&served, brain, "where is the car", 1).await;

  let merge = MemoryMerge {
    memory_ids: vec![one, other],
    kind: "fact".to_owned(),
    text: "The shed holds the car.".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let merged = served.client.memory_merge(brain, &merge).await.unwrap().id;
  served.store.embed_backlog().await.unwrap();
  let learned = score_of(&looked(&served, brain, "where is the automobile").await, merged);

  let kept: (Vec<i64>, Vec<i64>) = sqlx::query_as("SELECT needed, passed FROM asks")
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(kept, (vec![merged], vec![]));
  sqlx::query("UPDATE asks SET needed = '{}'").execute(&served.store.pool).await.unwrap();
  let unlearned = score_of(&looked(&served, brain, "where is the automobile").await, merged);
  assert!(learned > unlearned + 1.0, "{learned} {unlearned}");
}
