//! Shared reading (docs/design.md, 「Shared reading」): what another agent is handed of a brain is its live rows
//! of the shared types that name no room but the one asked, by no route is anything else reached, and the
//! reading leaves no trace in the brain read.

use crate::support;

use bmo_brain_client::{
  BrainClient, Declaration, DeclaredMemory, Fold, MemoriesQuery, MemoryMove, MemoryStatus, MissesQuery,
  NewBrain, NewMemory, Recall, RecallAsk, Rules, SharedRecallAsk, SharedRoomQuery, SharedSimilarAsk,
  SimilarAsk, SubjectKey,
};
use support::{Served, labels, refused};

fn subject(kind: &str, key: &str) -> SubjectKey {
  SubjectKey {
    kind: kind.to_owned(),
    key: key.to_owned(),
  }
}

fn memory(kind: &str, text: &str, subjects: &[SubjectKey], marks: &[(&str, &str)]) -> NewMemory {
  NewMemory {
    key: None,
    kind: kind.to_owned(),
    text: text.to_owned(),
    layer_id: None,
    position: None,
    subject_ids: vec![],
    subjects: subjects.to_vec(),
    importance: Some(5),
    valid_from: None,
    recall_condition: None,
    release_condition: None,
    schedule: None,
    status: None,
    actor_name: "writer-a".to_owned(),
    labels: labels(marks),
    internal_only: None,
    shared: None,
    locked: None,
    standing: None,
    fixed: None,
  }
}

async fn brain_of(client: &BrainClient, agent: &str) -> i64 {
  client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: agent.to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap()
    .id
}

async fn added(client: &BrainClient, brain: i64, row: NewMemory) -> i64 {
  client.memory_add(brain, &row).await.unwrap().id
}

/// The rows of a brain every reading below is asked against: those another agent is handed in room `r1`, the
/// ones bound to no room first, and those it never is.
async fn filled(client: &BrainClient, brain: i64) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
  let room = |key: &str| subject("room", key);
  let anywhere = [
    added(
      client,
      brain,
      memory("fact", "The kiln fires at dawn.", &[subject("person", "p1")], &[]),
    )
    .await,
    added(client, brain, memory("note", "The kiln door sticks.", &[], &[])).await,
  ];
  let here = [
    added(client, brain, memory("note", "The kiln shed is cold.", &[room("r1")], &[])).await,
    added(client, brain, memory("note", "The kiln log is blue.", &[], &[("chat_id", "r1")])).await,
    added(
      client,
      brain,
      memory("note", "The kiln rota is posted.", &[], &[("path", "rooms/r1/a")]),
    )
    .await,
  ];
  let mut never = vec![
    added(client, brain, memory("note", "The kiln of the second shed.", &[room("r2")], &[])).await,
    added(client, brain, memory("note", "The kiln of both sheds.", &[room("r1"), room("r2")], &[])).await,
  ];
  for (label, value) in [("chat_id", "r2"), ("room", "r2"), ("path", "rooms/r2/a"), ("scope", "[chat:r2]")]
  {
    let text = format!("The kiln told under {label}.");
    never.push(added(client, brain, memory("note", &text, &[], &[(label, value)])).await);
  }
  for kind in ["persona", "lore", "episode", "reflection", "promise", "followup", "rule"] {
    let text = format!("The kiln as a {kind}.");
    never.push(added(client, brain, memory(kind, &text, &[], &[])).await);
  }
  let closed = added(client, brain, memory("note", "The kiln was red.", &[], &[])).await;
  client
    .memory_move(
      brain,
      closed,
      &MemoryMove {
        status: MemoryStatus::Invalidated,
        at: None,
        actor_name: "writer-a".to_owned(),
        reason: None,
        text: None,
        standing: None,
      },
    )
    .await
    .unwrap();
  never.push(closed);
  client
    .declare(&Declaration {
      within: None,
      held_by: "holder-a".to_owned(),
      memories: vec![DeclaredMemory {
        key: "line".to_owned(),
        kind: "situation".to_owned(),
        text: "The kiln line a holder left.".to_owned(),
        actor_name: None,
        subjects: vec![],
        importance: None,
        valid_from: None,
        recall_condition: None,
        release_condition: None,
        situations: None,
        matters: None,
        always: None,
        labels: labels(&[]),
      }],
    })
    .await
    .unwrap();
  let held = client
    .memories(
      brain,
      &MemoriesQuery {
        held: Some(true),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap();
  never.extend(held.items.iter().map(|row| row.id));
  (anywhere.to_vec(), here.to_vec(), never)
}

fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
  ids.sort_unstable();
  ids
}

