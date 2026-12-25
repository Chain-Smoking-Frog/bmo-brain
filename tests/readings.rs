//! The reading that follows an answer (docs/design.md, 「Recall」), over stand-in gateways that embed and chat:
//! the answer waits for none of it, a session is handed what it picked once, and what it could not judge counts
//! neither way.

use bmo_brain_client::{
  BrainClient, Fold, Learning, NewMemory, Only, Recall, RecallAsk, Rules, Source, SubjectKey,
};

use crate::support::{Chat, Reranking, Served, brain_of, later, subject, until};
use crate::vectors::Gateway;

/// Rules under which answers hand no found row, so a row printed is one a reading picked.
fn rules(read_batch: i64) -> Rules {
  Rules {
    recall_floor: 1_000.0,
    recall_ms: 60_000,
    read_retry_ms: 0,
    read_batch,
    ..Rules::default()
  }
}

async fn served(gateway: &Gateway, chat: &Chat, read_batch: i64) -> Served {
  Served::reading(gateway.config("stand-in"), chat.config(), rules(read_batch)).await
}

fn memory(kind: &str, text: &str, subjects: &[SubjectKey]) -> NewMemory {
  NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    subjects: subjects.to_vec(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

async fn added(served: &Served, brain: i64, kind: &str, text: &str) -> i64 {
  let id = served.client.memory_add(brain, &memory(kind, text, &[])).await.unwrap().id;
  served.store.embed_backlog().await.unwrap();
  id
}

fn turn(session: &str, words: &str) -> RecallAsk {
  RecallAsk {
    words: words.to_owned(),
    session_key: Some(session.to_owned()),
    ..RecallAsk::default()
  }
}

/// The rows of an answer a reading picked.
fn picked(recall: &Recall) -> Vec<i64> {
  recall
    .chosen
    .iter()
    .filter(|choice| choice.read)
    .map(|choice| choice.memory_id)
    .collect()
}

async fn recalled(client: &BrainClient, brain: i64, ask: &RecallAsk) -> Recall {
  client.recall(brain, ask).await.unwrap()
}

/// Waits until this many asks have been read or given up on.
async fn readings_ended(served: &Served, count: i64) {
  until(|| {
    let health = served.store.recall_health();
    health.read + health.unread == count
  })
  .await;
}

#[tokio::test]
async fn an_answer_waits_for_no_reading_and_the_session_alone_is_handed_the_picks_once() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let served = served(&gateway, &chat, 10).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let shed = added(&served, brain, "fact", "The car is in the shed.").await;
  added(&served, brain, "fact", "The car is red.").await;

  chat.hold();
  let first = recalled(client, brain, &turn("session-a", "where is the car")).await;
  assert!(first.chosen.is_empty(), "{:?}", first.chosen);
  chat.release();
  readings_ended(&served, 1).await;

  let other = recalled(client, brain, &turn("session-b", "the paint")).await;
  assert_eq!(picked(&other), Vec::<i64>::new());
  let step = RecallAsk {
    step: Some(true),
    ..turn("session-a", "the paint")
  };
  // A turn and a step of the session at once take the row once between them.
  let next = turn("session-a", "the paint");
  let (one, two) = tokio::join!(recalled(client, brain, &next), recalled(client, brain, &step));
  assert_eq!([picked(&one), picked(&two)].concat(), [shed]);
  assert_eq!(picked(&recalled(client, brain, &step).await), Vec::<i64>::new());
}

#[tokio::test]
async fn the_rows_of_a_question_that_fails_are_neither_needed_nor_passed() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let served = served(&gateway, &chat, 1).await;
  let brain = brain_of(&served.client).await;
  let shed = added(&served, brain, "fact", "The car is in the shed.").await;
  let red = added(&served, brain, "fact", "The car is red.").await;
  added(&served, brain, "fact", "The car is in the barn.").await;
  chat.refuse("barn");

  recalled(&served.client, brain, &turn("session-a", "where is the car")).await;
  readings_ended(&served, 1).await;

  let kept: (Vec<i64>, Vec<i64>, bool) = sqlx::query_as("SELECT needed, passed, complete FROM asks")
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(kept, (vec![shed], vec![red], false));
  assert_eq!(served.store.recall_health().read, 1);

  chat.refuse("car");
  recalled(&served.client, brain, &turn("session-b", "where is the car")).await;
  readings_ended(&served, 2).await;
  assert_eq!(served.store.recall_health().unread, 1);
}

