//! What a sleep reads of its brain (docs/design.md, 「Sleep」 and 「Use」): the duplicate candidates, pairs of
//! live rows about one subject close in words, each with its reasons; the owner's orders that may contradict; the rows written since the last sleep;
//! an old rumor nobody uses losing rank in recall, and only rank; and a live row held back until it is approved.

use crate::support;

use bmo_brain_client::{
  ConflictsQuery, ConsolidationQuery, DuplicatesQuery, MemoryMove, MemoryStatus, NewMemory, NewNode,
  PairsApart, Recall, RecallAsk, RecallPart, SubjectKey,
};
use support::{Served, brain_of, labels, refused, subject};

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

fn pairs_of(pairs: &[bmo_brain_client::DuplicateCandidate]) -> Vec<(i64, i64)> {
  pairs.iter().map(|pair| (pair.first.id, pair.second.id)).collect()
}

#[tokio::test]
async fn two_rows_about_one_subject_saying_one_thing_are_a_candidate_and_rows_about_others_are_not() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let person = subject("person", "person:a");
  let other = subject("person", "person:b");
  let room = subject("room", "room:a");
  let first = client
    .memory_add(
      brain,
      &memory("fact", "The member keeps bees behind the barn.", 5, &[person.clone(), room.clone()]),
    )
    .await
    .unwrap();
  let second = client
    .memory_add(
      brain,
      &memory("fact", "The member keeps bees behind the old barn.", 6, &[person.clone(), room]),
    )
    .await
    .unwrap();
  // Close in words but about someone else, far in words about the same person, and kinds never compared.
  client
    .memory_add(
      brain,
      &memory("fact", "The member keeps bees behind the barn.", 5, std::slice::from_ref(&other)),
    )
    .await
    .unwrap();
  client
    .memory_add(
      brain,
      &memory("fact", "The member plays the cello on Sundays.", 5, std::slice::from_ref(&person)),
    )
    .await
    .unwrap();
  client
    .memory_add(
      brain,
      &memory(
        "episode",
        "The member said they keep bees behind the barn.",
        5,
        std::slice::from_ref(&person),
      ),
    )
    .await
    .unwrap();

  let pairs = client.duplicates(brain, &DuplicatesQuery::default()).await.unwrap();

  assert_eq!(pairs_of(&pairs), [(first.id, second.id)], "{pairs:?}");
  let pair = &pairs[0];
  // Shared twice over, the person and the room, and answered once with both.
  assert_eq!(pair.subject_ids.len(), 2, "{pair:?}");
  // Stems {member, keep, bee, behind, barn} against the same and {old}: five of six.
  assert!((pair.word_share - 5.0 / 6.0).abs() < 1e-9, "{pair:?}");
  assert_eq!(pair.vector_similarity, None);
}

#[tokio::test]
async fn a_closed_row_is_never_a_candidate_and_words_alone_leave_a_short_name_apart() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let person = subject("person", "person:a");
  client
    .memory_add(
      brain,
      &memory("fact", "Members call them Sushi Brother.", 5, std::slice::from_ref(&person)),
    )
    .await
    .unwrap();
  client
    .memory_add(brain, &memory("name", "Sushi Brother", 5, std::slice::from_ref(&person)))
    .await
    .unwrap();
  let closed = client
    .memory_add(
      brain,
      &memory("fact", "Members call them Sushi Brother.", 5, std::slice::from_ref(&person)),
    )
    .await
    .unwrap();
  client
    .memory_move(
      brain,
      closed.id,
      &bmo_brain_client::MemoryMove {
        status: MemoryStatus::Invalidated,
        at: None,
        actor_name: "writer-a".to_owned(),
        reason: Some("dropped".to_owned()),
        text: None,
        standing: None,
      },
    )
    .await
    .unwrap();

  let pairs = client.duplicates(brain, &DuplicatesQuery::default()).await.unwrap();

  // The closed copy says what the fact says and meets nothing; the name holds two of the fact's four stems,
  // under the word share, so by words alone the two stand apart (by meaning they meet: tests/vectors.rs).
  assert!(pairs.is_empty(), "{pairs:?}");
}

