//! A room whose number changed (docs/boundary-api.md, 「Moving a room」): every brain names the new number, a person
//! keyed by the old one stays, a second call changes nothing, the call turned round puts everything back, and a
//! room's two subjects become one.

use crate::support;

use bmo_brain_client::{
  EventsQuery, MessageMove, NewBrain, NewMemory, NewSubject, RoomMove, RoomRows, SubjectKey,
};
use support::{CONSOLE_TOKEN, Served, labels, refused};

const OLD: i64 = 5001;
const NEW: i64 = -7002;

fn moving(from: i64, to: i64, messages: &[(i64, i64)]) -> RoomMove {
  RoomMove {
    from_room_id: from,
    to_room_id: to,
    messages: messages.iter().map(|&(from, to)| MessageMove { from, to }).collect(),
  }
}

async fn brain(served: &Served, agent: &str) -> i64 {
  let body = NewBrain {
    account_key: "account-a".to_owned(),
    agent_key: agent.to_owned(),
    name: None,
    kind: None,
  };
  served.client.brain_add(&body).await.unwrap().id
}

async fn remember(
  served: &Served,
  brain_id: i64,
  text: &str,
  about: &[(&str, i64)],
  told: &[(&str, &str)],
) -> i64 {
  let body = NewMemory {
    key: None,
    kind: "fact".to_owned(),
    text: text.to_owned(),
    layer_id: None,
    position: None,
    subject_ids: vec![],
    subjects: about
      .iter()
      .map(|(kind, key)| SubjectKey {
        kind: (*kind).to_owned(),
        key: key.to_string(),
      })
      .collect(),
    importance: None,
    valid_from: None,
    recall_condition: None,
    release_condition: None,
    status: None,
    actor_name: "writer-a".to_owned(),
    labels: labels(told),
    internal_only: None,
    shared: None,
    locked: None,
    standing: None,
    fixed: None,
  };
  served.client.memory_add(brain_id, &body).await.unwrap().id
}

/// Every subject, link and memory of the store, whole.
async fn held(served: &Served) -> String {
  sqlx::query_scalar(
    "SELECT concat_ws(E'\\n', \
       (SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM subjects s), \
       (SELECT jsonb_agg(to_jsonb(l) ORDER BY memory_id, subject_id) FROM memory_subjects l), \
       (SELECT jsonb_agg(to_jsonb(m) ORDER BY id) FROM memories m))",
  )
  .fetch_one(&served.store.pool)
  .await
  .unwrap()
}

async fn labels_of(served: &Served, memory: i64) -> serde_json::Value {
  sqlx::query_scalar("SELECT labels FROM memories WHERE id = $1")
    .bind(memory)
    .fetch_one(&served.store.pool)
    .await
    .unwrap()
}

async fn subjects_of(served: &Served, memory: i64) -> Vec<(String, String)> {
  sqlx::query_as(
    "SELECT s.type, s.key FROM memory_subjects l JOIN subjects s ON s.id = l.subject_id \
     WHERE l.memory_id = $1 ORDER BY s.type, s.key",
  )
  .bind(memory)
  .fetch_all(&served.store.pool)
  .await
  .unwrap()
}

fn pair(kind: &str, key: i64) -> (String, String) {
  (kind.to_owned(), key.to_string())
}

