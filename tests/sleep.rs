//! What a sleep reads of its brain (docs/design.md, 「Sleep」 and 「Use」): the duplicate candidates, pairs of
//! live rows about one subject close in words, each with its reasons; the owner's orders that may contradict; the rows written since the last sleep;
//! an old rumor nobody uses losing rank in recall, and only rank; and a live row held back until it is approved.

use crate::support;

use bmo_brain_client::{
  BrainClient, ConflictCandidate, ConflictsQuery, ConsolidationQuery, Declaration, DeclaredMemory,
  DuplicatesQuery, ExportQuery, Learning, MemoriesQuery, Memory, MemoryFix, MemoryMerge, MemoryMove,
  MemoryStatus, MemoryVersion, NewLayer, NewMemory, NewNode, NodeLinking, Order, OrderVerdict, PairsApart,
  Recall, RecallAsk, RecallPart, Relation, Restoration, Schedule, ScheduleAction, ScheduleChange,
  SubjectKey,
};
use sqlx::{Connection, PgConnection};
use support::{Account, Served, TOKEN, brain_for, brain_of, console, labels, locked_out, refused, subject};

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
  assert_eq!(held_back.pending_by.as_deref(), Some("writer-a"));
  assert_eq!((held_back.valid_to, held_back.superseded_at), (None, None));
  assert!(!recalled().await);

  let approval = moved_to(MemoryStatus::Active, None);
  let approved = console(&served).memory_move(brain, rule.id, &approval).await.unwrap();

  assert_eq!((approved.status, approved.pending_by), (MemoryStatus::Active, None));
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

/// An order of the owner's about `room:a`, given at the moment named.
fn owners(text: &str, at: i64) -> NewMemory {
  NewMemory {
    labels: labels(&[("source", "owner")]),
    valid_from: Some(at),
    ..memory("rule", text, 8, &[subject("room", "room:a")])
  }
}

/// A wording of an order from the moment named.
fn worded(text: &str, at: i64) -> MemoryVersion {
  MemoryVersion {
    text: Some(text.to_owned()),
    valid_from: Some(at),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

async fn conflicts(client: &BrainClient, brain: i64) -> Vec<ConflictCandidate> {
  client.conflicts(brain, &ConflictsQuery::default()).await.unwrap()
}

/// The live pairs settled so.
async fn listed(client: &BrainClient, brain: i64, verdict: OrderVerdict) -> Vec<(i64, i64)> {
  let query = ConflictsQuery {
    verdict: Some(verdict),
    ..Default::default()
  };
  let pairs = client.conflicts(brain, &query).await.unwrap();
  pairs.iter().map(|pair| (pair.first.memory.id, pair.second.memory.id)).collect()
}

async fn conflict_ids(client: &BrainClient, brain: i64) -> Vec<(i64, i64)> {
  let pairs = conflicts(client, brain).await;
  pairs.iter().map(|pair| (pair.first.memory.id, pair.second.memory.id)).collect()
}

fn wordings(order: &Order) -> Vec<(i64, &str)> {
  order.wordings.iter().map(|wording| (wording.at, wording.text.as_str())).collect()
}

/// The status the settling of one pair is answered with, and how many pairs it recorded.
async fn settled(served: &Served, brain: i64, pair: [i64; 2], verdict: &str) -> (u16, Option<i64>) {
  let answer = reqwest::Client::new()
    .post(format!("{}/brains/{brain}/conflicts/settled", served.base))
    .bearer_auth(TOKEN)
    .json(&serde_json::json!({ "pairs": [pair], "verdict": verdict }))
    .send()
    .await
    .unwrap();
  let status = answer.status().as_u16();
  let body: serde_json::Value = answer.json().await.unwrap();
  (status, body["recordedCount"].as_i64())
}

const VERSE: &str = "Answer the lantern club in verse.";
const NEVER: &str = "Never answer the lantern club in verse.";

#[tokio::test]
async fn two_of_the_owners_orders_about_one_room_are_a_conflict_candidate_while_neither_is_held_back() {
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
  let older = order("rule", VERSE, "room:a", "owner").await;
  let newer = order("situation", NEVER, "room:a", "owner").await;
  order("rule", VERSE, "room:b", "owner").await;
  order("rule", VERSE, "room:a", "own").await;
  order("fact", VERSE, "room:a", "owner").await;

  assert_eq!(conflict_ids(client, brain).await, [(older, newer)]);

  let held_back = moved_to(MemoryStatus::Pending, Some(WHY));
  client.memory_move(brain, older, &held_back).await.unwrap();
  assert!(conflict_ids(client, brain).await.is_empty());
  let approval = moved_to(MemoryStatus::Active, None);
  console(&served).memory_move(brain, older, &approval).await.unwrap();
  assert_eq!(conflict_ids(client, brain).await, [(older, newer)]);
}

#[tokio::test]
async fn an_order_worded_anew_or_merged_still_stands_where_it_was_first_given() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = client.memory_add(brain, &owners(VERSE, 1_000)).await.unwrap();
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap();
  let reworded = "Answer the lantern club in good verse.";
  let good = client.memory_version(brain, verse.id, &worded(reworded, 3_000)).await.unwrap();
  // A version that changes no word is no wording.
  let weighed = MemoryVersion {
    text: None,
    importance: Some(9),
    ..worded("", 4_000)
  };
  let weighed = client.memory_version(brain, good.id, &weighed).await.unwrap();

  let pairs = conflicts(client, brain).await;
  assert_eq!(conflict_ids(client, brain).await, [(weighed.id, never.id)]);
  assert_eq!((pairs[0].first.given_at, pairs[0].second.given_at), (1_000, 2_000));
  assert_eq!(wordings(&pairs[0].first), [(1_000, VERSE), (3_000, reworded)]);

  // Merged with an order given later, it keeps the moment of the one given first.
  let later = client.memory_add(brain, &owners("Rhyme for the lantern club.", 5_000)).await.unwrap();
  let merge = MemoryMerge {
    memory_ids: vec![weighed.id, later.id],
    kind: "rule".to_owned(),
    text: "Answer the lantern club in rhymed verse.".to_owned(),
    labels: Some(labels(&[("source", "owner")])),
    valid_from: Some(6_000),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let merged = client.memory_merge(brain, &merge).await.unwrap();
  let pairs = conflicts(client, brain).await;
  assert_eq!(conflict_ids(client, brain).await, [(merged.id, never.id)]);
  assert_eq!(pairs[0].first.given_at, 1_000);
  let at: Vec<i64> = pairs[0].first.wordings.iter().map(|wording| wording.at).collect();
  assert_eq!(at, [1_000, 3_000, 5_000, 6_000]);

  // The same is read beside an order as it is learned.
  let learning = serde_json::from_value(serde_json::json!({
    "type": "rule", "text": "Leave the lantern club unanswered.", "source": "owner", "actorName": "writer-a",
    "subjects": [{ "type": "room", "key": "room:a" }],
  }))
  .unwrap();
  let related = client.learn(brain, &learning).await.unwrap().related_orders;
  let given: Vec<_> = related.iter().map(|order| (order.memory.id, order.given_at)).collect();
  assert!(given.contains(&(merged.id, 1_000)) && given.contains(&(never.id, 2_000)), "{given:?}");
}

#[tokio::test]
async fn an_order_is_dated_by_no_wording_it_never_had() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let slip = client
    .memory_add(brain, &owners("Answer the lantern club in prose.", 2_000))
    .await
    .unwrap();
  let meant = MemoryMove {
    text: Some(VERSE.to_owned()),
    ..moved_to(MemoryStatus::Retracted, None)
  };
  let verse = client.memory_move(brain, slip.id, &meant).await.unwrap().superseded_by.unwrap();
  let never = client.memory_add(brain, &owners(NEVER, 1_500)).await.unwrap();
  // What held before the order and against it is written behind it, in its lineage.
  let before = serde_json::from_value(serde_json::json!({
    "type": "rule", "text": "Leave the lantern club unanswered.", "source": "owner", "actorName": "writer-a",
    "replaces": [verse], "validFrom": 1_000,
  }))
  .unwrap();
  let before = client.learn(brain, &before).await.unwrap().written.unwrap();
  assert_eq!(before.superseded_by, Some(verse));

  let pairs = conflicts(client, brain).await;

  assert_eq!(conflict_ids(client, brain).await, [(never.id, verse)]);
  assert_eq!(wordings(&pairs[0].second), [(2_000, VERSE)]);
}

#[tokio::test]
async fn an_order_is_dated_by_no_fact_merged_into_it_and_shows_a_wording_dated_back() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let fact = NewMemory {
    kind: "fact".to_owned(),
    ..owners("The lantern club reads verse.", 500)
  };
  let fact = client.memory_add(brain, &fact).await.unwrap().id;
  let verse = client.memory_add(brain, &owners(VERSE, 3_000)).await.unwrap().id;
  let merge = MemoryMerge {
    memory_ids: vec![fact, verse],
    kind: "rule".to_owned(),
    text: "Answer the lantern club, which reads verse, in verse.".to_owned(),
    labels: Some(labels(&[("source", "owner")])),
    valid_from: Some(4_000),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let merged = client.memory_merge(brain, &merge).await.unwrap().id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;

  let pairs = conflicts(client, brain).await;
  assert_eq!(conflict_ids(client, brain).await, [(never, merged)]);
  assert_eq!(pairs[0].second.given_at, 3_000);

  let back = "Answer the lantern club in good verse.";
  let back = client.memory_version(brain, merged, &worded(back, 1_000)).await.unwrap();
  let pairs = conflicts(client, brain).await;
  let order = &pairs[0].first;
  assert_eq!((order.memory.id, order.given_at), (back.id, 1_000));
  let written = |place: usize| order.wordings[place].written_at;
  assert_eq!(written(0), back.created_at);
  assert!(written(0) > order.given_at, "{:?}", order.wordings);
}

#[tokio::test]
async fn an_order_shows_its_first_wording_and_the_newest_nine() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  client.memory_add(brain, &owners(NEVER, 50)).await.unwrap();
  let mut order = client.memory_add(brain, &owners(VERSE, 100)).await.unwrap().id;
  for turn in 1..=11 {
    let text = format!("Answer the lantern club in verse {turn}0.");
    order = client.memory_version(brain, order, &worded(&text, 100 + turn)).await.unwrap().id;
  }

  let pairs = conflicts(client, brain).await;

  let at: Vec<i64> = pairs[0].second.wordings.iter().map(|wording| wording.at).collect();
  assert_eq!(at, [100, 103, 104, 105, 106, 107, 108, 109, 110, 111]);
  assert_eq!(pairs[0].second.given_at, 100);
}