fn chosen(recall: &Recall) -> Vec<i64> {
  sorted(recall.chosen.iter().map(|choice| choice.memory_id).collect())
}

fn room_of(key: Option<&str>) -> SharedRoomQuery {
  SharedRoomQuery {
    room: key.map(str::to_owned),
  }
}

fn turn(reader: i64, room: Option<&str>, words: &str, session: Option<&str>) -> SharedRecallAsk {
  SharedRecallAsk {
    ask: RecallAsk {
      room: room.map(|key| subject("room", key)),
      words: words.to_owned(),
      session_key: session.map(str::to_owned),
      budget_tokens: Some(4_000),
      ..RecallAsk::default()
    },
    reader_brain_id: reader,
  }
}

#[tokio::test]
async fn the_shared_list_and_likes_answer_nothing_of_another_room_or_an_unshared_row() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client, "agent-a").await;
  let (anywhere, here, never) = filled(client, brain).await;
  assert_eq!(never.len(), 15);

  let all = MemoriesQuery {
    limit: Some(100),
    ..MemoriesQuery::default()
  };
  let listed = |page: bmo_brain_client::Page<bmo_brain_client::Memory>| {
    sorted(page.items.iter().map(|row| row.id).collect())
  };
  let in_room = client.shared_memories(brain, &all, &room_of(Some("r1"))).await.unwrap();
  assert_eq!(listed(in_room), sorted([anywhere.clone(), here.clone()].concat()));
  let in_none = client.shared_memories(brain, &all, &room_of(None)).await.unwrap();
  assert_eq!(listed(in_none), anywhere);
  // A list by words is an explicit read of the brain's own, and records nothing when shared.
  let by_words = MemoriesQuery {
    q: Some("zeppelin".to_owned()),
    ..MemoriesQuery::default()
  };
  assert!(client.shared_memories(brain, &by_words, &room_of(None)).await.unwrap().items.is_empty());
  let past = MemoriesQuery {
    as_of: Some(1),
    ..MemoriesQuery::default()
  };
  assert_eq!(refused(client.shared_memories(brain, &past, &room_of(None)).await).0, 400);

  let like = |text: &str, room: Option<&str>| SharedSimilarAsk {
    ask: SimilarAsk {
      text: text.to_owned(),
      limit: Some(50),
      ..SimilarAsk::default()
    },
    room: room.map(str::to_owned),
  };
  let likes = |rows: Vec<bmo_brain_client::Memory>| sorted(rows.iter().map(|row| row.id).collect());
  let in_room = client.shared_similar(brain, &like("kiln", Some("r1"))).await.unwrap();
  assert_eq!(likes(in_room), sorted([anywhere.clone(), here].concat()));
  let in_none = client.shared_similar(brain, &like("kiln", None)).await.unwrap();
  assert_eq!(likes(in_none), anywhere);
  assert!(client.shared_similar(brain, &like("zeppelin", None)).await.unwrap().is_empty());
  let mut past = like("kiln", None);
  past.ask.as_of = Some(1);
  assert_eq!(refused(client.shared_similar(brain, &past).await).0, 400);

  assert_eq!(client.memory(brain, anywhere[0]).await.unwrap().use_count, 0);
  assert!(client.misses(brain, &MissesQuery::default()).await.unwrap().items.is_empty());
}

