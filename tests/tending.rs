//! A brain's tending (docs/design.md, 「Tending」), over stand-in gateways that embed and chat: untied rows are
//! tied, rows saying one thing merged only where nothing of whom they are about differs, and a past ask's missed
//! row is brought within reach or counted as out of it.

use std::sync::atomic::Ordering;

use bmo_brain_client::{
  BrainClient, DuplicatesQuery, NewMemory, NewNode, NodeLinking, RecallAsk, Relation, Rules, SubjectKey,
  Tending, TendingCounts, TendingLeft,
};

use crate::support::{Chat, Served, brain_of, refused, subject, until};
use crate::vectors::Gateway;

async fn served(gateway: &Gateway, chat: &Chat, rules: Rules) -> Served {
  let rules = Rules {
    recall_ms: 60_000,
    ..rules
  };
  Served::reading(gateway.config("stand-in"), chat.config(), rules).await
}

async fn added(client: &BrainClient, brain: i64, kind: &str, text: &str, about: Vec<SubjectKey>) -> i64 {
  let memory = NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    subjects: about,
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  client.memory_add(brain, &memory).await.unwrap().id
}

pub(crate) async fn tended(client: &BrainClient, brain: i64) -> Tending {
  client.tend(brain).await.unwrap();
  let from = std::time::Instant::now();
  loop {
    let tending = client.tending(brain).await.unwrap();
    if !tending.running {
      assert!(tending.ended_at.is_some(), "{tending:?}");
      return tending;
    }
    assert!(from.elapsed().as_secs() < 60, "the tending never ended: {tending:?}");
    tokio::task::yield_now().await;
  }
}

async fn status_of(client: &BrainClient, brain: i64, id: i64) -> String {
  let memory = client.memory(brain, id).await.unwrap();
  format!("{:?}", memory.status).to_lowercase()
}

#[tokio::test]
async fn rows_saying_one_thing_merge_only_where_they_are_about_the_same_and_the_next_run_finds_nothing() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&[]).await);
  let served = served(&gateway, &chat, Rules::default()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let repo = || vec![subject("repository", "repo-a")];
  let car = added(client, brain, "fact", "Car, automobile, vehicle: in the shed.", repo()).await;
  let again = added(client, brain, "fact", "Car, automobile, vehicle: in the shed now.", repo()).await;
  let dog = "Dog, puppy, hound: a friend of writer-b.";
  let one = added(client, brain, "fact", dog, vec![subject("person", "person-a")]).await;
  let other = added(client, brain, "fact", dog, vec![subject("person", "person-b")]).await;
  let north = added(client, brain, "fact", "Garden tomato tomatoes: nowhere north.", repo()).await;
  let south = added(client, brain, "fact", "Garden tomato tomatoes: nowhere another.", repo()).await;

  let first = tended(client, brain).await;
  assert_eq!(first.error, None);
  let counts = &first.counts;
  assert_eq!((counts.tied, counts.merged, counts.open, counts.apart, counts.failed), (4, 2, 1, 1, 0));
  assert_eq!(first.left, TendingLeft::default());
  assert_eq!(status_of(client, brain, car).await, "superseded");
  assert_eq!(status_of(client, brain, again).await, "superseded");
  for kept in [one, other, north, south] {
    assert_eq!(status_of(client, brain, kept).await, "active");
  }
  let duplicates = client.duplicates(brain, &DuplicatesQuery::default()).await.unwrap();
  let listed: Vec<(i64, i64, bool)> =
    duplicates.iter().map(|pair| (pair.first.id, pair.second.id, pair.open)).collect();
  assert_eq!(listed, [(one, other, true)]);

  let second = tended(client, brain).await;
  assert_eq!((second.counts, second.left), (TendingCounts::default(), TendingLeft::default()));

  let undone = served.store.undo_moves("tending-1").await.unwrap();
  assert_eq!(undone.left, 0);
  assert_eq!(status_of(client, brain, car).await, "active");
}

#[tokio::test]
async fn an_answer_that_sorts_nothing_is_no_verdict_and_the_pair_is_asked_again() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&[]).await);
  let served = served(&gateway, &chat, Rules::default()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  for text in [
    "Car, automobile, vehicle: nowhere garbled.",
    "Car, automobile, vehicle: nowhere garbled too.",
  ] {
    added(client, brain, "fact", text, vec![]).await;
  }

  let tending = tended(client, brain).await;
  assert_eq!((tending.counts.apart, tending.counts.failed > 0), (0, true), "{tending:?}");
  assert_eq!(tending.left.uncompared, 2);
  let verdicts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pair_verdicts")
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(verdicts, 0);
}

#[tokio::test]
async fn a_standing_matter_answered_by_its_number_alone_ties_the_row() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&[]).await);
  let served = served(&gateway, &chat, Rules::default()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let node = NewNode {
    kind: "matter".to_owned(),
    text: "Harbour mooring".to_owned(),
    phrasings: Vec::new(),
    actor_name: "writer-a".to_owned(),
    standing: None,
  };
  let matter = client.node_add(brain, &node).await.unwrap().id;
  let row = added(client, brain, "fact", "A numbered berth.", vec![]).await;
  // A row is offered the matters its vector stands near.
  served.store.embed_backlog().await.unwrap();

  let tending = tended(client, brain).await;
  assert_eq!((tending.counts.tied, tending.left.untied), (1, 0), "{tending:?}");
  let tied = client.memory(brain, row).await.unwrap();
  assert_eq!(tied.nodes.iter().map(|node| node.id).collect::<Vec<_>>(), [matter]);
}