#[tokio::test]
async fn a_pair_of_orders_is_settled_by_a_verdict_of_its_own_until_either_changes() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let duplicates = async || pairs_of(&client.duplicates(brain, &DuplicatesQuery::default()).await.unwrap());
  let verse = client.memory_add(brain, &owners(VERSE, 1_000)).await.unwrap().id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;

  // That two orders are no duplicates says nothing of whether they contradict each other.
  let apart = PairsApart {
    pairs: vec![[never, verse]],
  };
  client.duplicates_apart(brain, &apart).await.unwrap();
  assert!(!duplicates().await.contains(&(verse, never)));
  assert_eq!(conflict_ids(client, brain).await, [(verse, never)]);

  assert_eq!(settled(&served, brain, [never, verse], "apart").await, (400, None));
  // Two orders both followed are not settled as told, nor is any pair named beside them.
  assert_eq!(settled(&served, brain, [never, verse], "told").await, (409, None));
  assert_eq!(conflict_ids(client, brain).await, [(verse, never)]);
  assert_eq!(settled(&served, brain, [never, verse], "together").await, (200, Some(1)));
  assert!(conflict_ids(client, brain).await.is_empty());
  assert_eq!(listed(client, brain, OrderVerdict::Together).await, [(verse, never)]);
  assert!(listed(client, brain, OrderVerdict::Told).await.is_empty());

  // Worded anew, the order of the lower id has the higher one, and the pair is judged again.
  let good = worded("Answer the lantern club in good verse.", 3_000);
  let good = client.memory_version(brain, verse, &good).await.unwrap().id;
  assert_eq!(conflict_ids(client, brain).await, [(good, never)]);

  let alike = duplicates().await;
  assert!(alike.contains(&(never, good)), "{alike:?}");
  assert_eq!(settled(&served, brain, [good, never], "together").await, (200, Some(1)));
  assert!(conflict_ids(client, brain).await.is_empty());
  assert_eq!(duplicates().await, alike);
}

#[tokio::test]
async fn an_order_whose_fix_is_lifted_is_judged_again_where_its_owner_was_told() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let fixed = NewMemory {
    fixed: Some(true),
    ..owners(VERSE, 1_000)
  };
  let fixed = client.memory_add(brain, &fixed).await.unwrap().id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
  let prose = client
    .memory_add(brain, &owners("The lantern club likes prose.", 3_000))
    .await
    .unwrap()
    .id;
  settled(&served, brain, [fixed, never], "told").await;
  settled(&served, brain, [fixed, prose], "together").await;
  settled(&served, brain, [never, prose], "together").await;
  assert!(conflict_ids(client, brain).await.is_empty());
  // Both are followed still, so the pair is read among those told of.
  assert_eq!(listed(client, brain, OrderVerdict::Told).await, [(fixed, never)]);

  console(&served).memory_unfix(brain, fixed).await.unwrap();

  assert_eq!(conflict_ids(client, brain).await, [(fixed, never)]);
  assert!(listed(client, brain, OrderVerdict::Told).await.is_empty());
}

#[tokio::test]
async fn an_order_approved_after_its_owner_was_told_comes_back_with_the_order_it_contradicts() {
  let served = Served::new().await;
  let client = &served.client;
  let approval = moved_to(MemoryStatus::Active, None);
  // The older order as the owner gave it, and one no reading of their orders would pair by itself.
  for (agent, source, changed) in
    [("agent-a", "owner", false), ("agent-b", "own", false), ("agent-c", "own", true)]
  {
    let brain = brain_for(client, agent).await;
    let verse = NewMemory {
      labels: labels(&[("source", source)]),
      ..owners(VERSE, 1_000)
    };
    let mut older = held_order(client, brain, verse).await.id;
    let mut newer = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
    assert_eq!(settled(&served, brain, [older, newer], "told").await, (200, Some(1)));

    // Either order is worded anew while the older is held back, and the older closed and restored.
    if changed {
      let good = worded("Answer the lantern club in good verse.", 3_000);
      older = client.memory_version(brain, older, &good).await.unwrap().id;
      let not = worded("Do not answer the lantern club in verse.", 4_000);
      newer = client.memory_version(brain, newer, &not).await.unwrap().id;
      client
        .memory_move(brain, older, &moved_to(MemoryStatus::Invalidated, None))
        .await
        .unwrap();
      let restoration = Restoration {
        actor_name: "writer-a".to_owned(),
        text: None,
        labels: None,
        standing: None,
      };
      older = client.memory_restore(brain, older, &restoration).await.unwrap().id;
    }
    assert!(conflicts(client, brain).await.is_empty(), "{agent}");

    console(&served).memory_move(brain, older, &approval).await.unwrap();

    let pairs = conflicts(client, brain).await;
    assert_eq!(conflict_ids(client, brain).await, [(older, newer)], "{agent}");
    assert!(pairs[0].reopened && pairs[0].subject_ids.len() == 1, "{:?}", pairs[0]);
    assert_eq!(settled(&served, brain, [older, newer], "told").await, (409, None));

    // The owner keeps both, and it is asked of them no more.
    assert_eq!(settled(&served, brain, [older, newer], "together").await, (200, Some(1)));
    assert!(conflicts(client, brain).await.is_empty(), "{agent}");
  }
}

#[tokio::test]
async fn a_reopened_pair_stands_before_the_closer_ones_and_follows_an_order_merged_away() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = held_order(client, brain, owners(VERSE, 1_000)).await.id;
  let quiet = client.memory_add(brain, &owners("Stay quiet at noon.", 2_000)).await.unwrap().id;
  let noon = client.memory_add(brain, &owners("Say nothing at noon.", 3_000)).await.unwrap().id;
  let never = client.memory_add(brain, &owners(NEVER, 4_000)).await.unwrap().id;
  assert_eq!(settled(&served, brain, [verse, quiet], "told").await, (200, Some(1)));
  // The merge gives no source, so no reading of the owner's orders would find the merged row.
  let merge = MemoryMerge {
    memory_ids: vec![quiet, noon],
    kind: "rule".to_owned(),
    text: "Stay quiet from noon.".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let merged = client.memory_merge(brain, &merge).await.unwrap().id;
  let approval = moved_to(MemoryStatus::Active, None);
  console(&served).memory_move(brain, verse, &approval).await.unwrap();

  let pairs = conflicts(client, brain).await;

  assert_eq!(conflict_ids(client, brain).await, [(verse, merged), (verse, never)]);
  assert_eq!(pairs.iter().map(|pair| pair.reopened).collect::<Vec<_>>(), [true, false]);
  assert!(pairs[0].word_share < pairs[1].word_share, "{pairs:?}");
}

#[tokio::test]
async fn an_order_a_brain_file_words_anew_while_held_back_comes_back_once_approved() {
  let served = Served::new().await;
  let client = &served.client;
  let keyed_order = |text: &str| NewMemory {
    key: Some("rules:verse".to_owned()),
    labels: labels(&[("source", "own")]),
    ..owners(text, 1_000)
  };
  let source = brain_for(client, "agent-b").await;
  client
    .memory_add(source, &keyed_order("Answer the lantern club in rhyme."))
    .await
    .unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let brain = brain_of(client).await;
  let verse = held_order(client, brain, keyed_order(VERSE)).await.id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
  assert_eq!(settled(&served, brain, [verse, never], "told").await, (200, Some(1)));

  client.inject(brain, file).await.unwrap();
  let taken = keyed(client, brain).await.id;
  let approval = moved_to(MemoryStatus::Active, None);
  console(&served).memory_move(brain, taken, &approval).await.unwrap();

  let pairs = conflicts(client, brain).await;
  assert_eq!(pairs.len(), 1, "{pairs:?}");
  assert_eq!((pairs[0].first.memory.id, pairs[0].second.memory.id), (taken, never));
  assert!(pairs[0].reopened);
}

/// An order about `room:a` learned in the place of these, and the row it was written as.
async fn learned_over(client: &BrainClient, brain: i64, text: &str, source: &str, replaces: &[i64]) -> i64 {
  let body: Learning = serde_json::from_value(serde_json::json!({
    "type": "rule",
    "text": text,
    "subjects": [{ "type": "room", "key": "room:a" }],
    "source": source,
    "replaces": replaces,
    "actorName": "writer-a",
  }))
  .unwrap();
  let learned = client.learn(brain, &body).await.unwrap();
  assert_eq!(learned.invalidated_ids, replaces);
  learned.written.unwrap().id
}

/// Asserts that this pair alone waits to be judged, as one its owner was told of before.
async fn reopened_alone(client: &BrainClient, brain: i64, pair: (i64, i64)) {
  let pairs = conflicts(client, brain).await;
  let found: Vec<_> = pairs
    .iter()
    .map(|found| (found.first.memory.id, found.second.memory.id, found.reopened))
    .collect();
  assert_eq!(found, [(pair.0, pair.1, true)]);
}

const NOT: &str = "Do not answer the lantern club in verse.";

fn from_agent(order: NewMemory) -> NewMemory {
  NewMemory {
    labels: labels(&[("source", "own")]),
    ..order
  }
}

