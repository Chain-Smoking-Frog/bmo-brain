//! Recall's rerank (docs/design.md, 「Recall」), over a stand-in gateway: the rows past the threshold are ordered by
//! the reranker's scores and cut before the largest drop, an owed row is never cut, and where no reranker answers the
//! threshold alone stands.

use crate::support;
use crate::vectors::Gateway;

use bmo_brain_client::{
  BrainClient, NewBrain, NewMemory, Recall, RecallAsk, RecallState, Rules, SubjectKey,
};
use support::{Reranking, Served, later, until};

/// The rules with a recall's time far past what a busy machine takes, so the reranker is always asked.
fn rules() -> Rules {
  Rules {
    recall_ms: 60_000,
    ..Rules::default()
  }
}

fn memory(kind: &str, text: &str, importance: i64, subjects: &[SubjectKey]) -> NewMemory {
  NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    subjects: subjects.to_vec(),
    importance: Some(importance),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

/// A brain of three notes about the orchard, their ids in the order their importance ranks them.
async fn orchard(client: &BrainClient) -> (i64, [i64; 3]) {
  let brain = client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap()
    .id;
  let mut ids = [0; 3];
  for (id, (text, importance)) in ids.iter_mut().zip([
    ("Orchard gate sticks.", 9),
    ("Orchard well is dry.", 5),
    ("Orchard path floods.", 1),
  ]) {
    *id = client.memory_add(brain, &memory("note", text, importance, &[])).await.unwrap().id;
  }
  (brain, ids)
}

fn ask(subjects: Vec<SubjectKey>) -> RecallAsk {
  RecallAsk {
    room: None,
    speakers: vec![],
    words: "orchard".to_owned(),
    subjects,
    concepts: vec![],
    session_key: None,
    session_opened_at: None,
    budget_tokens: None,
    record: Some(false),
    step: None,
    only: None,
    explain: None,
    moment: None,
  }
}

fn handed(recall: &Recall) -> Vec<i64> {
  recall.chosen.iter().map(|choice| choice.memory_id).collect()
}

#[tokio::test]
async fn the_rows_go_by_the_rerankers_scores_and_are_cut_before_the_largest_drop() {
  let gateway = Reranking::new().await;
  gateway.score(&[("gate", 0.2), ("well", 0.85), ("path", 0.9)]);
  let served = Served::reranking(gateway.config(), rules()).await;
  let client = &served.client;
  let (brain, [_, well, path]) = orchard(client).await;
  let item = SubjectKey {
    kind: "item".to_owned(),
    key: "7".to_owned(),
  };
  let owed = client
    .memory_add(
      brain,
      &NewMemory {
        recall_condition: Some("closing the item".to_owned()),
        ..memory("followup", "Sweep the shed.", 5, std::slice::from_ref(&item))
      },
    )
    .await
    .unwrap();

  let recorded = RecallAsk {
    session_key: Some("session-a".to_owned()),
    record: Some(true),
    ..ask(vec![item.clone()])
  };
  let recall = client.recall(brain, &recorded).await.unwrap();

  assert_eq!(handed(&recall), [owed.id, path, well], "{:?}", recall.chosen);
  let scores: Vec<Option<f64>> = recall.chosen.iter().map(|choice| choice.rerank_score).collect();
  assert_eq!(scores, [None, Some(0.9), Some(0.85)]);
  let asked = gateway.asked();
  assert_eq!(asked.len(), 1);
  assert_eq!(asked[0]["model"], "reranker");
  assert_eq!(asked[0]["query"], "orchard");
  assert_eq!(asked[0]["documents"].as_array().unwrap().len(), 3, "an owed row is not ranked");
  // What the recall records it records past the reranker's answer.
  let again = client.recall(brain, &recorded).await.unwrap();
  assert!(again.chosen.iter().all(|choice| choice.marked), "{:?}", again.chosen);
  let health = client.health().await.unwrap().reranker;
  assert_eq!((health.reranked_asks, health.unreranked_asks), (2, 0));
  assert_eq!(health.model.as_deref(), Some("reranker"));

  // The largest drop cuts, not the first as large as the cliff.
  gateway.score(&[("gate", 0.05), ("well", 0.6), ("path", 0.95)]);
  let recall = client.recall(brain, &ask(vec![])).await.unwrap();
  assert_eq!(handed(&recall), [path, well], "{:?}", recall.chosen);
}

#[tokio::test]
async fn the_reranker_is_given_the_first_rows_alone_and_an_even_fall_of_scores_cuts_none() {
  let gateway = Reranking::new().await;
  gateway.score(&[("gate", 0.7), ("well", 0.8), ("path", 0.9)]);
  let rules = Rules {
    rerank_candidates: 2,
    ..rules()
  };
  let served = Served::reranking(gateway.config(), rules).await;
  let client = &served.client;
  let (brain, [gate, well, _]) = orchard(client).await;

  let recall = client.recall(brain, &ask(vec![])).await.unwrap();

  assert_eq!(handed(&recall), [well, gate], "{:?}", recall.chosen);
  assert_eq!(
    gateway.asked()[0]["documents"],
    serde_json::json!(["Orchard gate sticks.", "Orchard well is dry."])
  );
}

#[tokio::test]
async fn a_row_is_ranked_by_its_text_with_its_condition() {
  let gateway = Reranking::new().await;
  let served = Served::reranking(gateway.config(), rules()).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  client
    .memory_add(
      brain,
      &NewMemory {
        recall_condition: Some("watering the orchard".to_owned()),
        ..memory("note", "Fill the butt first.", 5, &[])
      },
    )
    .await
    .unwrap();

  client.recall(brain, &ask(vec![])).await.unwrap();

  let documents = gateway.asked()[0]["documents"].as_array().unwrap().clone();
  assert!(
    documents
      .iter()
      .any(|document| document == "Fill the butt first.\nwatering the orchard"),
    "{documents:?}"
  );
}

#[tokio::test]
async fn where_no_reranker_answers_the_threshold_alone_stands() {
  let gateway = Reranking::new().await;
  gateway.refuse();
  let gone = {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}", listener.local_addr().unwrap())
  };
  let mut unanswered = gateway.config();
  unanswered.address = gone;
  for (served, named, fails) in [
    (Served::new().await, false, false),
    (Served::reranking(gateway.config(), rules()).await, true, true),
    (Served::reranking(unanswered, rules()).await, true, true),
  ] {
    let client = &served.client;
    let (brain, ids) = orchard(client).await;

    let recall = client.recall(brain, &ask(vec![])).await.unwrap();

    assert_eq!(handed(&recall), ids, "{:?}", recall.chosen);
    assert!(recall.chosen.iter().all(|choice| choice.rerank_score.is_none()), "{:?}", recall.chosen);
    let health = client.health().await.unwrap().reranker;
    assert_eq!((health.reranked_asks, health.unreranked_asks), (0, 1));
    assert_eq!(health.model.is_some(), named);
    assert_eq!(health.last_error.is_some(), fails, "{:?}", health.last_error);
  }
  assert_eq!(gateway.asked().len(), 1);
}

