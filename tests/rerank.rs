//! Recall's rerank (docs/design.md, 「Recall」), over a stand-in gateway: the rows past the threshold are ordered by
//! the reranker's scores and cut before the largest drop, an owed row is never cut, and where no reranker answers the
//! threshold alone stands.

use crate::support;

use bmo_brain_client::{
  BrainClient, NewBrain, NewMemory, Recall, RecallAsk, RecallState, Rules, SubjectKey,
};
use support::{Reranking, Served, labels, later, until};

/// The rules with a recall's time far past what a busy machine takes, so the reranker is always asked.
fn rules() -> Rules {
  Rules {
    recall_ms: 60_000,
    ..Rules::default()
  }
}

fn memory(kind: &str, text: &str, importance: i64, subjects: &[SubjectKey]) -> NewMemory {
  NewMemory {
    key: None,
    kind: kind.to_owned(),
    text: text.to_owned(),
    layer_id: None,
    position: None,
    subject_ids: vec![],
    subjects: subjects.to_vec(),
    importance: Some(importance),
    valid_from: None,
    recall_condition: None,
    release_condition: None,
    status: None,
    actor_name: "writer-a".to_owned(),
    labels: labels(&[]),
    internal_only: None,
    shared: None,
    locked: None,
    standing: None,
    fixed: None,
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

#[tokio::test]
async fn an_unanswering_reranker_is_waited_for_its_time_and_then_asked_by_one_recall_after_a_pause() {
  let gateway = Reranking::new().await;
  gateway.hang();
  let mut config = gateway.config();
  config.timeout_ms = 5_000;
  let served = Served::reranking(config, rules()).await;
  let client = &served.client;
  let (brain, ids) = orchard(client).await;

  let question = ask(vec![]);
  let (first, ()) = tokio::join!(client.recall(brain, &question), async {
    until(|| gateway.asked().len() == 1).await;
    later(5).await;
  });
  assert_eq!(handed(&first.unwrap()), ids);
  for _ in 0..2 {
    assert_eq!(handed(&client.recall(brain, &question).await.unwrap()), ids);
  }
  assert_eq!(gateway.asked().len(), 1);
  assert_eq!(gateway.patience(), ["5"]);
  let health = client.health().await.unwrap().reranker;
  assert_eq!((health.reranked_asks, health.unreranked_asks), (0, 3));
  assert!(health.last_error.is_some());

  later(10).await;
  let (first, second, third, ()) = tokio::join!(
    client.recall(brain, &question),
    client.recall(brain, &question),
    client.recall(brain, &question),
    async {
      until(|| gateway.asked().len() == 2).await;
      later(5).await;
    }
  );
  for recall in [first, second, third] {
    assert_eq!(handed(&recall.unwrap()), ids);
  }
  assert_eq!(gateway.asked().len(), 2);
}

#[tokio::test]
async fn each_failure_after_a_pause_doubles_it_up_to_five_minutes_and_an_answer_ends_it() {
  let gateway = Reranking::new().await;
  gateway.refuse();
  let served = Served::reranking(gateway.config(), rules()).await;
  let client = &served.client;
  let (brain, _) = orchard(client).await;
  let question = ask(vec![]);

  client.recall(brain, &question).await.unwrap();
  let mut asked = 1;
  for pause in [10, 20, 40, 80, 160, 300, 300] {
    later(pause - 5).await;
    client.recall(brain, &question).await.unwrap();
    assert_eq!(gateway.asked().len(), asked, "asked before {pause} seconds passed");
    later(5).await;
    client.recall(brain, &question).await.unwrap();
    asked += 1;
    assert_eq!(gateway.asked().len(), asked, "not asked after {pause} seconds");
  }

  gateway.mend();
  later(300).await;
  client.recall(brain, &question).await.unwrap();
  client.recall(brain, &question).await.unwrap();
  assert_eq!(gateway.asked().len(), asked + 2);
  // The pause after the next failure is the first one again.
  gateway.refuse();
  client.recall(brain, &question).await.unwrap();
  later(10).await;
  client.recall(brain, &question).await.unwrap();
  assert_eq!(gateway.asked().len(), asked + 4);
}

#[tokio::test]
async fn a_recall_with_too_little_of_its_time_left_does_not_ask_the_reranker() {
  let gateway = Reranking::new().await;
  let rules = Rules {
    recall_ms: 150,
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