#[tokio::test]
async fn an_order_learned_in_the_place_of_one_told_of_takes_its_pairs_on() {
  let served = Served::new().await;
  let client = &served.client;
  let approval = moved_to(MemoryStatus::Active, None);

  // The order beside the one held back is replaced, whoever the new one comes from.
  for (agent, source) in [("agent-a", "owner"), ("agent-b", "own")] {
    let brain = brain_for(client, agent).await;
    let verse = held_order(client, brain, from_agent(owners(VERSE, 1_000))).await.id;
    let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
    assert_eq!(settled(&served, brain, [verse, never], "told").await, (200, Some(1)));
    let not = learned_over(client, brain, NOT, source, &[never]).await;
    assert!(conflicts(client, brain).await.is_empty(), "{source}");
    console(&served).memory_move(brain, verse, &approval).await.unwrap();
    reopened_alone(client, brain, (verse, not)).await;
  }

  // The order held back is itself learned anew.
  let brain = brain_for(client, "agent-c").await;
  let verse = held_order(client, brain, owners(VERSE, 1_000)).await.id;
  let never = client.memory_add(brain, &from_agent(owners(NEVER, 2_000))).await.unwrap().id;
  assert_eq!(settled(&served, brain, [verse, never], "told").await, (200, Some(1)));
  let good = learned_over(client, brain, "Answer the lantern club in good verse.", "own", &[verse]).await;
  reopened_alone(client, brain, (never, good)).await;

  // Two orders told of with the same one are replaced by one.
  let brain = brain_for(client, "agent-d").await;
  let verse = held_order(client, brain, owners(VERSE, 1_000)).await.id;
  let never = client.memory_add(brain, &from_agent(owners(NEVER, 2_000))).await.unwrap().id;
  let prose = from_agent(owners("Answer the lantern club in prose.", 3_000));
  let prose = client.memory_add(brain, &prose).await.unwrap().id;
  for other in [never, prose] {
    assert_eq!(settled(&served, brain, [verse, other], "told").await, (200, Some(1)));
  }
  let not = learned_over(client, brain, NOT, "own", &[never, prose]).await;
  console(&served).memory_move(brain, verse, &approval).await.unwrap();
  reopened_alone(client, brain, (verse, not)).await;

  // The order beside a fixed one is replaced, and both are followed at once.
  let brain = brain_for(client, "agent-e").await;
  let fixed = NewMemory {
    fixed: Some(true),
    ..owners(VERSE, 1_000)
  };
  let fixed = client.memory_add(brain, &fixed).await.unwrap().id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
  assert_eq!(settled(&served, brain, [fixed, never], "told").await, (200, Some(1)));
  let not = learned_over(client, brain, NOT, "own", &[never]).await;
  reopened_alone(client, brain, (fixed, not)).await;
}

#[tokio::test]
async fn a_pair_is_told_only_while_both_its_orders_are_live() {
  let served = Served::new().await;
  let client = &served.client;
  for (agent, by_version) in [("agent-a", true), ("agent-b", false)] {
    let brain = brain_for(client, agent).await;
    let verse = held_order(client, brain, from_agent(owners(VERSE, 1_000))).await.id;
    let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
    let not = if by_version {
      client.memory_version(brain, never, &worded(NOT, 3_000)).await.unwrap().id
    } else {
      learned_over(client, brain, NOT, "own", &[never]).await
    };

    assert_eq!(settled(&served, brain, [verse, never], "told").await, (409, None), "{agent}");
    assert_eq!(settled(&served, brain, [verse, not], "told").await, (200, Some(1)), "{agent}");

    let approval = moved_to(MemoryStatus::Active, None);
    console(&served).memory_move(brain, verse, &approval).await.unwrap();
    reopened_alone(client, brain, (verse, not)).await;
  }
}

#[tokio::test]
async fn both_orders_of_a_pair_told_of_are_worded_anew_at_once_and_stay_a_pair() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = held_order(client, brain, from_agent(owners(VERSE, 1_000))).await.id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
  assert_eq!(settled(&served, brain, [verse, never], "told").await, (200, Some(1)));
  let mut holding = PgConnection::connect(&served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; LOCK TABLE order_verdicts IN SHARE MODE")
    .execute(&mut holding)
    .await
    .unwrap();

  let (good, not) = (worded("Answer the lantern club in good verse.", 3_000), worded(NOT, 4_000));
  // Neither goes on before both wait, so each holds what it locked first.
  let released = async {
    locked_out(&mut watching, 2).await;
    sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
  };
  let (good, not, ()) = tokio::join!(
    client.memory_version(brain, verse, &good),
    client.memory_version(brain, never, &not),
    released,
  );

  let (good, not) = (good.unwrap().id, not.unwrap().id);
  let approval = moved_to(MemoryStatus::Active, None);
  console(&served).memory_move(brain, good, &approval).await.unwrap();
  reopened_alone(client, brain, (good, not)).await;
}

#[tokio::test]
async fn a_paused_order_and_the_other_of_a_pair_told_of_worded_anew_at_once_stay_a_pair() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = held_order(client, brain, from_agent(owners(VERSE, 1_000))).await.id;
  let never = NewMemory {
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..owners(NEVER, 2_000)
  };
  let never = client.memory_add(brain, &never).await.unwrap().id;
  assert_eq!(settled(&served, brain, [verse, never], "told").await, (200, Some(1)));
  let mut holding = PgConnection::connect(&served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; LOCK TABLE order_verdicts IN SHARE MODE")
    .execute(&mut holding)
    .await
    .unwrap();

  let good = worded("Answer the lantern club in good verse.", 3_000);
  let pause = ScheduleChange {
    action: ScheduleAction::Pause,
    actor_name: "writer-a".to_owned(),
    turn: None,
    to: None,
    until: None,
  };
  let released = async {
    locked_out(&mut watching, 2).await;
    sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
  };
  let (good, paused, ()) = tokio::join!(
    client.memory_version(brain, verse, &good),
    client.schedule_change(brain, never, &pause),
    released,
  );

  let (good, paused) = (good.unwrap().id, paused.unwrap().memory_id);
  assert_ne!(paused, never);
  let approval = moved_to(MemoryStatus::Active, None);
  console(&served).memory_move(brain, good, &approval).await.unwrap();
  reopened_alone(client, brain, (good, paused)).await;
}

#[tokio::test]
async fn a_verdict_waits_for_its_brain_before_it_locks_an_order() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = held_order(client, brain, owners(VERSE, 1_000)).await.id;
  let never = client.memory_add(brain, &owners(NEVER, 2_000)).await.unwrap().id;
  let mut holding = PgConnection::connect(&served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; SELECT id FROM brains FOR UPDATE")
    .execute(&mut holding)
    .await
    .unwrap();

  let released = async {
    locked_out(&mut watching, 1).await;
    sqlx::raw_sql("SELECT id FROM memories FOR UPDATE NOWAIT; COMMIT")
      .execute(&mut holding)
      .await
      .unwrap();
  };
  let (answer, ()) = tokio::join!(settled(&served, brain, [verse, never], "told"), released);

  assert_eq!(answer, (200, Some(1)));
}

const WHY: &str = "contradicts a later rule";

/// A live order held back by `writer-a` for `WHY`.
async fn held_order(client: &BrainClient, brain: i64, order: NewMemory) -> Memory {
  let order = client.memory_add(brain, &order).await.unwrap();
  let held_back = moved_to(MemoryStatus::Pending, Some(WHY));
  client.memory_move(brain, order.id, &held_back).await.unwrap()
}

/// Where a row stands, who held it back and why.
fn hold_of(row: &Memory) -> (MemoryStatus, Option<&str>, Option<&str>) {
  (row.status, row.pending_by.as_deref(), row.reason.as_deref())
}

const HELD: (MemoryStatus, Option<&str>, Option<&str>) =
  (MemoryStatus::Pending, Some("writer-a"), Some(WHY));

fn verse_rule() -> NewMemory {
  memory("rule", "Answer the lantern club in verse.", 8, &[])
}

/// The live row of the key `rules:verse`.
async fn keyed(client: &BrainClient, brain: i64) -> Memory {
  let query = MemoriesQuery {
    key: Some("rules:verse".to_owned()),
    status: Some("active,pending".to_owned()),
    record: Some(false),
    ..Default::default()
  };
  client.memories(brain, &query).await.unwrap().items.remove(0)
}

#[tokio::test]
async fn an_order_is_held_back_only_with_a_reason_and_nothing_but_an_order_is() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let rule = client.memory_add(brain, &verse_rule()).await.unwrap();

  for reason in [None, Some("  ")] {
    let answer = client.memory_move(brain, rule.id, &moved_to(MemoryStatus::Pending, reason)).await;
    assert_eq!(refused(answer), (400, "bad-request".to_owned()), "{reason:?}");
  }

  for kind in ["persona", "episode", "fact"] {
    let row = client
      .memory_add(brain, &memory(kind, "The lantern club meets.", 5, &[]))
      .await
      .unwrap();
    let answer = client.memory_move(brain, row.id, &moved_to(MemoryStatus::Pending, Some(WHY))).await;
    assert_eq!(refused(answer), (409, "conflict".to_owned()), "{kind}");
    assert_eq!(client.memory(brain, row.id).await.unwrap().status, MemoryStatus::Active);
  }
}

#[tokio::test]
async fn a_fixed_order_and_a_holders_order_are_never_held_back() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let fixed = NewMemory {
    fixed: Some(true),
    ..verse_rule()
  };
  let fixed = client.memory_add(brain, &fixed).await.unwrap();
  let declared: DeclaredMemory = serde_json::from_value(serde_json::json!({
    "key": "verse", "type": "rule", "text": "Answer the lantern club in verse.",
  }))
  .unwrap();
  client
    .declare(&Declaration {
      within: None,
      held_by: "holder-a".to_owned(),
      memories: vec![declared],
    })
    .await
    .unwrap();
  let held = MemoriesQuery {
    held: Some(true),
    ..Default::default()
  };
  let held = client.memories(brain, &held).await.unwrap().items.remove(0);

  for (row, why) in [(fixed.id, "is fixed"), (held.id, "is held by")] {
    let refusal = client
      .memory_move(brain, row, &moved_to(MemoryStatus::Pending, Some(WHY)))
      .await
      .unwrap_err()
      .to_string();
    assert!(refusal.contains("409") && refusal.contains(why), "{refusal}");
    assert_eq!(client.memory(brain, row).await.unwrap().status, MemoryStatus::Active);
  }
}

#[tokio::test]
async fn a_held_back_order_keeps_who_held_it_and_why_through_a_version_a_close_and_a_restoration() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = held_order(client, brain, verse_rule()).await;

  let reworded = MemoryVersion {
    text: Some("Answer the lantern club in rhyme.".to_owned()),
    actor_name: "writer-b".to_owned(),
    ..Default::default()
  };
  let reworded = client.memory_version(brain, order.id, &reworded).await.unwrap();
  assert_eq!(hold_of(&reworded), HELD);

  let closed = client
    .memory_move(brain, reworded.id, &moved_to(MemoryStatus::Invalidated, None))
    .await
    .unwrap();
  assert_eq!(hold_of(&closed), (MemoryStatus::Invalidated, Some("writer-a"), Some(WHY)));

  let restoration = Restoration {
    actor_name: "writer-b".to_owned(),
    text: None,
    labels: None,
    standing: None,
  };
  let restored = client.memory_restore(brain, closed.id, &restoration).await.unwrap();
  assert_eq!(hold_of(&restored), HELD);

  // A retraction with the words meant instead closes the row and leaves those words held back.
  let meant = MemoryMove {
    text: Some("Answer the lantern club in prose.".to_owned()),
    ..moved_to(MemoryStatus::Retracted, None)
  };
  let retracted = client.memory_move(brain, restored.id, &meant).await.unwrap();
  assert_eq!(hold_of(&retracted), (MemoryStatus::Retracted, Some("writer-a"), Some(WHY)));
  let instead = client.memory(brain, retracted.superseded_by.unwrap()).await.unwrap();
  assert_eq!(hold_of(&instead), HELD);
}