#[tokio::test]
async fn a_room_moves_in_every_brain_and_back_and_a_person_of_its_number_never_does() {
  let served = Served::new().await;
  let first = brain(&served, "agent-a").await;
  let second = brain(&served, "agent-b").await;
  let about = [("room", OLD), ("person", OLD)];
  let told = remember(
    &served,
    first,
    "5001 said so in rooms/5001/.",
    &about,
    &[
      ("chat_id", "5001"),
      ("message_id", "10"),
      ("set_by", "5001"),
      ("path", "rooms/5001/people/5001/sheet.md"),
    ],
  )
  .await;
  let chained =
    remember(&served, second, "Later.", &about, &[("chat_id", "5001"), ("message_id", "11")]).await;
  let numbered = remember(&served, second, "A number.", &[], &[]).await;
  sqlx::query("UPDATE memories SET labels = '{\"room\": 5001}' WHERE id = $1")
    .bind(numbered)
    .execute(&served.store.pool)
    .await
    .unwrap();
  let scoped = remember(&served, second, "Scoped.", &[], &[("scope", "[chat:5001]")]).await;
  let scopes = [("scope", "[chat:5001] and more")];
  let partly = remember(&served, second, "Scoped wider.", &[], &scopes).await;
  let elsewhere = [("chat_id", "50010"), ("message_id", "10"), ("path", "rooms/50010/a.md")];
  let other = remember(&served, first, "Another room.", &[("room", 50010)], &elsewhere).await;
  let before = held(&served).await;

  // A message's new number is another's old one.
  let there = served.client.room_move(&moving(OLD, NEW, &[(10, 11), (11, 12)])).await.unwrap().moved;
  let all = RoomRows {
    subjects: 2,
    subject_links: 0,
    memories: 4,
  };
  assert_eq!(there, all);
  assert_eq!(
    labels_of(&served, told).await,
    serde_json::json!({
      "chat_id": "-7002", "message_id": "11", "set_by": "5001", "path": "rooms/-7002/people/5001/sheet.md",
    })
  );
  assert_eq!(subjects_of(&served, told).await, vec![pair("person", OLD), pair("room", NEW)]);
  assert_eq!(labels_of(&served, chained).await["message_id"], "12");
  assert_eq!(labels_of(&served, numbered).await, serde_json::json!({ "room": -7002 }));
  assert_eq!(labels_of(&served, scoped).await, serde_json::json!({ "scope": "[chat:-7002]" }));
  assert_eq!(labels_of(&served, partly).await, serde_json::json!(labels(&scopes)));
  assert_eq!(labels_of(&served, other).await, serde_json::json!(labels(&elsewhere)));
  let heard = served
    .client
    .events(&EventsQuery {
      kinds: Some("subject.changed".to_owned()),
      ..EventsQuery::default()
    })
    .await
    .unwrap();
  let named: Vec<_> =
    heard.items.iter().map(|event| (&event.data["brainId"], &event.data["key"])).collect();
  let key = serde_json::json!("-7002");
  assert_eq!(named, vec![(&first.into(), &key), (&second.into(), &key)]);

  let after = held(&served).await;
  let again = served.client.room_move(&moving(OLD, NEW, &[(10, 11), (11, 12)])).await.unwrap().moved;
  assert_eq!(again, RoomRows::default());
  assert_eq!(held(&served).await, after);

  let back = served.client.room_move(&moving(NEW, OLD, &[(11, 10), (12, 11)])).await.unwrap().moved;
  assert_eq!(back, all);
  assert_eq!(held(&served).await, before);
}

#[tokio::test]
async fn a_room_both_numbers_name_becomes_one_subject_with_each_memory_linked_once() {
  let served = Served::new().await;
  let id = brain(&served, "agent-a").await;
  let described = NewSubject {
    kind: "room".to_owned(),
    key: OLD.to_string(),
    description: "The quiet room.".to_owned(),
  };
  served.client.subject_add(id, &described).await.unwrap();
  let old = remember(&served, id, "Of the old.", &[("room", OLD)], &[]).await;
  let both = remember(&served, id, "Of both.", &[("room", OLD), ("room", NEW)], &[]).await;

  let moved = served.client.room_move(&moving(OLD, NEW, &[])).await.unwrap().moved;
  assert_eq!(
    moved,
    RoomRows {
      subjects: 1,
      subject_links: 2,
      memories: 0
    }
  );
  for memory in [old, both] {
    assert_eq!(subjects_of(&served, memory).await, vec![pair("room", NEW)]);
  }
  let rooms: Vec<(String, String)> = sqlx::query_as("SELECT key, description FROM subjects")
    .fetch_all(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(rooms, vec![(NEW.to_string(), "The quiet room.".to_owned())]);
}

#[tokio::test]
async fn a_move_that_names_one_room_or_one_message_twice_is_refused_and_a_long_one_is_taken() {
  let served = Served::new().await;
  let bad = (400, "bad-request".to_owned());
  assert_eq!(refused(served.client.room_move(&moving(OLD, OLD, &[])).await), bad);
  assert_eq!(refused(served.client.room_move(&moving(OLD, NEW, &[(1, 2), (1, 3)])).await), bad);
  let console = served.with_token(CONSOLE_TOKEN);
  assert_eq!(refused(console.room_move(&moving(OLD, NEW, &[])).await).0, 403);

  // Some three megabytes, past what a route takes by default.
  let id = brain(&served, "agent-a").await;
  let last = 1_000_000_000_059_999;
  let told = [("chat_id", "5001"), ("message_id", "1000000000059999")];
  let memory = remember(&served, id, "The last.", &[], &told).await;
  let long: Vec<(i64, i64)> = (last - 59_999..=last).map(|number| (number, number + 1)).collect();
  let moved = served.client.room_move(&moving(OLD, NEW, &long)).await.unwrap().moved;
  assert_eq!(moved.memories, 1);
  assert_eq!(labels_of(&served, memory).await["message_id"], "1000000000060000");
}