#[tokio::test]
async fn a_run_cut_off_is_gone_on_with() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&[]).await);
  let served = served(&gateway, &chat, Rules::default()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  added(client, brain, "fact", "Car, automobile, vehicle: in the shed.", vec![]).await;
  sqlx::query("INSERT INTO tendings (brain_id, started_at, counts) VALUES ($1, 1, '{\"tied\": 5}')")
    .bind(brain)
    .execute(&served.store.pool)
    .await
    .unwrap();

  let tending = tended(client, brain).await;
  assert_eq!((tending.started_at, tending.counts.tied), (Some(1), 6));
  let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tendings")
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(runs, 1);
}

#[tokio::test]
async fn a_merge_of_two_nodes_is_undone_with_their_ties() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&[]).await);
  let served = served(&gateway, &chat, Rules::default()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut nodes = Vec::new();
  for text in ["Car storage", "Harbour mooring"] {
    let node = NewNode {
      kind: "matter".to_owned(),
      text: text.to_owned(),
      phrasings: Vec::new(),
      actor_name: "writer-a".to_owned(),
      standing: None,
    };
    nodes.push(client.node_add(brain, &node).await.unwrap().id);
  }
  let mut rows = Vec::new();
  for (node, text) in nodes.iter().zip(["Dog, puppy, hound: here.", "Garden tomato tomatoes: there."]) {
    let row = added(client, brain, "fact", text, vec![]).await;
    let link = NodeLinking {
      node_id: *node,
      relation: Relation::Calls,
      standing: None,
    };
    client.node_link(brain, row, &link).await.unwrap();
    rows.push(row);
  }
  served.store.embed_backlog().await.unwrap();
  // Two nodes that close are refused at the door, and stand only where their words were embedded later.
  sqlx::query(
    "UPDATE node_phrasings SET vector = (SELECT vector FROM node_phrasings WHERE node_id = $1 LIMIT 1) \
     WHERE node_id = $2",
  )
  .bind(nodes[0])
  .bind(nodes[1])
  .execute(&served.store.pool)
  .await
  .unwrap();
  let ties = || async {
    let mut ties = Vec::new();
    for row in &rows {
      let memory = client.memory(brain, *row).await.unwrap();
      ties.push(memory.nodes.iter().map(|node| node.id).collect::<Vec<_>>());
    }
    ties
  };
  let before = ties().await;

  assert_eq!(tended(client, brain).await.counts.merged, 2);
  let merged = ties().await;
  assert_eq!(merged[0], merged[1]);
  served.store.undo_moves("tending-1").await.unwrap();
  assert_eq!(ties().await, before);
}

/// A row no word of the ask calls, and the ask once asked and then checked by a tending.
async fn missed(past_close: f64) -> (Tending, bool, Served, Chat, Gateway) {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["Automobile"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_nearest: 0,
    past_close,
    ..Rules::default()
  };
  let served = served(&gateway, &chat, rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = added(client, brain, "fact", "Automobile parked nowhere.", vec![]).await;
  // A row the words do find, without which the ask has nothing to read and is not kept.
  added(client, brain, "fact", "A car voucher, nowhere another.", vec![]).await;
  served.store.embed_backlog().await.unwrap();
  let ask = RecallAsk {
    words: "car".to_owned(),
    session_key: Some("session-a".to_owned()),
    ..RecallAsk::default()
  };
  let first = client.recall(brain, &ask).await.unwrap();
  assert!(first.chosen.iter().all(|choice| choice.memory_id != row), "{:?}", first.chosen);
  until(|| {
    let health = served.store.recall_health();
    health.read + health.unread == 1
  })
  .await;

  let tending = tended(client, brain).await;
  let next = RecallAsk {
    session_key: Some("session-b".to_owned()),
    ..ask
  };
  let after = client.recall(brain, &next).await.unwrap();
  let handed = after.chosen.iter().any(|choice| choice.memory_id == row);
  (tending, handed, served, chat, gateway)
}

#[tokio::test]
async fn a_missed_row_becomes_needed_and_comes_in_the_next_recall() {
  let (tending, handed, ..) = missed(0.5).await;
  let counts = &tending.counts;
  assert_eq!(
    (counts.checked, counts.needed, counts.mended, counts.unreached),
    (1, 1, 1, 0),
    "{tending:?}"
  );
  assert!(handed);
}

#[tokio::test]
async fn a_missed_row_no_road_reaches_is_counted_unreached() {
  let (tending, handed, ..) = missed(1.5).await;
  let counts = &tending.counts;
  assert_eq!(
    (counts.checked, counts.needed, counts.mended, counts.unreached),
    (1, 1, 0, 1),
    "{tending:?}"
  );
  assert!(!handed);
}

/// The needed, verified and passed lineages of the brain's one ask.
async fn judged(served: &Served) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
  sqlx::query_as("SELECT needed, verified, passed FROM asks")
    .fetch_one(&served.store.pool)
    .await
    .unwrap()
}