#[tokio::test]
async fn a_held_back_order_takes_no_fix_no_other_type_and_no_strengthening_by_its_owner() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = held_order(client, brain, owners(VERSE, 1_000)).await.id;
  let learning = |source: &str, more: serde_json::Value| {
    let mut body = serde_json::json!({
      "type": "rule", "text": "Answer the lantern club in good verse.", "source": source,
      "actorName": "writer-a", "strengthens": order,
    });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    serde_json::from_value(body).unwrap()
  };
  let nothing = serde_json::json!({});

  let fix = MemoryFix {
    actor_name: "writer-a".to_owned(),
    standing: None,
  };
  let fact = MemoryVersion {
    kind: Some("fact".to_owned()),
    ..worded(VERSE, 2_000)
  };
  let fixing = learning("inferred", serde_json::json!({ "fixed": true }));
  let refusals = [
    client.memory_fix(brain, order, &fix).await.unwrap_err().to_string(),
    client.memory_version(brain, order, &fact).await.unwrap_err().to_string(),
    client.learn(brain, &fixing).await.unwrap_err().to_string(),
    client.learn(brain, &learning("owner", nothing.clone())).await.unwrap_err().to_string(),
    // Dated before the held order, the owner's word would be written behind it.
    client
      .learn(brain, &learning("owner", serde_json::json!({ "validFrom": 500 })))
      .await
      .unwrap_err()
      .to_string(),
  ];
  for refusal in &refusals {
    assert!(refusal.contains("409") && refusal.contains("is held back"), "{refusal}");
  }
  assert!(refusals[3].contains("replaces"), "{}", refusals[3]);
  let row = client.memory(brain, order).await.unwrap();
  assert_eq!((hold_of(&row), row.fixed, row.superseded_by), (HELD, false, None));

  // What the agent concluded itself words it anew, held back still.
  let written = client.learn(brain, &learning("inferred", nothing)).await.unwrap().written.unwrap();
  assert_eq!(hold_of(&written), HELD);
}

#[tokio::test]
async fn a_held_back_order_is_approved_by_the_consoles_caller_alone() {
  let account = Account::new().await;
  let served = Served::keyed(&account.address).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let editor = format!("editor brain/brain:{brain}");
  account.knows("key-a", "unit-a", &[&editor]);
  account.knows("key-web", "web", &[&editor, "viewer brain/console:bundle"]);
  let approval = moved_to(MemoryStatus::Active, None);
  let order = held_order(client, brain, verse_rule()).await;

  for caller in [client, &served.with_token("key-a")] {
    let answer = caller.memory_move(brain, order.id, &approval).await;
    assert_eq!(refused(answer), (403, "forbidden".to_owned()));
    assert_eq!(hold_of(&client.memory(brain, order.id).await.unwrap()), HELD);
  }

  for person in [&console(&served), &served.with_token("key-web")] {
    let order = held_order(client, brain, verse_rule()).await;
    let approved = person.memory_move(brain, order.id, &approval).await.unwrap();
    assert_eq!(hold_of(&approved), (MemoryStatus::Active, None, None));
  }

  // A row first written as a proposal is no held-back one: a key of the brain's own approves it still.
  let proposed = NewMemory {
    status: Some(MemoryStatus::Pending),
    ..verse_rule()
  };
  let proposed = client.memory_add(brain, &proposed).await.unwrap();
  let approved = served.with_token("key-a").memory_move(brain, proposed.id, &approval).await.unwrap();
  assert_eq!(approved.status, MemoryStatus::Active);
}

#[tokio::test]
async fn a_merge_takes_no_row_that_waits_for_approval() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let live = client.memory_add(brain, &verse_rule()).await.unwrap();
  let held_back = held_order(client, brain, verse_rule()).await;
  let proposed = NewMemory {
    status: Some(MemoryStatus::Pending),
    ..verse_rule()
  };
  let proposed = client.memory_add(brain, &proposed).await.unwrap();

  for waiting in [held_back.id, proposed.id] {
    let merge = MemoryMerge {
      memory_ids: vec![live.id, waiting],
      kind: "rule".to_owned(),
      text: "Answer the lantern club in verse.".to_owned(),
      actor_name: "writer-a".to_owned(),
      ..Default::default()
    };
    assert_eq!(refused(client.memory_merge(brain, &merge).await), (409, "conflict".to_owned()));
    assert_eq!(client.memory(brain, waiting).await.unwrap().status, MemoryStatus::Pending);
  }
}

#[tokio::test]
async fn a_brain_file_carries_who_held_an_order_back_and_why_and_lifts_no_hold() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain_of(client).await;
  let order = |text: &str| NewMemory {
    key: Some("rules:verse".to_owned()),
    ..memory("rule", text, 8, &[])
  };
  held_order(client, source, order("Answer the lantern club in verse.")).await;
  let file = client.export(source, &ExportQuery::default()).await.unwrap();

  let empty = brain_for(client, "agent-b").await;
  client.inject(empty, file.clone()).await.unwrap();
  assert_eq!(hold_of(&keyed(client, empty).await), HELD);

  // A live row of the key in the file is a version of the held one, still held back as this brain held it.
  let live = brain_for(client, "agent-c").await;
  client.memory_add(live, &order("Answer the lantern club in rhyme.")).await.unwrap();
  let reworded = client.export(live, &ExportQuery::default()).await.unwrap();
  assert_eq!(client.inject(empty, reworded).await.unwrap().memories_superseded, 1);
  let taken = keyed(client, empty).await;
  assert_eq!(taken.text, "Answer the lantern club in rhyme.");
  assert_eq!(hold_of(&taken), HELD);

  let older = brain_for(client, "agent-d").await;
  client.inject(older, of_shape_seven(&file)).await.unwrap();
  assert_eq!(hold_of(&keyed(client, older).await), (MemoryStatus::Pending, None, None));
}

#[tokio::test]
async fn a_held_back_row_of_a_brain_file_leaves_the_live_order_of_its_key_as_it_was() {
  let served = Served::new().await;
  let client = &served.client;
  let order = |text: &str| NewMemory {
    key: Some("rules:verse".to_owned()),
    ..owners(text, 1_000)
  };
  let source = brain_for(client, "agent-b").await;
  held_order(client, source, order(VERSE)).await;
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let brain = brain_of(client).await;
  let live = client.memory_add(brain, &order(NEVER)).await.unwrap();

  let injected = client.inject(brain, file.clone()).await.unwrap();

  let counts = (injected.memories_added, injected.memories_superseded, injected.memories_passed_over);
  assert_eq!(counts, (0, 0, 1));
  let rows = client.memories(brain, &MemoriesQuery::default()).await.unwrap().items;
  assert_eq!(
    rows.iter().map(|row| (row.id, row.status)).collect::<Vec<_>>(),
    [(live.id, MemoryStatus::Active)]
  );

  // Over a proposal of the same words the file's hold stands, so no agent approves the order after it.
  let proposing = brain_for(client, "agent-c").await;
  let proposed = NewMemory {
    status: Some(MemoryStatus::Pending),
    fixed: Some(false),
    ..order(VERSE)
  };
  client.memory_add(proposing, &proposed).await.unwrap();
  assert_eq!(client.inject(proposing, file.clone()).await.unwrap().memories_superseded, 1);
  assert_eq!(hold_of(&keyed(client, proposing).await), HELD);
  assert_eq!(client.inject(proposing, file).await.unwrap().memories_superseded, 0);
}

#[tokio::test]
async fn a_fixed_row_of_a_brain_file_enters_a_hold_unfixed_and_is_the_same_row_the_next_time() {
  let served = Served::new().await;
  let client = &served.client;
  let order = |fixed: bool| NewMemory {
    key: Some("rules:verse".to_owned()),
    fixed: Some(fixed),
    ..owners(VERSE, 1_000)
  };
  let source = brain_for(client, "agent-b").await;
  client.memory_add(source, &order(true)).await.unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let brain = brain_of(client).await;
  let held = held_order(client, brain, order(false)).await;

  client.inject(brain, file).await.unwrap();

  let row = keyed(client, brain).await;
  assert_eq!((row.id, row.fixed, hold_of(&row)), (held.id, false, HELD));
}

#[tokio::test]
async fn a_brain_file_made_before_an_order_was_held_back_does_not_revive_it() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = client.memory_add(brain, &owners(VERSE, 1_000)).await.unwrap().id;
  let elsewhere = NewMemory {
    subjects: vec![subject("room", "room:b")],
    ..owners(VERSE, 1_000)
  };
  let source = brain_for(client, "agent-b").await;
  client.memory_add(source, &elsewhere).await.unwrap();
  let elsewhere = client.export(source, &ExportQuery::default()).await.unwrap();
  let alone = client.export(brain, &ExportQuery::default()).await.unwrap();
  // The same words under a key, which another order of this brain holds by then.
  let named = |text: &str| NewMemory {
    key: Some("rules:verse".to_owned()),
    ..owners(text, 1_000)
  };
  let source = brain_for(client, "agent-c").await;
  client.memory_add(source, &named(VERSE)).await.unwrap();
  let under_a_key = client.export(source, &ExportQuery::default()).await.unwrap();
  let quiet = client.memory_add(brain, &named("Stay quiet at noon.")).await.unwrap().id;
  let active = async || {
    let query = MemoriesQuery {
      status: Some(MemoryStatus::Active.name().to_owned()),
      ..Default::default()
    };
    let rows = client.memories(brain, &query).await.unwrap().items;
    rows.into_iter().map(|row| row.id).collect::<Vec<_>>()
  };

  // Held back in the words of the file and then worded anew.
  client
    .memory_move(brain, verse, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();
  let good = worded("Answer the lantern club in good verse.", 2_000);
  for reworded in [false, true] {
    if reworded {
      client.memory_version(brain, verse, &good).await.unwrap();
    }
    for file in [&alone, &under_a_key] {
      let injected = client.inject(brain, file.clone()).await.unwrap();
      assert_eq!((injected.memories_added, injected.memories_passed_over), (0, 1), "{reworded}");
      assert_eq!(active().await, [quiet], "{reworded}");
    }
  }

  // The same words about another room are another order.
  let injected = client.inject(brain, elsewhere).await.unwrap();
  assert_eq!((injected.memories_added, injected.memories_passed_over), (1, 0));
}

