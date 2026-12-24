//! Recall by nodes (docs/design.md, 「Recall」): a turn matches nodes by meaning, orders rows by the kinds it
//! matched and the steps from them, closes nothing, attaches instructions when needed and explains itself
//! without recording.

use std::sync::atomic::Ordering;

use bmo_brain_client::{
  BrainClient, Declaration, DeclaredMemory, Learning, MemoriesQuery, NewMemory, NodeLinking, NodeWant,
  Only, Recall, RecallAsk, Relation, Rules, Source, SubjectKey,
};
use sqlx::PgPool;

use crate::support::{Reranking, Served, brain_of, refused, subject};
use crate::vectors::{Gateway, asked_in_korean};

fn rules() -> Rules {
  Rules {
    node_match: 0.7,
    node_instruction: 0.5,
    // These tests are of the roads by words and nodes: every row of a small brain would be among the nearest.
    recall_nearest: 0,
    // The stand-in's cosines stand under the floor the default weights are made for.
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    ..Rules::default()
  }
}

async fn served(gateway: &Gateway) -> (Served, i64) {
  let served = Served::embedding_by(gateway.config("stand-in"), rules()).await;
  let brain = brain_of(&served.client).await;
  (served, brain)
}

fn nodes(words: &[&str]) -> Vec<NodeWant> {
  words
    .iter()
    .map(|word| NodeWant {
      text: Some((*word).to_owned()),
      ..Default::default()
    })
    .collect()
}

/// A memory tied to these situations, matters and ending situations, about these subjects.
async fn taught(
  client: &BrainClient,
  brain: i64,
  text: &str,
  [situations, matters, ends]: [&[&str]; 3],
  subjects: &[SubjectKey],
) -> i64 {
  let learning = Learning {
    kind: "tip".to_owned(),
    text: text.to_owned(),
    subjects: subjects.to_vec(),
    importance: None,
    source: Source::Own,
    confirms: vec![],
    strengthens: None,
    replaces: vec![],
    grounds: vec![],
    concepts: vec![],
    valid_from: None,
    recall_condition: None,
    release_condition: None,
    schedule: None,
    situations: nodes(situations),
    matters: nodes(matters),
    ends: nodes(ends),
    session_key: None,
    probe: None,
    key: None,
    layer_id: None,
    actor_name: "writer-a".to_owned(),
    labels: Default::default(),
    locked: None,
    internal_only: None,
    shared: None,
    standing: None,
    fixed: None,
  };
  client.learn(brain, &learning).await.unwrap().written.unwrap().id
}

fn turn(words: &str) -> RecallAsk {
  RecallAsk {
    words: words.to_owned(),
    record: Some(false),
    explain: Some(true),
    ..RecallAsk::default()
  }
}

async fn recalled(served: &Served, brain: i64, ask: &RecallAsk) -> Recall {
  served.store.embed_backlog().await.unwrap();
  served.client.recall(brain, ask).await.unwrap()
}

fn chosen(recall: &Recall) -> Vec<i64> {
  recall.chosen.iter().map(|choice| choice.memory_id).collect()
}

#[tokio::test]
async fn korean_and_english_match_one_node_and_the_pieces_match_it_where_the_long_text_is_late() {
  let gateway = Gateway::new().await;
  let mut config = gateway.config("stand-in");
  config.query_timeout_ms = 500;
  let served = Served::embedding_by(config, rules()).await;
  let brain = brain_of(&served.client).await;
  let row =
    taught(&served.client, brain, "Name the colour first.", [&["asked request"], &[], &[]], &[]).await;

  for words in ["asked", asked_in_korean()] {
    let recall = recalled(&served, brain, &turn(words)).await;
    assert_eq!(chosen(&recall), [row], "{words}: {:?}", recall.chosen);
    let trail = &recall.explain.unwrap().chosen[0];
    assert_eq!((trail.hops, trail.through[0].text.as_str()), (Some(0), "asked request"));
  }

  gateway.gate.slow_over.store(400, Ordering::SeqCst);
  let long = format!("{} {}", "zz ".repeat(400), asked_in_korean());
  let recall = recalled(&served, brain, &turn(&long)).await;
  assert_eq!(chosen(&recall), [row], "{:?}", recall.chosen);
}