#[tokio::test]
async fn a_shared_recall_hands_only_shared_rows_by_words_or_by_a_shared_subject() {
  // No activation cut, so what is left out is left out by the sharing condition alone.
  let served = Served::ruled(Rules {
    actr_threshold: -100.0,
    recall_ms: 60_000,
    ..Rules::default()
  })
  .await;
  let client = &served.client;
  let brain = brain_of(client, "agent-a").await;
  let reader = brain_of(client, "agent-b").await;
  let (anywhere, here, never) = filled(client, brain).await;
  // Rows no word of the turn names, reached only across the subject they share with one it does.
  let glaze = subject("topic", "glaze");
  added(
    client,
    brain,
    memory("note", "Cobalt stands on the top shelf.", std::slice::from_ref(&glaze), &[]),
  )
  .await;
  let hidden = added(
    client,
    brain,
    memory("note", "Borax arrived Friday.", &[glaze.clone(), subject("room", "r2")], &[]),
  )
  .await;

  // The speaker's fact and the rows of the room come, none of them held back as the core's.
  let mut in_room = turn(reader, Some("r1"), "kiln", None);
  in_room.ask.speakers = vec![subject("person", "p1")];
  let shared = chosen(&client.shared_recall(brain, &in_room).await.unwrap());
  assert_eq!(shared, sorted([anywhere.clone(), here].concat()));
  in_room.ask.room = None;
  assert_eq!(chosen(&client.shared_recall(brain, &in_room).await.unwrap()), anywhere);

  let asked = turn(reader, Some("r1"), "cobalt", None);
  let shared = chosen(&client.shared_recall(brain, &asked).await.unwrap());
  assert!(!shared.is_empty() && !shared.contains(&hidden), "{shared:?}");
  assert!(never.iter().all(|id| !shared.contains(id)), "{shared:?}");
  // The brain's own recall of the same words does reach what the shared one left out.
  let own = RecallAsk {
    record: Some(false),
    ..asked.ask.clone()
  };
  let own = chosen(&client.recall(brain, &own).await.unwrap());
  assert!(own.contains(&hidden), "{own:?}");
}

#[tokio::test]
async fn a_shared_recall_leaves_the_brain_read_as_it_was_and_marks_under_the_reader() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client, "agent-a").await;
  let reader = brain_of(client, "agent-b").await;
  let mut sold = memory("note", "The kiln is for sale.", &[], &[]);
  sold.release_condition = Some("the kiln is sold".to_owned());
  let row = added(client, brain, sold).await;

  let mut asked = turn(reader, None, "the kiln is sold", Some("s1"));
  // Written after the session opened, and handed all the same: the reader wrote none of it.
  asked.ask.session_opened_at = Some(1);
  let first = client.shared_recall(brain, &asked).await.unwrap();
  assert_eq!(chosen(&first), [row]);
  assert!(first.ending.is_empty());
  assert_eq!((first.unconsolidated_importance, first.consolidation_due), (0, false));
  let again = client.shared_recall(brain, &asked).await.unwrap();
  assert!(again.chosen.is_empty() && again.block.is_empty(), "{again:?}");
  let folded = client
    .fold(
      reader,
      &Fold {
        session_key: "s1".to_owned(),
      },
    )
    .await
    .unwrap();
  assert_eq!(folded.cleared_count, 1);
  assert_eq!(chosen(&client.shared_recall(brain, &asked).await.unwrap()), [row]);

  client.shared_recall(brain, &turn(reader, None, "zeppelin", None)).await.unwrap();
  let read = client.memory(brain, row).await.unwrap();
  assert_eq!((read.status, read.use_count), (MemoryStatus::Active, 0));
  assert!(client.misses(brain, &MissesQuery::default()).await.unwrap().items.is_empty());
  assert_eq!(
    refused(client.shared_recall(brain, &turn(reader + 100, None, "kiln", None)).await).0,
    404
  );
}