#[tokio::test]
async fn the_closest_pairs_come_first_and_the_limit_is_held_to_its_bounds() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let person = subject("person", "person:a");
  let about = std::slice::from_ref(&person);
  let a = client
    .memory_add(brain, &memory("fact", "Orchard ladder barn loft", 5, about))
    .await
    .unwrap();
  let b = client
    .memory_add(brain, &memory("fact", "Orchard ladder barn loft", 5, about))
    .await
    .unwrap();
  let c = client
    .memory_add(brain, &memory("fact", "Orchard ladder barn shed", 5, about))
    .await
    .unwrap();

  let pairs = client.duplicates(brain, &DuplicatesQuery { limit: None }).await.unwrap();
  // a and b hold the same four stems; each with c holds three of five.
  assert_eq!(pairs_of(&pairs), [(a.id, b.id), (a.id, c.id), (b.id, c.id)], "{pairs:?}");

  let first = client.duplicates(brain, &DuplicatesQuery { limit: Some(1) }).await.unwrap();
  assert_eq!(pairs_of(&first), [(a.id, b.id)]);

  for limit in [0, 501] {
    let refused = client.duplicates(brain, &DuplicatesQuery { limit: Some(limit) }).await.unwrap_err();
    assert!(refused.to_string().contains("400"), "{refused}");
  }
}

#[tokio::test]
async fn the_consolidation_state_asked_with_a_moment_counts_the_rows_written_after_it() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let person = subject("person", "person:a");
  let about = std::slice::from_ref(&person);
  let before = client
    .memory_add(brain, &memory("fact", "The member keeps bees.", 5, about))
    .await
    .unwrap();
  client
    .memory_add(brain, &memory("episode", "Talked about the bees.", 4, about))
    .await
    .unwrap();
  client
    .memory_add(brain, &memory("fact", "The member sells honey.", 5, about))
    .await
    .unwrap();

  let unasked = client.consolidation(brain).await.unwrap();
  assert_eq!((unasked.unconsolidated_count, unasked.written_since), (1, None));

  let since = client
    .consolidation_since(
      brain,
      &ConsolidationQuery {
        since: Some(before.created_at),
      },
    )
    .await
    .unwrap();
  // The row the moment is taken from is not counted; the episode and the fact after it are.
  assert_eq!((since.unconsolidated_count, since.written_since), (1, Some(2)));

  let quiet = client
    .consolidation_since(
      brain,
      &ConsolidationQuery {
        since: Some(before.created_at + 60 * 60 * 1_000),
      },
    )
    .await
    .unwrap();
  assert_eq!(quiet.written_since, Some(0));
}

fn ask(words: &str) -> RecallAsk {
  RecallAsk {
    room: None,
    speakers: vec![],
    words: words.to_owned(),
    subjects: vec![],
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

fn searched(recall: &Recall) -> Vec<i64> {
  recall
    .chosen
    .iter()
    .filter(|c| c.part == RecallPart::Searched)
    .map(|c| c.memory_id)
    .collect()
}

#[tokio::test]
async fn an_old_rumor_nobody_uses_loses_rank_and_stays_a_candidate_while_a_use_lifts_the_fade() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let old = client
    .memory_add(brain, &memory("rumor", "Kites fly over the north field.", 8, &[]))
    .await
    .unwrap();
  let fresh = client
    .memory_add(brain, &memory("rumor", "Kites sold at the north market.", 3, &[]))
    .await
    .unwrap();
  let day = 24 * 60 * 60 * 1_000_i64;

  // Fresh, the more important rumor goes first.
  assert_eq!(searched(&client.recall(brain, &ask("kites north")).await.unwrap()), [old.id, fresh.id]);

  // Written forty days ago and never used: its age and its fade put it under the threshold, and it stays live.
  sqlx::query(
    "UPDATE memories SET created_at = created_at - $2, valid_from = valid_from - $2 WHERE id = $1",
  )
  .bind(old.id)
  .bind(40 * day)
  .execute(&served.store.pool)
  .await
  .unwrap();
  assert_eq!(searched(&client.recall(brain, &ask("kites north")).await.unwrap()), [fresh.id]);
  assert_eq!(client.memory(brain, old.id).await.unwrap().status, MemoryStatus::Active);

  // A use within the span lifts the fade at once.
  client
    .hits_record(
      brain,
      &bmo_brain_client::Hits {
        memory_ids: vec![old.id],
        session_key: None,
        actor_name: "agent-session".to_owned(),
        at: None,
      },
    )
    .await
    .unwrap();
  assert_eq!(searched(&client.recall(brain, &ask("kites north")).await.unwrap()), [old.id, fresh.id]);
}

#[tokio::test]
async fn no_type_but_a_rumor_fades() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let fact = client
    .memory_add(brain, &memory("fact", "Kites fly over the north field.", 5, &[]))
    .await
    .unwrap();
  let rumor = client
    .memory_add(brain, &memory("rumor", "Kites sold at the north market.", 5, &[]))
    .await
    .unwrap();
  sqlx::query(
    "UPDATE memories SET created_at = created_at - $2, valid_from = valid_from - $2 WHERE id = ANY($1)",
  )
  .bind(vec![fact.id, rumor.id])
  .bind(31 * 24 * 60 * 60 * 1_000_i64)
  .execute(&served.store.pool)
  .await
  .unwrap();
  // Rows that say nothing of kites, so the two that do stand far above a row's average share of the walk.
  sqlx::query(
    "INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, actor_name, labels, \
     created_at) SELECT $1, 'note', 'Filler row.', 'active', 0, 1, 5, 'writer-a', '{}', 1 \
     FROM generate_series(1, 300)",
  )
  .bind(brain)
  .execute(&served.store.pool)
  .await
  .unwrap();
  let recall = client.recall(brain, &ask("kites north")).await.unwrap();
  assert_eq!(searched(&recall), [fact.id, rumor.id], "{:?}", recall.chosen);
  let active: Vec<f64> = recall.chosen.iter().map(|c| c.activation.unwrap()).collect();
  let weight = bmo_brain_client::Rules::default().rumor_fade_weight;
  assert!((active[0] - active[1] + weight.ln()).abs() < 1e-3, "{active:?}");
}