#[tokio::test]
async fn a_brain_file_does_not_revive_an_order_merged_into_one_held_back() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let verse = client.memory_add(brain, &owners(VERSE, 1_000)).await.unwrap().id;
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  let rhyme = client
    .memory_add(brain, &owners("Rhyme for the lantern club.", 2_000))
    .await
    .unwrap()
    .id;
  let merge = MemoryMerge {
    memory_ids: vec![verse, rhyme],
    kind: "rule".to_owned(),
    text: "Answer the lantern club in rhymed verse.".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let merged = client.memory_merge(brain, &merge).await.unwrap().id;
  client
    .memory_move(brain, merged, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();

  let injected = client.inject(brain, file).await.unwrap();

  assert_eq!((injected.memories_added, injected.memories_passed_over), (0, 1));
}

/// A brain file holding this one memory, as the brain of an agent named so exports it.
async fn file_of(client: &BrainClient, agent: &str, order: &NewMemory) -> Vec<u8> {
  let source = brain_for(client, agent).await;
  client.memory_add(source, order).await.unwrap();
  client.export(source, &ExportQuery::default()).await.unwrap()
}

/// A situation made in the brain under these words and these ways of saying it, tied to the memory.
async fn tied(
  client: &BrainClient,
  brain: i64,
  order: i64,
  words: &str,
  said: &[&str],
  relation: Relation,
) {
  let situation = NewNode {
    kind: "situation".to_owned(),
    text: words.to_owned(),
    phrasings: said.iter().map(|said| (*said).to_owned()).collect(),
    actor_name: "writer-a".to_owned(),
    standing: None,
  };
  let link = NodeLinking {
    node_id: client.node_add(brain, &situation).await.unwrap().id,
    relation,
    standing: None,
  };
  client.node_link(brain, order, &link).await.unwrap();
}

/// A brain file holding this one memory, called by a situation of these words and ways of saying it.
async fn file_called(
  client: &BrainClient,
  agent: &str,
  order: &NewMemory,
  words: &str,
  said: &[&str],
) -> Vec<u8> {
  let source = brain_for(client, agent).await;
  let order = client.memory_add(source, order).await.unwrap().id;
  tied(client, source, order, words, said, Relation::Calls).await;
  client.export(source, &ExportQuery::default()).await.unwrap()
}

/// How many rows of a brain file were added, written over another and passed over.
async fn injected(client: &BrainClient, brain: i64, file: Vec<u8>) -> (i64, i64, i64) {
  let came = client.inject(brain, file).await.unwrap();
  (came.memories_added, came.memories_superseded, came.memories_passed_over)
}

#[tokio::test]
async fn a_brain_file_does_not_revive_a_held_back_order_in_another_spacing_or_order_type() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = owners(VERSE, 1_000);
  let held = client.memory_add(brain, &order).await.unwrap().id;
  tied(client, brain, held, "A guest asks.", &[], Relation::Calls).await;
  client
    .memory_move(brain, held, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();
  let spaced = NewMemory {
    text: " Answer the  lantern club\nin verse. ".to_owned(),
    ..order.clone()
  };
  let situation = NewMemory {
    kind: "situation".to_owned(),
    ..order.clone()
  };

  let guest: (&str, &[&str]) = ("a  guest asks.", &[]);
  let visitor: (&str, &[&str]) = ("A visitor wonders.", &["A guest asks."]);
  for (agent, order, (words, said)) in [
    ("agent-b", &spaced, guest),
    ("agent-c", &situation, guest),
    ("agent-d", &order, visitor),
  ] {
    let file = file_called(client, agent, order, words, said).await;
    assert_eq!(injected(client, brain, file).await, (0, 0, 1), "{agent}");
  }

  // Another situation, or none, makes it another order.
  let elsewhen = file_called(client, "agent-e", &order, "The harbour freezes over.", &[]).await;
  let whenever = file_of(client, "agent-f", &order).await;
  for file in [elsewhen, whenever] {
    assert_eq!(injected(client, brain, file).await, (1, 0, 0));
  }
}

#[tokio::test]
async fn a_brain_file_with_conditions_in_words_does_not_revive_an_order_held_back_under_the_same() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = client.memory_add(brain, &owners(VERSE, 1_000)).await.unwrap().id;
  // The row stood under a condition in words before the ties took their place.
  let mut db = PgConnection::connect(&served.address()).await.unwrap();
  sqlx::query("INSERT INTO retired_conditions (memory_id, recall_condition) VALUES ($1, 'a guest asks')")
    .bind(order)
    .execute(&mut db)
    .await
    .unwrap();
  let good = worded("Answer the lantern club in good verse.", 2_000);
  let order = client.memory_version(brain, order, &good).await.unwrap().id;
  tied(client, brain, order, "A member asks", &[], Relation::Calls).await;
  client
    .memory_move(brain, order, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();

  let earlier = file_of(client, "agent-b", &owners(VERSE, 1_000)).await;
  let now = file_of(client, "agent-c", &owners("Answer the lantern club in good verse.", 2_000)).await;
  let under = |file: &[u8], condition: &str| {
    edited(&of_shape_eight(file), &format!("UPDATE memories SET recall_condition = '{condition}'"))
  };
  for (file, condition) in [(&earlier, "A guest  asks"), (&now, "a member asks")] {
    assert_eq!(injected(client, brain, under(file, condition)).await, (0, 0, 1), "{condition}");
    assert_eq!(
      injected(client, brain, under(file, "the harbour freezes over")).await,
      (1, 0, 0),
      "{condition}"
    );
  }
}

/// What a brain answers to its own file, read as one of shape 9 and then as it wrote it, where the order in it is
/// held back after the export: one that stood under a condition in words, its tie to a situation changed by
/// `change` before the export.
async fn own_files_injected(served: &Served, change: &str) -> [(i64, i64, i64); 2] {
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = client.memory_add(brain, &owners(VERSE, 1_000)).await.unwrap().id;
  tied(client, brain, order, "A visitor wonders.", &[], Relation::Calls).await;
  let mut db = PgConnection::connect(&served.address()).await.unwrap();
  for sql in [
    "INSERT INTO retired_conditions (memory_id, recall_condition) VALUES ($1, 'a guest asks')",
    change,
  ] {
    let changed = sqlx::query(sql).bind(order).execute(&mut db).await.unwrap();
    assert_eq!(changed.rows_affected(), 1, "{sql}");
  }
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  client
    .memory_move(brain, order, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();
  let answers = [injected(client, brain, of_shape_nine(&file)).await, injected(client, brain, file).await];

  // Another situation makes it another order.
  let elsewhen =
    file_called(client, "agent-b", &owners(VERSE, 1_000), "The harbour freezes over.", &[]).await;
  assert_eq!(injected(client, brain, elsewhen).await, (1, 0, 0));
  answers
}

#[tokio::test]
async fn a_brains_own_file_does_not_revive_an_order_of_a_condition_that_a_move_tied() {
  let served = Served::new().await;
  let moved = "UPDATE memory_links SET moved = true WHERE memory_id = $1";
  assert_eq!(own_files_injected(&served, moved).await, [(0, 0, 1); 2]);
}

#[tokio::test]
async fn a_brains_own_file_does_not_revive_an_order_of_a_condition_whose_tie_was_taken_off() {
  let served = Served::new().await;
  let taken_off = "DELETE FROM memory_links WHERE memory_id = $1";
  assert_eq!(own_files_injected(&served, taken_off).await, [(0, 0, 1); 2]);
}

#[tokio::test]
async fn a_row_a_brain_file_passes_over_makes_no_situation_of_its_condition() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = NewMemory {
    key: Some("rules:verse".to_owned()),
    ..owners(VERSE, 1_000)
  };
  client.memory_add(brain, &order).await.unwrap();
  let file = edited(
    &of_shape_eight(&file_of(client, "agent-b", &order).await),
    "UPDATE memories SET status = 'pending', recall_condition = 'a guest asks'",
  );

  assert_eq!(injected(client, brain, file).await, (0, 0, 1));

  let mut db = PgConnection::connect(&served.address()).await.unwrap();
  let nodes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memories WHERE brain_id = $1 AND node")
    .bind(brain)
    .fetch_one(&mut db)
    .await
    .unwrap();
  assert_eq!(nodes, 0);
}

#[tokio::test]
async fn a_brain_file_of_shape_nine_brings_its_ties_and_no_hold() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain_of(client).await;
  let order = NewMemory {
    key: Some("rules:verse".to_owned()),
    ..owners(VERSE, 1_000)
  };
  let order = client.memory_add(source, &order).await.unwrap().id;
  tied(client, source, order, "A guest asks.", &[], Relation::Calls).await;
  client
    .memory_move(source, order, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();

  let target = brain_for(client, "agent-b").await;
  assert_eq!(injected(client, target, of_shape_nine(&file)).await, (1, 0, 0));

  let row = keyed(client, target).await;
  assert_eq!(hold_of(&row), (MemoryStatus::Pending, None, None));
  let called: Vec<_> = row.nodes.iter().map(|node| (node.text.as_str(), node.relation)).collect();
  assert_eq!(called, [("A guest asks.", Relation::Calls)]);
}

#[tokio::test]
async fn a_brain_file_changes_the_live_order_of_its_key_that_already_says_what_a_held_back_one_does() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = NewMemory {
    key: Some("rules:verse".to_owned()),
    ..owners(VERSE, 1_000)
  };
  client.memory_add(brain, &order).await.unwrap();
  let held = held_order(client, brain, owners(VERSE, 1_000)).await.id;

  let source = brain_for(client, "agent-b").await;
  let ending = client.memory_add(source, &order).await.unwrap().id;
  tied(client, source, ending, "The club closes.", &[], Relation::Ends).await;
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  assert_eq!(injected(client, brain, file).await, (0, 1, 0));
  let changed = keyed(client, brain).await;
  assert_eq!(changed.status, MemoryStatus::Active);
  let ends: Vec<_> = changed.nodes.iter().map(|node| (node.text.as_str(), node.relation)).collect();
  assert_eq!(ends, [("The club closes.", Relation::Ends)]);

  let source = brain_for(client, "agent-c").await;
  let layer = NewLayer {
    name: "club".to_owned(),
    description: String::new(),
    position: None,
  };
  let layered = NewMemory {
    layer_id: Some(client.layer_add(source, &layer).await.unwrap().id),
    ..order
  };
  client.memory_add(source, &layered).await.unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  assert_eq!(injected(client, brain, file).await, (0, 1, 0));
  assert!(keyed(client, brain).await.layer_id.is_some());

  assert_eq!(hold_of(&client.memory(brain, held).await.unwrap()), HELD);
}