#[tokio::test]
async fn a_fold_leaves_nothing_waiting_even_of_a_reading_under_way() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let served = served(&gateway, &chat, 10).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  added(&served, brain, "fact", "The car is in the shed.").await;

  chat.hold();
  recalled(client, brain, &turn("session-a", "where is the car")).await;
  until(|| chat.asked() == 1).await;
  let fold = Fold {
    session_key: "session-a".to_owned(),
  };
  client.fold(brain, &fold).await.unwrap();
  chat.release();
  readings_ended(&served, 1).await;

  let next = recalled(client, brain, &turn("session-a", "the paint")).await;
  assert_eq!(picked(&next), Vec::<i64>::new());
}

#[tokio::test]
async fn a_pick_waits_for_an_ask_that_takes_it_and_goes_out_in_its_live_version() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed", "briefly"]).await);
  let served = served(&gateway, &chat, 10).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let shed = added(&served, brain, "fact", "The car is in the shed.").await;
  let rule = added(&served, brain, "rule", "Speak of the car briefly.").await;
  recalled(client, brain, &turn("session-a", "where is the car")).await;
  readings_ended(&served, 1).await;
  let fuller = Learning {
    kind: "fact".to_owned(),
    text: "The car is in the shed behind the house.".to_owned(),
    source: Source::Own,
    strengthens: Some(shed),
    actor_name: "writer-a".to_owned(),
    subjects: vec![subject("concept", "car")],
    importance: None,
    confirms: Vec::new(),
    replaces: Vec::new(),
    grounds: Vec::new(),
    concepts: Vec::new(),
    valid_from: None,
    schedule: None,
    situations: Vec::new(),
    matters: Vec::new(),
    ends: Vec::new(),
    session_key: None,
    probe: None,
    key: None,
    layer_id: None,
    labels: Default::default(),
    locked: None,
    internal_only: None,
    shared: None,
    standing: None,
    fixed: None,
  };
  let newer = client.learn(brain, &fuller).await.unwrap().written.unwrap().id;

  let rules_only = RecallAsk {
    only: Some(Only::Instructions),
    ..turn("session-a", "the paint")
  };
  assert_eq!(picked(&recalled(client, brain, &rules_only).await), [rule]);
  let rest = recalled(client, brain, &turn("session-a", "the garden")).await;
  assert_eq!(picked(&rest), [newer]);
  assert!(rest.block.contains("behind the house"), "{}", rest.block);
}

#[tokio::test]
async fn an_explained_ask_answers_with_its_own_reading_and_keeps_nothing() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let served = served(&gateway, &chat, 10).await;
  let brain = brain_of(&served.client).await;
  let shed = added(&served, brain, "fact", "The car is in the shed.").await;
  let ask = RecallAsk {
    words: "where is the car".to_owned(),
    record: Some(false),
    explain: Some(true),
    ..RecallAsk::default()
  };

  let recall = recalled(&served.client, brain, &ask).await;

  assert_eq!(picked(&recall), [shed]);
  assert_eq!(recall.explain.unwrap().chosen.len(), 1);
  let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM asks")
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(kept, 0);
}

#[tokio::test]
async fn a_row_the_answer_did_not_rank_is_ranked_for_the_reading_and_comes_to_the_front() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["barn"]).await);
  let reranking = Reranking::new().await;
  reranking.score(&[("barn", 3.0), ("car", -11.0)]);
  // The answer asks the reranker about no row.
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    rank_rows: 0,
    read_rows_quiet: 1,
    ..Rules::default()
  };
  let embedding = gateway.config("stand-in");
  let served = Served::ranking_and_reading(embedding, reranking.config(), chat.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served, brain, "fact", "The car is in the shed.").await;
  added(&served, brain, "fact", "The car is red.").await;
  let barn = added(&served, brain, "fact", "A barn owl nests by the far field.").await;

  let answer = recalled(&served.client, brain, &turn("session-a", "where is the car")).await;
  readings_ended(&served, 1).await;

  let last = answer.chosen.last().unwrap();
  assert_eq!((last.memory_id, last.rerank_score), (barn, None), "{:?}", answer.chosen);
  let needed: Vec<i64> = sqlx::query_scalar("SELECT unnest(needed) FROM asks")
    .fetch_all(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(needed, [barn]);
}

#[tokio::test]
async fn a_verified_row_takes_the_reading_place_of_one_that_scores_above_it() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["car", "barn"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    read_rows_quiet: 1,
    ..Rules::default()
  };
  let served = Served::reading(gateway.config("stand-in"), chat.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served, brain, "fact", "The car is in the shed.").await;
  let barn = added(&served, brain, "fact", "A barn owl nests by the far field.").await;
  recalled(&served.client, brain, &turn("session-a", "where is the car")).await;
  readings_ended(&served, 1).await;
  // As a check of that ask leaves it.
  sqlx::query("UPDATE asks SET needed = '{}', verified = ARRAY[$1::bigint]")
    .bind(barn)
    .execute(&served.store.pool)
    .await
    .unwrap();
  served.store.load_vectors().await.unwrap();

  // Other words, so the ask takes no earlier reading's result.
  let answer = recalled(&served.client, brain, &turn("session-b", "where is the car now")).await;
  readings_ended(&served, 2).await;

  assert_eq!(answer.chosen.last().unwrap().memory_id, barn, "{:?}", answer.chosen);
  let needed: Vec<i64> =
    sqlx::query_scalar("SELECT unnest(needed) FROM asks WHERE session_key = 'session-b'")
      .fetch_all(&served.store.pool)
      .await
      .unwrap();
  assert_eq!(needed, [barn]);
}