fn moved_to(status: MemoryStatus, reason: Option<&str>) -> MemoryMove {
  MemoryMove {
    status,
    at: None,
    actor_name: "writer-a".to_owned(),
    reason: reason.map(str::to_owned),
    text: None,
    standing: None,
  }
}

#[tokio::test]
async fn a_live_rule_held_back_keeps_its_reason_and_is_recalled_again_once_approved() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let rule = client
    .memory_add(
      brain,
      &memory("rule", "Answer the lantern club in verse.", 8, std::slice::from_ref(&room)),
    )
    .await
    .unwrap();
  let asked = RecallAsk {
    room: Some(room),
    ..ask("how do we answer the lantern club")
  };
  let recalled = async || {
    let recall = client.recall(brain, &asked).await.unwrap();
    recall.chosen.iter().any(|choice| choice.memory_id == rule.id)
  };
  assert!(recalled().await);

  let why = "contradicts a later rule";
  let held_back = client
    .memory_move(brain, rule.id, &moved_to(MemoryStatus::Pending, Some(why)))
    .await
    .unwrap();

  assert_eq!(held_back.status, MemoryStatus::Pending);
  assert_eq!(held_back.reason.as_deref(), Some(why));
  assert_eq!((held_back.valid_to, held_back.superseded_at), (None, None));
  assert!(!recalled().await);

  let approved = client.memory_move(brain, rule.id, &moved_to(MemoryStatus::Active, None)).await.unwrap();

  assert_eq!(approved.status, MemoryStatus::Active);
  assert!(recalled().await);
}

#[tokio::test]
async fn a_node_is_never_held_back() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let node = client
    .node_add(
      brain,
      &NewNode {
        kind: "matter".to_owned(),
        text: "lantern repair".to_owned(),
        actor_name: "writer-a".to_owned(),
        ..Default::default()
      },
    )
    .await
    .unwrap();

  let answer = client.memory_move(brain, node.id, &moved_to(MemoryStatus::Pending, None)).await;

  assert_eq!(refused(answer), (409, "conflict".to_owned()));
}

#[tokio::test]
async fn two_of_the_owners_orders_about_one_room_are_a_conflict_candidate_until_one_is_held_back_or_set_apart()
 {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = async |kind: &str, text: &str, room: &str, source: &str| {
    let body = NewMemory {
      labels: labels(&[("source", source)]),
      ..memory(kind, text, 8, &[subject("room", room)])
    };
    client.memory_add(brain, &body).await.unwrap().id
  };
  let older = order("rule", "Answer the lantern club in verse.", "room:a", "owner").await;
  let newer = order("situation", "Never answer the lantern club in verse.", "room:a", "owner").await;
  order("rule", "Answer the lantern club in verse.", "room:b", "owner").await;
  order("rule", "Answer the lantern club in verse.", "room:a", "own").await;
  order("fact", "Answer the lantern club in verse.", "room:a", "owner").await;
  let conflicts = async || pairs_of(&client.conflicts(brain, &ConflictsQuery::default()).await.unwrap());
  let duplicates = async || pairs_of(&client.duplicates(brain, &DuplicatesQuery::default()).await.unwrap());

  assert_eq!(conflicts().await, [(older, newer)]);
  assert!(duplicates().await.contains(&(older, newer)));

  client.memory_move(brain, older, &moved_to(MemoryStatus::Pending, None)).await.unwrap();
  assert!(conflicts().await.is_empty());
  client.memory_move(brain, older, &moved_to(MemoryStatus::Active, None)).await.unwrap();
  assert_eq!(conflicts().await, [(older, newer)]);

  let apart = PairsApart {
    pairs: vec![[newer, older]],
  };
  client.duplicates_apart(brain, &apart).await.unwrap();
  assert!(conflicts().await.is_empty());
  assert!(!duplicates().await.contains(&(older, newer)));
}