/// One ask of `car`, read behind its answer.
async fn asked_and_read(served: &Served, brain: i64) {
  served.store.embed_backlog().await.unwrap();
  let ask = RecallAsk {
    words: "car".to_owned(),
    session_key: Some("session-a".to_owned()),
    ..RecallAsk::default()
  };
  served.client.recall(brain, &ask).await.unwrap();
  until(|| {
    let health = served.store.recall_health();
    health.read + health.unread == 1
  })
  .await;
}

#[tokio::test]
async fn a_row_the_last_reading_does_not_pick_is_not_counted_and_is_needed_no_more() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["voucher"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    ..Rules::default()
  };
  let served = served(&gateway, &chat, rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = added(client, brain, "fact", "A car voucher, nowhere.", vec![]).await;
  asked_and_read(&served, brain).await;
  assert_eq!(judged(&served).await, (vec![row], vec![], vec![]));

  chat.picking(&[]);
  let tending = tended(client, brain).await;
  let counts = &tending.counts;
  assert_eq!((counts.checked, counts.needed, counts.unreached), (1, 0, 0), "{tending:?}");
  assert_eq!(judged(&served).await, (vec![], vec![], vec![]));
}

#[tokio::test]
async fn only_as_many_rows_as_one_answer_hands_over_are_counted() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["Automobile"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_nearest: 0,
    recall_rows: 1,
    past_close: 1.5,
    ..Rules::default()
  };
  let served = served(&gateway, &chat, rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut rows = Vec::new();
  for name in ["alpha", "bravo", "charlie"] {
    let text = format!("Automobile {name} parked nowhere another.");
    rows.push(added(client, brain, "fact", &text, vec![]).await);
  }
  // A row the words do find, without which the ask has nothing to read and is not kept.
  added(client, brain, "fact", "A car voucher, nowhere another.", vec![]).await;
  asked_and_read(&served, brain).await;

  chat.picking(&["alpha", "bravo", "charlie"]);
  let tending = tended(client, brain).await;
  let counts = &tending.counts;
  assert_eq!((counts.needed, counts.mended, counts.unreached), (1, 0, 1), "{tending:?}");
  assert_eq!(judged(&served).await.1, [rows[0]]);
}

#[tokio::test]
async fn an_ask_longer_than_the_embedding_model_takes_is_checked() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&[]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    ..Rules::default()
  };
  let served = served(&gateway, &chat, rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  added(client, brain, "fact", "A car voucher, nowhere.", vec![]).await;
  served.store.embed_backlog().await.unwrap();
  // What the model's 480 tokens hold of plain letters.
  gateway.gate.limit.store(1_440, Ordering::SeqCst);
  let ask = RecallAsk {
    words: "car ".repeat(1_000),
    session_key: Some("session-a".to_owned()),
    ..RecallAsk::default()
  };
  client.recall(brain, &ask).await.unwrap();
  until(|| {
    let health = served.store.recall_health();
    health.read + health.unread == 1
  })
  .await;

  let tending = tended(client, brain).await;
  assert_eq!((tending.counts.checked, tending.counts.failed), (1, 0), "{tending:?}");
}

#[tokio::test]
async fn a_row_the_words_match_is_read_from_behind_more_than_check_nearest_nearer_rows() {
  let (gateway, chat) = (Gateway::new().await, Chat::needing(&["receipt"]).await);
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_nearest: 1,
    check_nearest: 1,
    actr_threshold: 100.0,
    ..Rules::default()
  };
  let served = served(&gateway, &chat, rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  // About different people, so the tending merges neither into the other before it checks.
  for (text, person) in [
    ("Automobile vehicle parked nowhere.", "person-a"),
    ("Vehicle automobile washed nowhere.", "person-b"),
  ] {
    added(client, brain, "fact", text, vec![subject("person", person)]).await;
  }
  let far = "A car receipt: dog, puppy, hound, garden, tomato, paint, deploy.";
  let row = added(client, brain, "fact", far, vec![]).await;
  served.store.embed_backlog().await.unwrap();
  let ask = RecallAsk {
    words: "car".to_owned(),
    session_key: Some("session-a".to_owned()),
    ..RecallAsk::default()
  };
  let first = client.recall(brain, &ask).await.unwrap();
  assert!(first.chosen.iter().all(|choice| choice.memory_id != row), "{:?}", first.chosen);
  until(|| {
    let health = served.store.recall_health();
    health.read + health.unread == 1
  })
  .await;

  let tending = tended(client, brain).await;
  let counts = &tending.counts;
  assert_eq!((counts.merged, counts.checked, counts.needed), (0, 1, 1), "{tending:?}");
}

#[tokio::test]
async fn a_brain_with_no_chat_model_is_refused_a_tending() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  assert_eq!(refused(served.client.tend(brain).await).0, 409);
}
