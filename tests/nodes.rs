//! Nodes and the memories tied to them (docs/design.md, 「Nodes」): ties are many to many, every writer of a new
//! row carries them over, a learning makes no node beside a near one, and a brain file takes them along.

use crate::support;

use bmo_brain_client::{
  ClientFailure, ExportQuery, Learning, MemoriesQuery, Memory, MemoryMerge, MemoryMove, MemoryStatus,
  MemoryVersion, NewMemory, NewNode, NodeLinking, NodeWant, Relation, Restoration, SharedRoomQuery, Source,
};
use support::{Served, brain_for, brain_of, labels, refused};

fn memory(text: &str) -> NewMemory {
  NewMemory {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

fn node(kind: &str, text: &str) -> NewNode {
  NewNode {
    kind: kind.to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

fn tie(node_id: i64, relation: Relation) -> NodeLinking {
  NodeLinking {
    node_id,
    relation,
    standing: None,
  }
}

fn version(text: &str) -> MemoryVersion {
  MemoryVersion {
    text: Some(text.to_owned()),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

fn moved(status: MemoryStatus) -> MemoryMove {
  MemoryMove {
    status,
    at: None,
    actor_name: "writer-a".to_owned(),
    reason: None,
    text: None,
    standing: None,
  }
}

fn worded(text: &str) -> NodeWant {
  NodeWant {
    text: Some(text.to_owned()),
    ..Default::default()
  }
}

fn learning(text: &str, situations: Vec<NodeWant>) -> Learning {
  Learning {
    kind: "tip".to_owned(),
    text: text.to_owned(),
    subjects: vec![],
    importance: None,
    source: Source::Own,
    confirms: vec![],
    strengthens: None,
    replaces: vec![],
    grounds: vec![],
    concepts: vec![],
    valid_from: None,
    schedule: None,
    situations,
    matters: vec![],
    ends: vec![],
    session_key: None,
    probe: None,
    key: None,
    layer_id: None,
    actor_name: "writer-a".to_owned(),
    labels: labels(&[]),
    internal_only: None,
    shared: None,
    locked: None,
    standing: None,
    fixed: None,
  }
}

/// The nodes a memory is tied to, each by its id and relation.
fn ties(memory: &Memory) -> Vec<(i64, Relation)> {
  memory.nodes.iter().map(|node| (node.id, node.relation)).collect()
}

/// The words of the nodes a memory is tied to.
fn tied_words(memory: &Memory) -> Vec<(String, Relation)> {
  let mut words: Vec<(String, Relation)> =
    memory.nodes.iter().map(|node| (node.text.clone(), node.relation)).collect();
  words.sort_by(|a, b| a.0.cmp(&b.0));
  words
}

#[tokio::test]
async fn memories_and_nodes_are_tied_many_to_many_within_one_brain_and_nodes_stay_out_of_the_reads() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let asked = client.node_add(brain, &node("situation", "Someone asked for a task.")).await.unwrap();
  let paint = client.node_add(brain, &node("matter", "Painting the fence.")).await.unwrap();
  assert_eq!(
    refused(client.node_add(brain, &node("situation", "someone asked for a task.")).await),
    (409, "conflict".to_owned())
  );
  let first = client.memory_add(brain, &memory("Ask which colour first.")).await.unwrap();
  let second = client.memory_add(brain, &memory("The brushes are in the shed.")).await.unwrap();
  for id in [first.id, second.id] {
    client.node_link(brain, id, &tie(asked.id, Relation::Calls)).await.unwrap();
  }
  let both = client.node_link(brain, first.id, &tie(paint.id, Relation::Calls)).await.unwrap();
  assert_eq!(ties(&both), [(asked.id, Relation::Calls), (paint.id, Relation::Calls)]);
  assert_eq!(
    refused(client.node_link(brain, first.id, &tie(paint.id, Relation::Calls)).await),
    (409, "conflict".to_owned())
  );
  assert_eq!(
    refused(client.node_link(brain, asked.id, &tie(paint.id, Relation::Calls)).await),
    (409, "conflict".to_owned())
  );

  let other = brain_for(client, "agent-b").await;
  let theirs = client.node_add(other, &node("situation", "Someone left.")).await.unwrap();
  assert_eq!(
    refused(client.node_link(brain, first.id, &tie(theirs.id, Relation::Calls)).await),
    (404, "not-found".to_owned())
  );

  let listed = client.memories(brain, &MemoriesQuery::default()).await.unwrap().items;
  assert_eq!(listed.iter().map(|m| m.id).collect::<Vec<_>>(), [first.id, second.id]);
  let nodes = MemoriesQuery {
    node: Some(true),
    ..Default::default()
  };
  let listed = client.memories(brain, &nodes).await.unwrap().items;
  assert_eq!(listed.iter().map(|m| m.id).collect::<Vec<_>>(), [asked.id, paint.id]);
  let under = MemoriesQuery {
    node_id: Some(paint.id),
    ..Default::default()
  };
  assert_eq!(client.memories(brain, &under).await.unwrap().items.len(), 1);
  // What a partner reads holds no node and no node's words.
  let shared = client
    .shared_memories(brain, &MemoriesQuery::default(), &SharedRoomQuery::default())
    .await
    .unwrap()
    .items;
  assert!(shared.iter().all(|m| !m.node && m.nodes.is_empty()) && shared.len() == 2, "{shared:?}");
}

#[tokio::test]
async fn a_version_a_merge_and_a_restoration_carry_the_ties_over() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let asked = client.node_add(brain, &node("situation", "Someone asked for a task.")).await.unwrap();
  let paint = client.node_add(brain, &node("matter", "Painting the fence.")).await.unwrap();
  let first = client.memory_add(brain, &memory("Ask which colour first.")).await.unwrap();
  let second = client.memory_add(brain, &memory("Ask what colour it is to be.")).await.unwrap();
  client.node_link(brain, first.id, &tie(asked.id, Relation::Calls)).await.unwrap();
  client.node_link(brain, second.id, &tie(paint.id, Relation::Ends)).await.unwrap();

  let newer = client.memory_version(brain, first.id, &version("Ask the colour first.")).await.unwrap();
  assert_eq!(ties(&newer), [(asked.id, Relation::Calls)]);
  let merged = client
    .memory_merge(
      brain,
      &MemoryMerge {
        memory_ids: vec![newer.id, second.id],
        kind: "fact".to_owned(),
        text: "Ask the colour before painting.".to_owned(),
        actor_name: "writer-a".to_owned(),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  let both = [(asked.id, Relation::Calls), (paint.id, Relation::Ends)];
  assert_eq!(ties(&merged), both);

  let ending = MemoriesQuery {
    ends: Some(true),
    status: Some("active".to_owned()),
    ..Default::default()
  };
  let listed = client.memories(brain, &ending).await.unwrap().items;
  assert_eq!(listed.iter().map(|m| m.id).collect::<Vec<_>>(), [merged.id]);

  // A node with memories tied to it is not closed; its new version takes them.
  assert_eq!(
    refused(client.memory_move(brain, asked.id, &moved(MemoryStatus::Done)).await),
    (409, "conflict".to_owned())
  );
  let reworded = client.memory_version(brain, asked.id, &version("Work was asked for.")).await.unwrap();
  assert!(reworded.node);
  assert_eq!(
    client.phrasings(brain, reworded.id).await.unwrap(),
    ["Someone asked for a task.", "Work was asked for."]
  );
  let held = client.memory(brain, merged.id).await.unwrap();
  assert_eq!(ties(&held), [(paint.id, Relation::Ends), (reworded.id, Relation::Calls)]);

  let requested = client.node_add(brain, &node("situation", "A request came in.")).await.unwrap();
  let one = client
    .memory_merge(
      brain,
      &MemoryMerge {
        memory_ids: vec![reworded.id, requested.id],
        kind: "situation".to_owned(),
        text: "Work was requested.".to_owned(),
        actor_name: "writer-a".to_owned(),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(client.phrasings(brain, one.id).await.unwrap().len(), 4);
  let held = client.memory(brain, merged.id).await.unwrap();
  assert_eq!(ties(&held), [(paint.id, Relation::Ends), (one.id, Relation::Calls)]);

  client.memory_move(brain, merged.id, &moved(MemoryStatus::Done)).await.unwrap();
  let restored = client
    .memory_restore(
      brain,
      merged.id,
      &Restoration {
        actor_name: "writer-a".to_owned(),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(ties(&restored), ties(&held));
}

#[tokio::test]
async fn a_learning_makes_no_node_beside_a_near_one_unless_it_says_the_node_is_new() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let first = client
    .learn(brain, &learning("Ask which colour first.", vec![worded("Someone asked me to paint.")]))
    .await
    .unwrap()
    .written
    .unwrap();
  let asked = first.nodes[0].id;

  let near = learning("Ask when it is due.", vec![worded("Someone asked me to paint a fence.")]);
  let Err(ClientFailure::Answered {
    status: 409,
    answer: Some(answer),
  }) = client.learn(brain, &near).await
  else {
    panic!("a near node was not asked about");
  };
  assert_eq!(answer.code, "similar-node");
  assert_eq!(answer.nodes.iter().map(|node| node.id).collect::<Vec<_>>(), [asked]);
  assert_eq!(client.memories(brain, &MemoriesQuery::default()).await.unwrap().items.len(), 1);

  let same = client
    .learn(brain, &learning("Ask when it is due.", vec![worded("someone asked me to paint.")]))
    .await
    .unwrap()
    .written
    .unwrap();
  assert_eq!(ties(&same), [(asked, Relation::Calls)]);

  let mut other = learning("Ask who pays.", vec![]);
  other.ends = vec![NodeWant {
    new: true,
    ..worded("Someone asked me to paint a fence.")
  }];
  other.concepts = vec!["fence paint".to_owned()];
  let written = client.learn(brain, &other).await.unwrap().written.unwrap();
  assert_eq!(
    tied_words(&written),
    [
      ("Someone asked me to paint a fence.".to_owned(), Relation::Ends),
      ("fence paint".to_owned(), Relation::Calls)
    ]
  );
  assert!(written.nodes.iter().any(|node| node.kind == "matter") && written.subjects.is_empty());

  // A fuller version keeps the ties of each kind it names none of.
  let mut fuller = learning("Ask who pays for the paint.", vec![worded("Someone asked me to paint.")]);
  fuller.strengthens = Some(written.id);
  let fuller = client.learn(brain, &fuller).await.unwrap().written.unwrap();
  assert_eq!(fuller.nodes.len(), 3, "{:?}", fuller.nodes);
}

#[tokio::test]
async fn one_learning_makes_its_own_near_nodes_and_a_reversed_situation_is_asked_about() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  // Two new nodes near each other, nothing standing before: both are made.
  let mut both = learning("Ask which colour first.", vec![worded("Someone asked me for paint.")]);
  both.ends = vec![worded("Someone asked me for a paint fence.")];
  let written = client.learn(brain, &both).await.unwrap().written.unwrap();
  assert_eq!(written.nodes.len(), 2);
  assert_eq!(written.nodes[0].kind, "situation");

  // The same stems the other way round name no node by themselves.
  let reversed = learning("Wait for the answer.", vec![worded("I asked someone for paint.")]);
  assert_eq!(refused(client.learn(brain, &reversed).await), (409, "similar-node".to_owned()));
}

#[tokio::test]
async fn a_brain_file_takes_the_ties_along_and_a_file_of_the_shape_before_is_read() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain_of(client).await;
  let target = brain_for(client, "agent-b").await;
  let mut learned = learning("Ask which colour first.", vec![worded("Someone asked me to paint.")]);
  learned.ends = vec![NodeWant {
    new: true,
    ..worded("The fence was painted.")
  }];
  learned.key = Some("colour".to_owned());
  let written = client.learn(source, &learned).await.unwrap().written.unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();

  client.inject(target, file.clone()).await.unwrap();
  let taken = client.memories(target, &MemoriesQuery::default()).await.unwrap().items;
  assert_eq!(tied_words(&taken[0]), tied_words(&written));
  let again = client.inject(target, file.clone()).await.unwrap();
  assert_eq!((again.memories_added, again.memories_superseded), (0, 0));

  let path = std::env::temp_dir().join(format!("bmo-brain-shape-6-{}.sqlite", std::process::id()));
  std::fs::write(&path, &file).unwrap();
  let db = rusqlite::Connection::open(&path).unwrap();
  db.execute_batch(
    "DELETE FROM memories WHERE node; ALTER TABLE memories DROP COLUMN node; DROP TABLE memory_links; \
     DROP TABLE node_phrasings; UPDATE brain_file SET shape = 6; \
     ALTER TABLE memories ADD COLUMN recall_condition TEXT; ALTER TABLE memories ADD COLUMN release_condition TEXT; \
     UPDATE memories SET text = 'Ask the colour first.', recall_condition = 'the fence is painted';",
  )
  .unwrap();
  db.close().unwrap();
  let older = std::fs::read(&path).unwrap();
  std::fs::remove_file(&path).unwrap();
  let injected = client.inject(target, older).await.unwrap();
  assert_eq!(injected.memories_superseded, 1);
  let taken = client.memories(target, &MemoriesQuery::default()).await.unwrap().items;
  let live = taken.iter().find(|m| m.status == MemoryStatus::Active).unwrap();
  // The older file says nothing of ties, so the row keeps those it had.
  assert_eq!(live.text, "Ask the colour first.");
  // The words of its condition call it as a situation, beside the ties it had.
  assert!(live.nodes.iter().any(|node| node.text == "the fence is painted"), "{:?}", live.nodes);
}

#[tokio::test]
async fn a_node_keeps_its_own_words_and_a_memory_is_untied() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let asked = client.node_add(brain, &node("situation", "Someone asked for a task.")).await.unwrap();
  let first = client.memory_add(brain, &memory("Ask which colour first.")).await.unwrap();
  client.node_link(brain, first.id, &tie(asked.id, Relation::Calls)).await.unwrap();
  let untie = bmo_brain_client::UnlinkQuery {
    relation: Relation::Calls,
    standing: None,
  };
  assert!(client.node_unlink(brain, first.id, asked.id, &untie).await.unwrap().nodes.is_empty());
  assert_eq!(
    refused(client.node_unlink(brain, first.id, asked.id, &untie).await),
    (404, "not-found".to_owned())
  );
  client.memory_move(brain, asked.id, &moved(MemoryStatus::Done)).await.unwrap();
}