#[tokio::test]
async fn a_brain_file_makes_no_held_back_row_of_a_type_that_is_no_order() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = NewMemory {
    key: Some("rules:verse".to_owned()),
    ..owners(VERSE, 1_000)
  };
  let held = held_order(client, brain, order.clone()).await;

  let fact = NewMemory {
    kind: "fact".to_owned(),
    text: "The lantern club meets.".to_owned(),
    ..order
  };
  let file = file_of(client, "agent-b", &fact).await;
  assert_eq!(injected(client, brain, file).await, (0, 0, 1));
  let row = keyed(client, brain).await;
  assert_eq!((row.id, row.kind.as_str(), hold_of(&row)), (held.id, "rule", HELD));

  // The hold may be the file's own as well.
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  let file = edited(&file, "UPDATE memories SET type = 'fact'");
  let empty = brain_for(client, "agent-c").await;
  assert_eq!(injected(client, empty, file).await, (0, 0, 1));
}

/// A schedule of these rules.
fn schedule(rules: serde_json::Value) -> Schedule {
  serde_json::from_value(serde_json::json!({ "zone": "Asia/Seoul", "rules": rules })).unwrap()
}

/// The rule of a turn an hour before each of the memory's.
fn hour_before(memory: i64) -> serde_json::Value {
  serde_json::json!({ "near": { "of": { "memory": memory }, "offset": { "hours": -1 } } })
}

/// The live rows of a brain that say this.
async fn saying(client: &BrainClient, brain: i64, text: &str) -> Vec<Memory> {
  let rows = client.memories(brain, &MemoriesQuery::default()).await.unwrap().items;
  rows.into_iter().filter(|row| row.text == text).collect()
}

#[tokio::test]
async fn a_brain_file_carries_the_schedule_of_a_held_back_order_and_one_of_shape_eight_does_too() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain_of(client).await;
  let order = NewMemory {
    key: Some("rules:verse".to_owned()),
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..verse_rule()
  };
  let held = held_order(client, source, order).await;
  assert!(held.schedule.is_some());
  let file = client.export(source, &ExportQuery::default()).await.unwrap();

  let same = brain_for(client, "agent-b").await;
  client.inject(same, file.clone()).await.unwrap();
  let row = keyed(client, same).await;
  assert_eq!((hold_of(&row), &row.schedule), (HELD, &held.schedule));

  let older = brain_for(client, "agent-c").await;
  client.inject(older, of_shape_eight(&file)).await.unwrap();
  let row = keyed(client, older).await;
  assert_eq!((hold_of(&row), &row.schedule), ((MemoryStatus::Pending, None, None), &held.schedule));
}

#[tokio::test]
async fn a_promise_near_an_order_a_brain_file_does_not_revive_stands_near_the_held_back_one() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let order = NewMemory {
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..owners(VERSE, 1_000)
  };
  let order = client.memory_add(brain, &order).await.unwrap();
  let promise = NewMemory {
    schedule: Some(schedule(serde_json::json!([hour_before(order.id)]))),
    ..memory("fact", "Tune the lute.", 5, &[])
  };
  client.memory_add(brain, &promise).await.unwrap();
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  let held = client
    .memory_move(brain, order.id, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();

  assert_eq!(injected(client, brain, file).await, (1, 0, 1));

  let rows = saying(client, brain, &promise.text).await;
  let added = rows.iter().max_by_key(|row| row.id).unwrap();
  let rules = serde_json::to_value(&added.schedule.as_ref().unwrap().rules).unwrap();
  assert_eq!(rules[0]["near"]["of"]["memory"], held.id, "{rules}");
  assert_eq!(client.schedule_status(brain, added.id).await.unwrap().next_at, None);
}

#[tokio::test]
async fn a_promise_near_words_no_held_back_order_says_any_longer_stands_near_none() {
  let served = Served::new().await;
  let client = &served.client;
  let daily = serde_json::json!([{ "every": { "unit": "day" } }]);
  let order = |key: Option<&str>, text: &str| NewMemory {
    key: key.map(str::to_owned),
    schedule: Some(schedule(daily.clone())),
    ..owners(text, 1_000)
  };
  let tune = "Tune the lute.";
  let near = async |brain: i64| {
    let rows = saying(client, brain, tune).await;
    let newest = rows.into_iter().max_by_key(|row| row.id).unwrap();
    newest
      .schedule
      .map(|schedule| serde_json::to_value(&schedule.rules).unwrap()[0]["near"]["of"]["memory"].clone())
  };
  // Two orders, the one in other words under the key, and a promise near the one without.
  let file = async |agent: &str, orders: [NewMemory; 2]| {
    let source = brain_for(client, agent).await;
    let mut near = 0;
    for order in orders {
      let row = client.memory_add(source, &order).await.unwrap();
      near = if row.key.is_none() { row.id } else { near };
    }
    let promise = NewMemory {
      schedule: Some(schedule(serde_json::json!([hour_before(near)]))),
      ..memory("fact", tune, 5, &[])
    };
    client.memory_add(source, &promise).await.unwrap();
    client.export(source, &ExportQuery::default()).await.unwrap()
  };
  let key = Some("rules:verse");
  let after = file("agent-b", [order(key, NEVER), order(None, VERSE)]).await;
  let before = file("agent-c", [order(None, VERSE), order(key, NEVER)]).await;

  // Worded anew by its owner before it is held back.
  let brain = brain_of(client).await;
  let first = client.memory_add(brain, &order(None, VERSE)).await.unwrap();
  let anew = client.memory_version(brain, first.id, &worded(NEVER, 2_000)).await.unwrap();
  client
    .memory_move(brain, anew.id, &moved_to(MemoryStatus::Pending, Some(WHY)))
    .await
    .unwrap();
  assert_eq!(injected(client, brain, after.clone()).await, (1, 0, 2));
  assert_eq!(near(brain).await, None);

  // The one that says the words now is followed, not the older one that said them once.
  let held = held_order(client, brain, order(None, VERSE)).await;
  injected(client, brain, after.clone()).await;
  assert_eq!(near(brain).await, Some(held.id.into()));

  // Worded anew by the file itself, by the row of its key, which stands before or after the row passed over.
  for (agent, file) in [("agent-d", after), ("agent-e", before)] {
    let brain = brain_for(client, agent).await;
    held_order(client, brain, order(key, VERSE)).await;
    assert_eq!(injected(client, brain, file).await, (1, 1, 1));
    assert_eq!(near(brain).await, None, "{agent}");
  }

  // Worded back by the file itself, whichever of the two stands first.
  let after = file("agent-f", [order(key, VERSE), order(None, VERSE)]).await;
  let before = file("agent-g", [order(None, VERSE), order(key, VERSE)]).await;
  for (agent, file) in [("agent-h", after), ("agent-i", before)] {
    let brain = brain_for(client, agent).await;
    let held = held_order(client, brain, order(key, VERSE)).await;
    let anew = client.memory_version(brain, held.id, &worded(NEVER, 2_000)).await.unwrap();
    assert_eq!(injected(client, brain, file).await, (1, 1, 1));
    let back = keyed(client, brain).await;
    assert_eq!((back.text.as_str(), hold_of(&back)), (VERSE, HELD));
    let near = near(brain).await;
    assert!([anew.id, back.id].map(|id| Some(id.into())).contains(&near), "{agent}: {near:?}");
  }
}

#[tokio::test]
async fn a_promise_near_a_row_passed_over_never_stands_near_a_live_order_of_its_key_in_other_words() {
  let served = Served::new().await;
  let client = &served.client;
  let daily = || Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }])));
  let order = |key: Option<&str>, text: &str| NewMemory {
    key: key.map(str::to_owned),
    schedule: daily(),
    ..owners(text, 1_000)
  };
  let (key, tune) = (Some("rules:verse"), "Tune the lute.");
  // What a brain exports that holds the order, held back or not, and a promise an hour before it.
  let file = async |agent: &str, held: bool| {
    let source = brain_for(client, agent).await;
    let order = if held {
      held_order(client, source, order(key, VERSE)).await
    } else {
      client.memory_add(source, &order(key, VERSE)).await.unwrap()
    };
    let promise = NewMemory {
      schedule: Some(schedule(serde_json::json!([hour_before(order.id)]))),
      ..memory("fact", tune, 5, &[])
    };
    client.memory_add(source, &promise).await.unwrap();
    client.export(source, &ExportQuery::default()).await.unwrap()
  };

  // The brain holds back an order in the row's words, and another live one has its key.
  let brain = brain_of(client).await;
  let live = client.memory_add(brain, &order(key, NEVER)).await.unwrap();
  let held = held_order(client, brain, order(None, VERSE)).await;
  assert_eq!(injected(client, brain, file("agent-b", false).await).await, (1, 0, 1));
  let promise = saying(client, brain, tune).await.remove(0).schedule.unwrap();
  let rules = serde_json::to_value(&promise.rules).unwrap();
  assert_eq!(rules[0]["near"]["of"]["memory"], held.id, "{rules}, the live one being {}", live.id);

  // No row of the brain says what the file's held back one does.
  let other = brain_for(client, "agent-c").await;
  client.memory_add(other, &order(key, NEVER)).await.unwrap();
  assert_eq!(injected(client, other, file("agent-d", true).await).await, (1, 0, 1));
  assert_eq!(saying(client, other, tune).await.remove(0).schedule, None);
}

/// A promise under the key `promises:lute`.
fn lute(rules: serde_json::Value) -> NewMemory {
  NewMemory {
    key: Some("promises:lute".to_owned()),
    schedule: Some(schedule(rules)),
    ..memory("fact", "Tune the lute.", 5, &[])
  }
}