#[tokio::test]
async fn a_situation_alone_brings_only_what_is_about_no_one_and_a_matter_is_crossed() {
  let gateway = Gateway::new().await;
  let (served, brain) = served(&gateway).await;
  let client = &served.client;
  let b = subject("person", "person:b");
  let c = subject("person", "person:c");
  let asked: &[&str] = &["asked request"];
  let all = taught(
    client,
    brain,
    "Wear gloves.",
    [asked, &["painting", "orchard"], &[]],
    std::slice::from_ref(&b),
  )
  .await;
  let anyone = taught(client, brain, "Say when.", [asked, &[], &[]], &[]).await;
  let next = taught(client, brain, "The ladder is in the shed.", [&[], &["orchard"], &[]], &[]).await;
  let theirs = taught(client, brain, "Prefers mornings.", [asked, &[], &[]], &[c]).await;
  let unrelated = taught(client, brain, "Tag the build.", [&[], &["deploy"], &[]], &[]).await;
  let room = subject("room", "room:a");
  let old = NewMemory {
    kind: "fact".to_owned(),
    text: "The roof leaked.".to_owned(),
    subjects: vec![room.clone()],
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let old = client.memory_add(brain, &old).await.unwrap().id;
  sqlx::query("UPDATE memories SET created_at = created_at - 400::bigint * 86400000 WHERE id = $1")
    .bind(old)
    .execute(&served.store.pool)
    .await
    .unwrap();

  let ask = RecallAsk {
    room: Some(room),
    speakers: vec![b],
    ..turn("request paint")
  };
  let recall = recalled(&served, brain, &ask).await;

  let mut handed = chosen(&recall);
  handed.sort_unstable();
  assert_eq!(handed, [all, anyone, next], "{:?}", recall.chosen);
  assert!(!handed.contains(&theirs) && !handed.contains(&unrelated));
  let trails = recall.explain.unwrap().chosen;
  let crossed = trails.iter().find(|trail| trail.memory_id == next).unwrap();
  assert_eq!(crossed.hops, Some(1));
  assert!(crossed.through.iter().any(|node| node.text == "orchard"), "{crossed:?}");
}

#[tokio::test]
async fn a_recall_closes_nothing_and_says_which_rows_it_may_have_ended() {
  let gateway = Gateway::new().await;
  let (served, brain) = served(&gateway).await;
  let client = &served.client;
  let row =
    taught(client, brain, "Water the beans.", [&["asked request"], &[], &["finished done"]], &[]).await;
  let worded = NewMemory {
    kind: "fact".to_owned(),
    text: "The fence needs paint.".to_owned(),
    release_condition: Some("the fence is painted".to_owned()),
    schedule: None,
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let worded = client.memory_add(brain, &worded).await.unwrap().id;

  let alone = recalled(&served, brain, &turn("done")).await;
  assert!(!chosen(&alone).contains(&row), "an ending surfaces nothing: {:?}", alone.chosen);

  recalled(&served, brain, &turn("the fence is painted")).await;
  let both = recalled(&served, brain, &turn("request done")).await;
  assert_eq!(both.ending, [row], "{:?}", both.chosen);
  assert!(both.block.contains("may have ended"), "{}", both.block);
  for id in [row, worded] {
    assert_eq!(client.memory(brain, id).await.unwrap().status.name(), "active");
  }
}

#[tokio::test]
async fn a_declared_instruction_attaches_by_its_node_and_every_other_one_as_before_nodes() {
  let gateway = Gateway::new().await;
  let (served, brain) = served(&gateway).await;
  let client = &served.client;
  let room = subject("room", "room:a");
  let rule = |text: &str, subjects: &[SubjectKey]| NewMemory {
    kind: "rule".to_owned(),
    text: text.to_owned(),
    subjects: subjects.to_vec(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let unmigrated = client
    .memory_add(brain, &rule("Answer briefly.", std::slice::from_ref(&room)))
    .await
    .unwrap()
    .id;
  let held = |key: &str, situation: &str| DeclaredMemory {
    key: key.to_owned(),
    kind: "rule".to_owned(),
    text: format!("Instruction {key}."),
    situations: Some(vec![situation.to_owned()]),
    ..Default::default()
  };
  let declaration = Declaration {
    held_by: "holder-a".to_owned(),
    memories: vec![held("a.asked", "asked request"), held("a.done", "finished done")],
    within: None,
  };
  client.declare(&declaration).await.unwrap();
  // A held row declared by its condition and tied since, as a move ties it.
  let conditioned = Declaration {
    held_by: "holder-b".to_owned(),
    memories: vec![DeclaredMemory {
      key: "b.old".to_owned(),
      kind: "rule".to_owned(),
      text: "Instruction b.old.".to_owned(),
      recall_condition: Some("the shed is opened".to_owned()),
      ..Default::default()
    }],
    within: None,
  };
  client.declare(&conditioned).await.unwrap();
  let pool = PgPool::connect(&served.address()).await.unwrap();
  let old: i64 = sqlx::query_scalar("SELECT id FROM memories WHERE key = 'b.old'")
    .fetch_one(&pool)
    .await
    .unwrap();
  let fact = client
    .memory_add(
      brain,
      &NewMemory {
        kind: "fact".to_owned(),
        ..rule("Asked about the shed.", &[])
      },
    )
    .await
    .unwrap()
    .id;
  // A rule of this room tied to a node since, which adds a road and takes none.
  let tied = rule("Instruction a.room.", std::slice::from_ref(&room));
  let tied = client.memory_add(brain, &tied).await.unwrap().id;
  let asked_node = client
    .memories(
      brain,
      &MemoriesQuery {
        node: Some(true),
        ..Default::default()
      },
    )
    .await
    .unwrap()
    .items
    .into_iter()
    .find(|node| node.text == "asked request")
    .unwrap()
    .id;
  let linking = NodeLinking {
    node_id: asked_node,
    relation: Relation::Calls,
    standing: None,
  };
  client.node_link(brain, tied, &linking).await.unwrap();
  // A rule a move tied, which its words alone reach as before.
  let muted = client.memory_add(brain, &rule("Instruction m.moved.", &[])).await.unwrap().id;
  sqlx::query("INSERT INTO memory_links (memory_id, node_id, relation) VALUES ($1, $2, 'calls')")
    .bind(old)
    .bind(asked_node)
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO memory_links (memory_id, node_id, relation, moved) VALUES ($1, $2, 'calls', true)",
  )
  .bind(muted)
  .bind(asked_node)
  .execute(&pool)
  .await
  .unwrap();
  let of = |recall: &Recall| {
    let mut texts: Vec<String> = recall
      .block
      .lines()
      .filter(|line| line.contains("Instruction") || line.contains("briefly"))
      .map(|line| line.rsplit_once(' ').unwrap().1.to_owned())
      .collect();
    texts.sort();
    texts
  };
  let here = |words: &str| RecallAsk {
    room: Some(room.clone()),
    only: Some(Only::Instructions),
    ..turn(words)
  };

  let asked = recalled(&served, brain, &here("request")).await;
  assert_eq!(of(&asked), ["a.asked.", "a.room.", "b.old.", "briefly."], "{}", asked.block);
  assert!(!chosen(&asked).contains(&fact), "{:?}", asked.chosen);
  let done = recalled(&served, brain, &here("done")).await;
  assert_eq!(of(&done), ["a.done.", "a.room.", "b.old.", "briefly."], "{}", done.block);
  let step = RecallAsk {
    step: Some(true),
    ..here("done")
  };
  // The room's rules are owed at a step as before; the declared row comes by its node, and the held row of before
  // stood at the turn's opening.
  assert_eq!(of(&recalled(&served, brain, &step).await), ["a.done.", "a.room.", "briefly."]);

  let memories = RecallAsk {
    only: Some(Only::Memories),
    ..here("request")
  };
  let memories = recalled(&served, brain, &memories).await;
  assert!(
    of(&memories).is_empty() && !chosen(&memories).contains(&unmigrated),
    "{}",
    memories.block
  );

  gateway.gate.down.store(true, Ordering::SeqCst);
  let unasked = client.recall(brain, &here("anything")).await.unwrap();
  assert_eq!(
    of(&unasked),
    ["a.asked.", "a.done.", "a.room.", "b.old.", "briefly."],
    "{}",
    unasked.block
  );
}

/// Every table of the store, each as one digest of its rows.
async fn tables(pool: &PgPool) -> Vec<(String, String)> {
  let names: Vec<String> =
    sqlx::query_scalar("SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY 1")
      .fetch_all(pool)
      .await
      .unwrap();
  let mut all = Vec::new();
  for name in names {
    let digest = sqlx::query_scalar(&format!(
      "SELECT md5(COALESCE(string_agg(t::text, ',' ORDER BY t::text), '')) FROM \"{name}\" t"
    ))
    .fetch_one(pool)
    .await
    .unwrap();
    all.push((name, digest));
  }
  all
}

#[tokio::test]
async fn an_explained_recall_names_what_the_budget_left_out_and_records_nothing() {
  let gateway = Gateway::new().await;
  let (served, brain) = served(&gateway).await;
  let client = &served.client;
  let first = taught(client, brain, "Say when.", [&["asked request"], &[], &[]], &[]).await;
  let second = taught(client, brain, "Name a colour.", [&["asked request"], &[], &[]], &[]).await;
  served.store.embed_backlog().await.unwrap();
  let before = tables(&served.store.pool).await;

  let ask = RecallAsk {
    session_key: Some("run-a".to_owned()),
    budget_tokens: Some(1),
    ..turn("request")
  };
  let recall = client.recall(brain, &ask).await.unwrap();

  let explain = recall.explain.unwrap();
  let mut left: Vec<i64> = explain.left_out.iter().map(|trail| trail.memory_id).collect();
  left.sort_unstable();
  assert_eq!(left, [first, second], "{explain:?}");
  assert_eq!(tables(&served.store.pool).await, before);

  let recording = RecallAsk {
    record: None,
    ..ask
  };
  assert_eq!(refused(client.recall(brain, &recording).await), (400, "bad-request".to_owned()));
}

#[tokio::test]
async fn where_meaning_answers_a_row_the_common_words_alone_reach_is_left_out() {
  let gateway = Gateway::new().await;
  let served = Served::embedding_by(gateway.config("stand-in"), rules()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut ids = Vec::new();
  for text in ["ladder broke", "gate", "shed", "well", "barn", "hedge"] {
    let row = NewMemory {
      kind: "fact".to_owned(),
      text: format!("Orchard {text}."),
      actor_name: "writer-a".to_owned(),
      ..Default::default()
    };
    ids.push(client.memory_add(brain, &row).await.unwrap().id);
  }
  let recall = recalled(&served, brain, &turn("orchard ladder")).await;
  assert_eq!(chosen(&recall), [ids[0]], "{:?}", recall.chosen);
}

#[tokio::test]
async fn a_rule_found_the_old_way_keeps_its_place_among_the_rerank_candidates_node_rows_fill() {
  let gateway = Reranking::new().await;
  let rules = Rules {
    rerank_candidates: 2,
    recall_ms: 60_000,
    actr_threshold: -1_000.0,
    ..Rules::default()
  };
  let served = Served::reranking(gateway.config(), rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut led = Vec::new();
  for text in ["The gate sticks.", "The well is dry.", "The path floods."] {
    led.push(taught(client, brain, text, [&[], &["orchard"], &[]], &[]).await);
  }
  let rule = NewMemory {
    kind: "rule".to_owned(),
    text: "Name the zyzzyva first.".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let rule = client.memory_add(brain, &rule).await.unwrap().id;

  let recall = client.recall(brain, &turn("orchard zyzzyva")).await.unwrap();

  assert_eq!(gateway.asked()[0]["documents"].as_array().unwrap().len(), 2);
  let chosen = chosen(&recall);
  assert!(chosen.contains(&rule), "{chosen:?}");
  assert_eq!(chosen.iter().filter(|id| led.contains(id)).count(), 1, "{chosen:?}");
}
