//! A memory's use (docs/design.md, 「Use」): every answer carries how often and when last a row was used, an
//! explicit read records a use and the screen's list does not, recall breaks a tie by the latest use, and the
//! migration lets the storage strength go and keeps the use.

use crate::support;

use bmo_brain_client::{MemoriesQuery, NewMemory};
use support::{Served, brain_of};

fn memory(kind: &str, text: &str) -> NewMemory {
  NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

#[tokio::test]
async fn an_explicit_read_records_a_use_and_a_list_that_is_none_does_not() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = client
    .memory_add(brain, &memory("fact", "The harvest starts in autumn."))
    .await
    .unwrap();
  let other = client.memory_add(brain, &memory("fact", "The well is deep.")).await.unwrap();
  // A list by status alone is no explicit read, and a read that says not to record records nothing.
  for query in [
    MemoriesQuery {
      status: Some("active".to_owned()),
      ..MemoriesQuery::default()
    },
    MemoriesQuery {
      q: Some("harvest".to_owned()),
      record: Some(false),
      ..MemoriesQuery::default()
    },
  ] {
    client.memories(brain, &query).await.unwrap();
    assert_eq!(client.memory(brain, row.id).await.unwrap().use_count, 0);
  }
  // A read by words records a use of the rows it answers, and answers them as the read left them.
  let read = client
    .memories(
      brain,
      &MemoriesQuery {
        q: Some("harvest".to_owned()),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(read.items.iter().map(|m| (m.id, m.use_count)).collect::<Vec<_>>(), [(row.id, 1)]);
  assert!(read.items[0].last_used_at.is_some());
  // A read by type is explicit too; a read of one row by its id is not.
  client
    .memories(
      brain,
      &MemoriesQuery {
        kind: Some("fact".to_owned()),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap();
  client.memory(brain, other.id).await.unwrap();
  assert_eq!(client.memory(brain, row.id).await.unwrap().use_count, 2);
  assert_eq!(client.memory(brain, other.id).await.unwrap().use_count, 1);
  // The list orders by use.
  let ordered = client
    .memories(
      brain,
      &MemoriesQuery {
        order: Some("-useCount".to_owned()),
        record: Some(false),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(ordered.items.iter().map(|m| m.id).collect::<Vec<_>>(), [row.id, other.id]);
}