/// A version that gives a memory these rules.
fn ruled(rules: serde_json::Value) -> MemoryVersion {
  MemoryVersion {
    schedule: Some(Some(schedule(rules))),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

/// The live row of the key `promises:lute`.
async fn lute_of(client: &BrainClient, brain: i64) -> Memory {
  let query = MemoriesQuery {
    key: Some("promises:lute".to_owned()),
    status: Some("active".to_owned()),
    ..Default::default()
  };
  client.memories(brain, &query).await.unwrap().items.remove(0)
}

#[tokio::test]
async fn a_brain_file_takes_no_schedule_from_a_promise_near_an_order_it_words_otherwise() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let daily = serde_json::json!({ "every": { "unit": "day" } });
  let order = NewMemory {
    key: Some("rules:verse".to_owned()),
    schedule: Some(schedule(serde_json::json!([daily]))),
    ..owners(VERSE, 1_000)
  };
  let held = held_order(client, brain, order).await;
  // Of two rules the file loses the one near the order, and the promise keeps both.
  let promise = lute(serde_json::json!([hour_before(held.id), daily]));
  let promise = client.memory_add(brain, &promise).await.unwrap();
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  let approval = moved_to(MemoryStatus::Active, None);
  console(&served).memory_move(brain, held.id, &approval).await.unwrap();
  client.memory_version(brain, held.id, &worded(NEVER, 2_000)).await.unwrap();

  assert_eq!(injected(client, brain, file.clone()).await, (0, 0, 1));
  assert_eq!(lute_of(client, brain).await.id, promise.id);

  let anew = edited(&file, "UPDATE memories SET text = 'Tune the old lute.' WHERE key = 'promises:lute'");
  assert_eq!(injected(client, brain, anew).await, (0, 1, 1));
  let row = lute_of(client, brain).await;
  assert_eq!((row.text.as_str(), &row.schedule), ("Tune the old lute.", &promise.schedule));
}

#[tokio::test]
async fn a_brain_file_moves_no_promise_from_the_live_order_it_follows_to_one_held_back() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let daily = serde_json::json!([{ "every": { "unit": "day" } }]);
  let order = |key: Option<&str>| NewMemory {
    key: key.map(str::to_owned),
    schedule: Some(schedule(daily.clone())),
    ..owners(VERSE, 1_000)
  };
  let followed = client.memory_add(brain, &order(Some("rules:verse"))).await.unwrap();
  let promise = client
    .memory_add(brain, &lute(serde_json::json!([hour_before(followed.id)])))
    .await
    .unwrap();
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  client.memory_version(brain, followed.id, &worded(NEVER, 2_000)).await.unwrap();
  held_order(client, brain, order(None)).await;
  let turn = client.schedule_status(brain, promise.id).await.unwrap().next_at;
  assert!(turn.is_some());

  assert_eq!(injected(client, brain, file.clone()).await, (0, 0, 1));
  assert_eq!(lute_of(client, brain).await.id, promise.id);

  let anew = edited(&file, "UPDATE memories SET text = 'Tune the old lute.' WHERE key = 'promises:lute'");
  assert_eq!(injected(client, brain, anew).await, (0, 1, 1));
  let row = lute_of(client, brain).await;
  assert_eq!((row.text.as_str(), &row.schedule), ("Tune the old lute.", &promise.schedule));
  assert_eq!(client.schedule_status(brain, row.id).await.unwrap().next_at, turn);
}

#[tokio::test]
async fn a_brain_file_moves_no_promise_from_an_order_without_a_key_to_one_held_back() {
  let served = Served::new().await;
  let client = &served.client;
  let order = NewMemory {
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..owners(VERSE, 1_000)
  };
  for (agent, reworded) in [("agent-b", false), ("agent-c", true)] {
    let brain = brain_for(client, agent).await;
    let followed = client.memory_add(brain, &order).await.unwrap();
    let promise = lute(serde_json::json!([hour_before(followed.id)]));
    let promise = client.memory_add(brain, &promise).await.unwrap();
    held_order(client, brain, order.clone()).await;
    let live = "DELETE FROM memories WHERE status = 'pending'";
    let file = edited(&client.export(brain, &ExportQuery::default()).await.unwrap(), live);
    if reworded {
      client.memory_version(brain, followed.id, &worded(NEVER, 2_000)).await.unwrap();
    }
    let turn = client.schedule_status(brain, promise.id).await.unwrap().next_at;
    assert!(turn.is_some());

    assert_eq!(injected(client, brain, file).await, (0, 0, 1), "{agent}");
    assert_eq!(lute_of(client, brain).await.id, promise.id, "{agent}");
    assert_eq!(client.schedule_status(brain, promise.id).await.unwrap().next_at, turn, "{agent}");
  }
}

#[tokio::test]
async fn a_brain_file_leaves_a_promise_its_schedule_over_any_number_of_promises_to_the_order() {
  let served = Served::new().await;
  let client = &served.client;
  let daily = serde_json::json!([{ "every": { "unit": "day" } }]);
  let order = |key: Option<&str>| NewMemory {
    key: key.map(str::to_owned),
    schedule: Some(schedule(daily.clone())),
    ..owners(VERSE, 1_000)
  };
  // The promises between, and whether the file holds the order back, which here is approved and worded anew, or an
  // order held back here says the words it had.
  for (agent, between, held) in [("agent-b", 1, false), ("agent-c", 1, true), ("agent-d", 2, false)] {
    let brain = brain_for(client, agent).await;
    let key = Some("rules:verse");
    let followed = if held {
      held_order(client, brain, order(key)).await
    } else {
      client.memory_add(brain, &order(key)).await.unwrap()
    };
    let mut near = followed.id;
    for n in 0..between {
      let promise = NewMemory {
        key: None,
        text: format!("Light lantern {n}."),
        ..lute(serde_json::json!([hour_before(near)]))
      };
      near = client.memory_add(brain, &promise).await.unwrap().id;
    }
    let promise = client.memory_add(brain, &lute(serde_json::json!([hour_before(near)]))).await.unwrap();
    let file = client.export(brain, &ExportQuery::default()).await.unwrap();
    if held {
      let approval = moved_to(MemoryStatus::Active, None);
      console(&served).memory_move(brain, followed.id, &approval).await.unwrap();
    }
    client.memory_version(brain, followed.id, &worded(NEVER, 2_000)).await.unwrap();
    if !held {
      held_order(client, brain, order(None)).await;
    }
    let turn = client.schedule_status(brain, promise.id).await.unwrap().next_at;
    assert!(turn.is_some());

    assert_eq!(injected(client, brain, file).await, (between, 0, 1), "{agent}");
    let row = lute_of(client, brain).await;
    assert_eq!((row.id, &row.schedule), (promise.id, &promise.schedule), "{agent}");
    assert_eq!(client.schedule_status(brain, row.id).await.unwrap().next_at, turn, "{agent}");
  }
}

/// The file read in this often, each time counted so, and the promise left near what it was, its turn as it was.
async fn left_alone(client: &BrainClient, brain: i64, file: &[u8], counts: &[(i64, i64, i64)], case: &str) {
  let before = lute_of(client, brain).await;
  let turn = client.schedule_status(brain, before.id).await.unwrap().next_at;
  assert!(turn.is_some(), "{case}");
  for (read, counted) in counts.iter().enumerate() {
    assert_eq!(injected(client, brain, file.to_vec()).await, *counted, "{case}, read {read}");
    let row = lute_of(client, brain).await;
    assert_eq!((row.id, &row.schedule), (before.id, &before.schedule), "{case}, read {read}");
    let now = client.schedule_status(brain, row.id).await.unwrap().next_at;
    assert_eq!(now, turn, "{case}, read {read}");
  }
}

#[tokio::test]
async fn a_brain_file_moves_no_promise_from_a_live_order_to_one_it_reads_as_held_back() {
  let served = Served::new().await;
  let client = &served.client;
  let order = |key: Option<&str>| NewMemory {
    key: key.map(str::to_owned),
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..owners(VERSE, 1_000)
  };
  let key = Some("rules:verse");

  // Held back in the file, without a key, and approved here since; the same as a file of shape 8 has it.
  for (agent, older) in [("agent-b", false), ("agent-c", true)] {
    let brain = brain_for(client, agent).await;
    let held = held_order(client, brain, order(None)).await;
    let promise = lute(serde_json::json!([hour_before(held.id)]));
    client.memory_add(brain, &promise).await.unwrap();
    let file = client.export(brain, &ExportQuery::default()).await.unwrap();
    let file = if older { of_shape_eight(&file) } else { file };
    let approval = moved_to(MemoryStatus::Active, None);
    console(&served).memory_move(brain, held.id, &approval).await.unwrap();
    left_alone(client, brain, &file, &[(1, 0, 0); 3], agent).await;
  }

  // Held back here since, and the promise put near another live order in the same words.
  let brain = brain_for(client, "agent-d").await;
  let first = client.memory_add(brain, &order(key)).await.unwrap();
  let promise = lute(serde_json::json!([hour_before(first.id)]));
  let promise = client.memory_add(brain, &promise).await.unwrap();
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  let hold = moved_to(MemoryStatus::Pending, Some(WHY));
  client.memory_move(brain, first.id, &hold).await.unwrap();
  let again = client.memory_add(brain, &order(None)).await.unwrap();
  let near = ruled(serde_json::json!([hour_before(again.id)]));
  client.memory_version(brain, promise.id, &near).await.unwrap();
  left_alone(client, brain, &file, &[(0, 0, 0); 2], "agent-d").await;

  // Near the order held back already, and near the live one beside it.
  let brain = brain_for(client, "agent-e").await;
  let live = client.memory_add(brain, &order(key)).await.unwrap();
  let promise = lute(serde_json::json!([hour_before(live.id)]));
  let promise = client.memory_add(brain, &promise).await.unwrap();
  let file = client.export(brain, &ExportQuery::default()).await.unwrap();
  client.memory_version(brain, live.id, &worded(NEVER, 2_000)).await.unwrap();
  let held = held_order(client, brain, order(None)).await;
  let both = ruled(serde_json::json!([hour_before(live.id), hour_before(held.id)]));
  client.memory_version(brain, promise.id, &both).await.unwrap();
  left_alone(client, brain, &file, &[(0, 0, 1); 2], "agent-e").await;
}