fn ranked(recall: &Recall) -> bool {
  recall.chosen.iter().any(|choice| choice.rerank_score.is_some())
}

#[tokio::test]
async fn one_failure_leaves_the_next_recall_asking() {
  let gateway = Reranking::new().await;
  gateway.refuse();
  let served = Served::reranking(gateway.config(), rules()).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  let question = ask(vec![]);

  assert!(!ranked(&client.recall(brain, &question).await.unwrap()));
  gateway.mend();

  assert!(ranked(&client.recall(brain, &question).await.unwrap()));
  assert_eq!(gateway.asked().len(), 2);
}

#[tokio::test]
async fn asks_failing_together_count_as_one_failure() {
  let gateway = Reranking::new().await;
  gateway.hang();
  let mut config = gateway.config();
  config.timeout_ms = 5_000;
  let served = Served::reranking(config, rules()).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  let question = ask(vec![]);

  let (first, second, third, ()) = tokio::join!(
    client.recall(brain, &question),
    client.recall(brain, &question),
    client.recall(brain, &question),
    async {
      until(|| gateway.asked().len() == 3).await;
      later(5).await;
    }
  );
  for recall in [first, second, third] {
    assert!(!ranked(&recall.unwrap()));
  }
  gateway.mend();

  assert!(ranked(&client.recall(brain, &question).await.unwrap()));
}

#[tokio::test]
async fn an_unanswering_reranker_is_waited_for_three_times_and_then_probed_apart_from_the_recalls() {
  let gateway = Reranking::new().await;
  gateway.hang();
  let mut config = gateway.config();
  config.timeout_ms = 5_000;
  let served = Served::reranking(config, rules()).await;
  let client = &served.client;
  let (brain, ids) = orchard(client).await;
  let question = ask(vec![]);

  for sent in 1..=3 {
    let (recall, ()) = tokio::join!(client.recall(brain, &question), async {
      until(|| gateway.asked().len() == sent).await;
      later(5).await;
    });
    assert_eq!(handed(&recall.unwrap()), ids);
  }
  assert_eq!(handed(&client.recall(brain, &question).await.unwrap()), ids);
  assert_eq!(gateway.asked().len(), 3);
  assert_eq!(gateway.patience(), ["5", "5", "5"]);

  later(2).await;
  until(|| gateway.asked().len() == 4).await;
  assert_eq!(gateway.asked()[3]["documents"].as_array().unwrap().len(), 1);
  // The probe waits and no recall does.
  assert_eq!(handed(&client.recall(brain, &question).await.unwrap()), ids);
  assert_eq!(gateway.asked().len(), 4);
  let health = client.health().await.unwrap().reranker;
  assert_eq!((health.reranked_asks, health.unreranked_asks), (0, 5));
  assert!(health.last_error.is_some());
}