/// How many asks each reading came to: read, and given up.
fn readings(served: &Served) -> (i64, i64) {
  let health = served.store.recall_health();
  (health.read, health.unread)
}

#[tokio::test]
async fn the_asks_past_those_read_at_once_wait_and_are_all_read() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let rules = Rules {
    reads_at_once: 2,
    ..rules(10)
  };
  let served = Served::reading(gateway.config("stand-in"), chat.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served, brain, "fact", "The car is in the shed.").await;

  chat.hold();
  for (session, words) in [("a", "one car"), ("b", "two cars"), ("c", "red car"), ("d", "old car")] {
    recalled(&served.client, brain, &turn(session, words)).await;
  }
  until(|| chat.asked() == 2).await;
  // Far past what an explained ask is waited for.
  later(60).await;
  chat.release();
  readings_ended(&served, 4).await;

  assert_eq!(readings(&served), (4, 0));
  assert_eq!(chat.asked(), 4);
}

/// A service reading one ask at a time, holding the car's row, its chat model answering nothing yet.
async fn one_at_a_time(gateway: &Gateway, chat: &Chat, rules: Rules) -> (Served, i64) {
  let rules = Rules {
    reads_at_once: 1,
    ..rules
  };
  let served = Served::reading(gateway.config("stand-in"), chat.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served, brain, "fact", "The car is in the shed.").await;
  chat.hold();
  recalled(&served.client, brain, &turn("a", "one car")).await;
  until(|| chat.asked() == 1).await;
  (served, brain)
}

#[tokio::test]
async fn the_oldest_ask_past_the_line_is_given_up() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let rules = Rules {
    reads_waiting: 1,
    ..rules(10)
  };
  let (served, brain) = one_at_a_time(&gateway, &chat, rules).await;
  recalled(&served.client, brain, &turn("b", "two cars")).await;
  recalled(&served.client, brain, &turn("c", "red car")).await;
  assert_eq!(readings(&served), (0, 1));
  chat.release();
  readings_ended(&served, 3).await;

  assert_eq!(readings(&served), (2, 1));
  assert_eq!(chat.asked(), 2);
  let unread: Vec<String> = sqlx::query_scalar("SELECT words FROM asks WHERE waiting IS NULL")
    .fetch_all(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(unread, ["two cars"]);
}

#[tokio::test]
async fn an_ask_that_waited_too_long_in_line_is_given_up() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let rules = Rules {
    read_keep_ms: 60_000,
    ..rules(10)
  };
  let (served, brain) = one_at_a_time(&gateway, &chat, rules).await;
  recalled(&served.client, brain, &turn("b", "two cars")).await;
  later(61).await;
  chat.release();
  readings_ended(&served, 2).await;

  assert_eq!(readings(&served), (1, 1));
  assert_eq!(chat.asked(), 1);
}

#[tokio::test]
async fn a_reading_judges_fewer_rows_while_another_ask_waits_in_line() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["shed"]).await);
  let rules = Rules {
    reads_at_once: 1,
    read_rows_quiet: 2,
    read_rows_busy: 1,
    ..rules(10)
  };
  let served = Served::reading(gateway.config("stand-in"), chat.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served, brain, "fact", "The car is in the shed.").await;
  added(&served, brain, "fact", "The car is red.").await;

  chat.hold();
  recalled(&served.client, brain, &turn("a", "one car")).await;
  until(|| chat.asked() == 1).await;
  recalled(&served.client, brain, &turn("b", "two cars")).await;
  recalled(&served.client, brain, &turn("c", "red car")).await;
  chat.release();
  readings_ended(&served, 3).await;

  // The newest in line is read first: "red car" while "two cars" waits, which then empties the line.
  let judged: Vec<(String, i32)> =
    sqlx::query_as("SELECT words, cardinality(needed) + cardinality(passed) FROM asks ORDER BY id")
      .fetch_all(&served.store.pool)
      .await
      .unwrap();
  let expected = [("one car", 2), ("two cars", 2), ("red car", 1)];
  assert_eq!(judged, expected.map(|(words, rows)| (words.to_owned(), rows)));
}