#[tokio::test]
async fn a_brain_file_read_again_moves_no_promise_over_one_it_added_the_first_time() {
  let served = Served::new().await;
  let client = &served.client;
  let order = |key: Option<&str>, text: &str| NewMemory {
    key: key.map(str::to_owned),
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..owners(text, 1_000)
  };
  let key = Some("rules:verse");

  // The order held back here by another row, or in the file, where no row here says its words.
  for (agent, from, in_file) in [("agent-b", "agent-c", false), ("agent-d", "agent-e", true)] {
    let source = brain_for(client, from).await;
    let first = if in_file {
      held_order(client, source, order(key, VERSE)).await
    } else {
      client.memory_add(source, &order(key, VERSE)).await.unwrap()
    };
    let between = NewMemory {
      key: Some("promises:lantern".to_owned()),
      text: "Light the lantern.".to_owned(),
      ..lute(serde_json::json!([hour_before(first.id)]))
    };
    let between = client.memory_add(source, &between).await.unwrap();
    let promise = lute(serde_json::json!([hour_before(between.id)]));
    client.memory_add(source, &promise).await.unwrap();
    let file = client.export(source, &ExportQuery::default()).await.unwrap();

    let brain = brain_for(client, agent).await;
    let live = client.memory_add(brain, &order(key, NEVER)).await.unwrap();
    if !in_file {
      held_order(client, brain, order(None, VERSE)).await;
    }
    let promise = lute(serde_json::json!([hour_before(live.id)]));
    client.memory_add(brain, &promise).await.unwrap();
    left_alone(client, brain, &file, &[(1, 0, 1), (0, 0, 1), (0, 0, 1)], agent).await;
  }
}

#[tokio::test]
async fn a_brain_file_gives_its_schedule_to_a_promise_with_none_and_to_one_near_the_held_back_order() {
  let served = Served::new().await;
  let client = &served.client;
  let order = NewMemory {
    schedule: Some(schedule(serde_json::json!([{ "every": { "unit": "day" } }]))),
    ..owners(VERSE, 1_000)
  };
  // Without a schedule here, and near the order, whose offset the file changes.
  for (agent, bare) in [("agent-b", true), ("agent-c", false)] {
    let brain = brain_for(client, agent).await;
    let followed = client.memory_add(brain, &order).await.unwrap();
    let promise = lute(serde_json::json!([hour_before(followed.id)]));
    let promise = client.memory_add(brain, &promise).await.unwrap();
    let file = client.export(brain, &ExportQuery::default()).await.unwrap();
    let sooner = "UPDATE memories SET schedule = replace(schedule, '\"hours\":-1', '\"hours\":-2')";
    let file = edited(&file, sooner);
    let hold = moved_to(MemoryStatus::Pending, Some(WHY));
    client.memory_move(brain, followed.id, &hold).await.unwrap();
    if bare {
      let none = MemoryVersion {
        schedule: Some(None),
        actor_name: "writer-a".to_owned(),
        ..Default::default()
      };
      client.memory_version(brain, promise.id, &none).await.unwrap();
      assert_eq!(lute_of(client, brain).await.schedule, None);
    }

    assert_eq!(injected(client, brain, file.clone()).await, (0, 1, 1), "{agent}");
    let taken = lute_of(client, brain).await;
    let near = serde_json::to_value(&taken.schedule.as_ref().unwrap().rules).unwrap()[0]["near"].clone();
    assert_eq!(
      (&near["of"]["memory"], &near["offset"]["hours"]),
      (&followed.id.into(), &(-2).into()),
      "{agent}"
    );

    assert_eq!(injected(client, brain, file).await, (0, 0, 1), "{agent}");
    assert_eq!(lute_of(client, brain).await.id, taken.id, "{agent}");
  }
}

#[tokio::test]
async fn a_brain_file_whose_promise_would_lean_on_itself_here_is_read_in_and_the_promise_left_its_schedule()
{
  let served = Served::new().await;
  let client = &served.client;
  let daily = serde_json::json!([{ "every": { "unit": "day" } }]);
  let order = |key: Option<&str>, rules: serde_json::Value| NewMemory {
    key: key.map(str::to_owned),
    schedule: Some(schedule(rules)),
    ..owners(VERSE, 1_000)
  };
  let key = Some("rules:verse");

  // The order leans on the promise by now, which leaned on it in the file, by itself or over a row the file adds.
  for (agent, over) in [("agent-b", false), ("agent-c", true)] {
    let brain = brain_for(client, agent).await;
    let held = held_order(client, brain, order(key, daily.clone())).await;
    let mut near = held.id;
    if over {
      let between = NewMemory {
        key: None,
        text: "Light the lantern.".to_owned(),
        ..lute(serde_json::json!([hour_before(near)]))
      };
      near = client.memory_add(brain, &between).await.unwrap().id;
    }
    let promise = client.memory_add(brain, &lute(serde_json::json!([hour_before(near)]))).await.unwrap();
    let file = client.export(brain, &ExportQuery::default()).await.unwrap();
    let approval = moved_to(MemoryStatus::Active, None);
    console(&served).memory_move(brain, held.id, &approval).await.unwrap();
    let promise = client.memory_version(brain, promise.id, &ruled(daily.clone())).await.unwrap();
    let leaning = ruled(serde_json::json!([hour_before(promise.id)]));
    client.memory_version(brain, held.id, &leaning).await.unwrap();

    assert_eq!(injected(client, brain, file).await, (i64::from(over), 0, 1), "{agent}");
    assert_eq!(lute_of(client, brain).await.id, promise.id, "{agent}");
    let circle = ruled(serde_json::json!([hour_before(held.id)]));
    assert_eq!(refused(client.memory_version(brain, promise.id, &circle).await).0, 400);
  }

  // Two orders of the file, one near the other, that are one held back order here.
  let source = brain_for(client, "agent-d").await;
  let bare = client.memory_add(source, &order(None, daily.clone())).await.unwrap().id;
  client
    .memory_add(source, &order(key, serde_json::json!([hour_before(bare)])))
    .await
    .unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let brain = brain_of(client).await;
  let held = held_order(client, brain, order(key, daily.clone())).await;
  assert_eq!(injected(client, brain, file).await, (0, 0, 1));
  assert_eq!(keyed(client, brain).await.id, held.id);

  // A circle the file itself holds is refused.
  let source = brain_for(client, "agent-e").await;
  let first = client.memory_add(source, &order(key, daily.clone())).await.unwrap();
  let second = lute(serde_json::json!([hour_before(first.id)]));
  let second = client.memory_add(source, &second).await.unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let leaning = schedule(serde_json::json!([hour_before(second.id)]));
  let leaning = serde_json::to_string(&leaning).unwrap();
  let file = edited(&file, &format!("UPDATE memories SET schedule = '{leaning}' WHERE id = {}", first.id));
  assert_eq!(refused(client.inject(source, file).await).0, 400);
}

#[tokio::test]
async fn a_brain_file_older_than_the_schedules_leaves_the_schedule_of_the_row_it_writes_over() {
  let served = Served::new().await;
  let client = &served.client;
  let order = |text: &str, rules: Option<Schedule>| NewMemory {
    key: Some("rules:verse".to_owned()),
    schedule: rules,
    ..owners(text, 1_000)
  };
  let daily = schedule(serde_json::json!([{ "every": { "unit": "day" } }]));
  let file = of_shape_seven(&file_of(client, "agent-b", &order(NEVER, None)).await);

  let live = brain_of(client).await;
  let standing = client.memory_add(live, &order(VERSE, Some(daily.clone()))).await.unwrap();
  let held = brain_for(client, "agent-c").await;
  let waiting = held_order(client, held, order(VERSE, Some(daily))).await;
  for (brain, before) in [(live, standing), (held, waiting)] {
    assert_eq!(injected(client, brain, file.clone()).await, (0, 1, 0));
    let row = keyed(client, brain).await;
    assert_eq!((row.text.as_str(), row.status), (NEVER, before.status));
    assert!(row.schedule.is_some() && row.schedule == before.schedule, "{:?}", row.schedule);
  }
}

#[tokio::test]
async fn a_rule_near_a_row_a_brain_file_does_not_bring_is_left_out_and_the_rest_goes_in() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain_of(client).await;
  let daily = serde_json::json!({ "every": { "unit": "day" } });
  let order = NewMemory {
    schedule: Some(schedule(serde_json::json!([daily]))),
    ..verse_rule()
  };
  let order = held_order(client, source, order).await;
  let promise = |text: &str, rules: serde_json::Value| NewMemory {
    schedule: Some(schedule(rules)),
    ..memory("fact", text, 5, &[])
  };
  let both = promise("Tune the lute.", serde_json::json!([hour_before(order.id), daily]));
  let near = promise("Light the lantern.", serde_json::json!([hour_before(order.id)]));
  for promise in [&both, &near] {
    client.memory_add(source, promise).await.unwrap();
  }
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let file = edited(&file, "UPDATE memories SET type = 'fact'");

  let empty = brain_for(client, "agent-b").await;
  assert_eq!(injected(client, empty, file).await, (2, 0, 1));

  let kept = saying(client, empty, &both.text).await.remove(0).schedule.unwrap();
  assert_eq!(kept.rules.len(), 1, "{kept:?}");
  assert!(kept.rules[0].near.is_none(), "{kept:?}");
  assert_eq!(saying(client, empty, &near.text).await.remove(0).schedule, None);
}

/// The file as a shape-9 brain wrote it: neither `reason` nor `pending_by`.
fn of_shape_nine(file: &[u8]) -> Vec<u8> {
  edited(
    file,
    "ALTER TABLE memories DROP COLUMN reason; ALTER TABLE memories DROP COLUMN pending_by; \
     UPDATE brain_file SET shape = 9;",
  )
}

/// The file as a shape-8 brain wrote it: conditions in words, and neither `reason` nor `pending_by`.
fn of_shape_eight(file: &[u8]) -> Vec<u8> {
  edited(
    &of_shape_nine(file),
    "ALTER TABLE memories ADD COLUMN recall_condition TEXT; ALTER TABLE memories ADD COLUMN release_condition TEXT; \
     UPDATE brain_file SET shape = 8;",
  )
}

/// The file as a shape-7 brain wrote it: as one of shape 8, and no `schedule`.
fn of_shape_seven(file: &[u8]) -> Vec<u8> {
  edited(
    &of_shape_eight(file),
    "ALTER TABLE memories DROP COLUMN schedule; UPDATE brain_file SET shape = 7;",
  )
}

/// The file changed by this SQL, worked on under a name no other call takes.
fn edited(file: &[u8], sql: &str) -> Vec<u8> {
  static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
  let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
  let path = std::env::temp_dir().join(format!("brain-edited-{}-{n}.sqlite", std::process::id()));
  std::fs::write(&path, file).unwrap();
  let database = rusqlite::Connection::open(&path).unwrap();
  database.execute_batch(sql).unwrap();
  database.close().unwrap();
  let changed = std::fs::read(&path).unwrap();
  std::fs::remove_file(&path).unwrap();
  changed
}