#[tokio::test]
async fn a_long_failure_is_probed_at_the_same_pace_and_the_first_answer_ranks_again() {
  let gateway = Reranking::new().await;
  gateway.refuse();
  let served = Served::reranking(gateway.config(), rules()).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  let question = ask(vec![]);
  for _ in 0..3 {
    client.recall(brain, &question).await.unwrap();
  }

  for probe in 4..=12 {
    later(2).await;
    until(|| gateway.asked().len() == probe).await;
    // A recall between probes, the refusal taken in before the clock moves again.
    assert!(!ranked(&client.recall(brain, &question).await.unwrap()));
    assert_eq!(gateway.asked().len(), probe);
  }

  gateway.mend();
  later(2).await;
  let from = std::time::Instant::now();
  while client.health().await.unwrap().reranker.last_error.is_some() {
    assert!(from.elapsed().as_secs() < 60, "the pause never ended");
    tokio::task::yield_now().await;
  }
  assert!(ranked(&client.recall(brain, &question).await.unwrap()));
}

#[tokio::test]
async fn a_recall_with_too_little_of_its_time_left_does_not_ask_the_reranker() {
  let gateway = Reranking::new().await;
  let rules = Rules {
    recall_ms: 60_000,
    answer_reserve_ms: 60_000,
    ..Rules::default()
  };
  let served = Served::reranking(gateway.config(), rules).await;
  let client = &served.client;
  let (brain, ids) = orchard(client).await;

  assert_eq!(handed(&client.recall(brain, &ask(vec![])).await.unwrap()), ids);

  assert!(gateway.asked().is_empty());
  let health = client.health().await.unwrap().reranker;
  assert_eq!((health.reranked_asks, health.unreranked_asks, health.last_error), (0, 1, None));
}

#[test]
fn a_rerank_that_could_keep_no_row_is_refused_as_the_configuration_is_read() {
  let file = std::env::temp_dir().join(format!("bmo-brain-rerank-{}.toml", std::process::id()));
  let read = |rules: &str| {
    let written = format!("listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\n[rules]\n{rules}\n");
    std::fs::write(&file, written).unwrap();
    bmo_brain::config::Config::read(&file)
  };
  assert!(read("rerank_candidates = 1").is_ok());
  for bad in ["rerank_candidates = 0", "rerank_cliff = 0.0"] {
    assert!(read(bad).is_err(), "{bad}");
  }
  std::fs::remove_file(&file).unwrap();
}

#[tokio::test]
async fn recalls_mostly_left_unranked_by_a_failing_reranker_say_so() {
  let gateway = Reranking::new().await;
  let served = Served::reranking(gateway.config(), rules()).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  gateway.refuse();
  for _ in 0..5 {
    client.recall(brain, &ask(vec![])).await.unwrap();
  }
  let health = client.health().await.unwrap().recall.unwrap();
  assert_eq!(
    (health.state, health.unranked, health.late),
    (RecallState::Unranked, 5, 0),
    "{health:?}"
  );
}

#[tokio::test]
async fn a_later_ask_that_does_not_answer_leaves_the_ranks_of_the_ones_before() {
  let (embedding, gateway) = (Gateway::new().await, Reranking::new().await);
  gateway.hang_past(1);
  let mut config = gateway.config();
  config.timeout_ms = 5_000;
  let ruled = Rules {
    rank_turn: 1,
    recall_floor: -1_000.0,
    ..rules()
  };
  let served = Served::ranking_by_meaning(embedding.config("stand-in"), config, ruled).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  served.store.embed_backlog().await.unwrap();

  let question = ask(vec![]);
  let (recall, ()) = tokio::join!(client.recall(brain, &question), async {
    until(|| gateway.asked().len() == 2).await;
    later(5).await;
  });

  let recall = recall.unwrap();
  assert_eq!(recall.chosen.len(), 3, "{:?}", recall.chosen);
  assert_eq!(recall.chosen.iter().filter(|c| c.rerank_score.is_some()).count(), 1);
  assert_eq!(gateway.asked().len(), 2);
  let health = client.health().await.unwrap().reranker;
  assert_eq!((health.reranked_asks, health.unreranked_asks), (1, 0));
}

#[tokio::test]
async fn asks_cut_by_the_recalls_own_time_do_not_pause_the_reranker() {
  let gateway = Reranking::new().await;
  gateway.hang();
  let mut config = gateway.config();
  config.timeout_ms = 60_000;
  let ruled = Rules {
    answer_reserve_ms: 30_000,
    ..rules()
  };
  let served = Served::reranking(config, ruled).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  let question = ask(vec![]);

  for sent in 1..=3 {
    let (recall, ()) = tokio::join!(client.recall(brain, &question), async {
      until(|| gateway.asked().len() == sent).await;
      later(31).await;
    });
    assert!(!ranked(&recall.unwrap()));
  }
  assert_eq!(client.health().await.unwrap().reranker.last_error, None);
  gateway.mend();

  assert!(ranked(&client.recall(brain, &question).await.unwrap()));
  assert_eq!(gateway.asked().len(), 4);
}
