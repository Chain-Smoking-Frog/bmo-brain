//! Recall's walk (docs/design.md, 「Recall」): a row the turn's words never name is reached across the
//! subjects of the rows they do, and never across a subject so many rows share that it stays under the walk's
//! bar; the cap on candidates cuts by the cues and never by disuse; and a search that finds nothing is
//! widened once before it is kept as a miss.

use crate::support;

use bmo_brain_client::{
  BrainClient, MissesQuery, NewBrain, NewMemory, Recall, RecallAsk, RecallPart, SimilarAsk, SubjectKey,
};
use support::{Served, labels};

/// A row about the minutes, its noun carrying a particle, and a turn asking for them with another.
const MINUTES: &str =
  "\u{d68c}\u{c758}\u{b85d}\u{c740} \u{acf5}\u{c720} \u{d3f4}\u{b354}\u{c5d0} \u{c788}\u{b2e4}.";
const ASKED: &str = "\u{d68c}\u{c758}\u{b85d}\u{c5d0}\u{c11c} \u{cc3e}\u{c544}\u{c918}";

fn subject(kind: &str, key: &str) -> SubjectKey {
  SubjectKey {
    kind: kind.to_owned(),
    key: key.to_owned(),
  }
}

fn memory(text: &str, subjects: &[SubjectKey]) -> NewMemory {
  NewMemory {
    key: None,
    kind: "note".to_owned(),
    text: text.to_owned(),
    layer_id: None,
    position: None,
    subject_ids: vec![],
    subjects: subjects.to_vec(),
    importance: Some(5),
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

async fn brain_of(client: &BrainClient) -> i64 {
  client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
    })
    .await
    .unwrap()
    .id
}

fn ask(words: &str, record: bool) -> RecallAsk {
  RecallAsk {
    room: None,
    speakers: vec![],
    words: words.to_owned(),
    subjects: vec![],
    concepts: vec![],
    session_key: None,
    session_opened_at: None,
    budget_tokens: None,
    record: Some(record),
    step: None,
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

/// Rows of the brain that say nothing the turn does, written now, each about the subject where one is given.
async fn filler(served: &Served, brain: i64, count: i64, about: Option<i64>) {
  sqlx::query(
    "WITH made AS (INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, \
     actor_name, labels, created_at) SELECT $1, 'note', 'Filler row.', 'active', 0, 1, 5, 'writer-a', '{}', \
     (extract(epoch FROM now()) * 1000)::bigint FROM generate_series(1, $2) RETURNING id) \
     INSERT INTO memory_subjects (memory_id, subject_id) SELECT id, $3 FROM made WHERE $3::bigint IS NOT NULL",
  )
  .bind(brain)
  .bind(count)
  .bind(about)
  .execute(&served.store.pool)
  .await
  .unwrap();
}

#[tokio::test]
async fn a_row_two_concept_links_from_the_turns_words_is_reached() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let (first, second) = (subject("concept", "gate-paint"), subject("concept", "barn-key"));
  let named = client
    .memory_add(brain, &memory("The launch review moves to Friday.", std::slice::from_ref(&first)))
    .await
    .unwrap();
  let one = client
    .memory_add(brain, &memory("Writer-b owns it.", &[first.clone(), second.clone()]))
    .await
    .unwrap();
  let two = client
    .memory_add(brain, &memory("The cellar opens at nine.", std::slice::from_ref(&second)))
    .await
    .unwrap();
  filler(&served, brain, 600, None).await;
  let recall = client.recall(brain, &ask("launch review", false)).await.unwrap();
  assert_eq!(searched(&recall), [named.id, one.id, two.id], "{:?}", recall.chosen);
  let active: Vec<f64> = recall.chosen.iter().map(|c| c.activation.unwrap()).collect();
  assert!(active[0] > active[1] && active[1] > active[2], "{active:?}");
  assert_eq!(recall.chosen[2].score, 0.0);
}

#[tokio::test]
async fn a_row_reached_only_through_a_hub_room_is_not() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let named = client
    .memory_add(brain, &memory("The launch review moves to Friday.", std::slice::from_ref(&room)))
    .await
    .unwrap();
  // Past one over epsilon rows, the room's degree keeps it under the bar whatever reaches it.
  filler(&served, brain, 10_001, Some(named.subjects[0].id)).await;
  let recall = client.recall(brain, &ask("launch review", false)).await.unwrap();
  assert_eq!(searched(&recall), [named.id], "{:?}", recall.chosen);
}

#[tokio::test]
async fn a_row_long_unused_is_not_the_one_the_cap_on_candidates_cuts() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let unused = client.memory_add(brain, &memory("The attic home holds old maps.", &[])).await.unwrap();
  // Six hundred rows holding the common stem alone, every one of them used lately.
  sqlx::query(
    "INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, actor_name, \
     labels, created_at, hits, last_hit_at) SELECT $1, 'note', 'Home note filler words.', 'active', 0, 1, 5, \
     'writer-a', '{}', 1, 1, 5000 FROM generate_series(1, 600)",
  )
  .bind(brain)
  .execute(&served.store.pool)
  .await
  .unwrap();
  let recall = client.recall(brain, &ask("home attic", false)).await.unwrap();
  assert_eq!(searched(&recall).first(), Some(&unused.id), "{:?}", recall.chosen);
}

#[tokio::test]
async fn a_search_that_finds_nothing_is_widened_once_and_kept_as_a_miss_only_where_that_finds_nothing() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let minutes = client.memory_add(brain, &memory(MINUTES, &[])).await.unwrap();
  client.memory_add(brain, &memory("The kiln fires at dawn.", &[])).await.unwrap();
  let recall = client.recall(brain, &ask(ASKED, true)).await.unwrap();
  assert_eq!(searched(&recall), [minutes.id], "{:?}", recall.chosen);
  let alike = client
    .similar(
      brain,
      &SimilarAsk {
        text: ASKED.to_owned(),
        subjects: vec![],
        limit: None,
        as_of: None,
      },
    )
    .await
    .unwrap();
  assert_eq!(alike.iter().map(|memory| memory.id).collect::<Vec<_>>(), [minutes.id]);
  // Words sharing no beginning with any row's are widened to nothing, and the ask is kept as a miss.
  let nothing = client.recall(brain, &ask("Where are the garden tomatoes?", true)).await.unwrap();
  assert!(searched(&nothing).is_empty(), "{:?}", nothing.chosen);
  let misses = client.misses(brain, &MissesQuery::default()).await.unwrap();
  let kept: Vec<(&str, &str)> =
    misses.items.iter().map(|miss| (miss.route.as_str(), miss.words.as_str())).collect();
  assert_eq!(kept, [("recall", "Where are the garden tomatoes?")]);
  let health = client.health().await.unwrap();
  let counted: Vec<(i64, i64)> = health
    .searches
    .iter()
    .filter(|count| count.brain_id == brain)
    .map(|count| (count.asks, count.misses))
    .collect();
  assert_eq!(counted, [(3, 1)]);
}

#[test]
fn a_walk_that_could_not_end_is_refused_as_the_configuration_is_read() {
  let file = std::env::temp_dir().join(format!("bmo-brain-walk-{}.toml", std::process::id()));
  let read = |rules: &str| {
    let written = format!("listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\n[rules]\n{rules}\n");
    std::fs::write(&file, written).unwrap();
    bmo_brain::config::Config::read(&file)
  };
  assert!(read("ppr_restart = 1.0").is_ok());
  for bad in ["ppr_restart = 0.0", "ppr_restart = 1.5", "ppr_epsilon = 0.0"] {
    assert!(read(bad).is_err(), "{bad}");
  }
  std::fs::remove_file(&file).unwrap();
}

#[test]
fn a_searched_share_outside_nought_to_one_is_refused_as_the_configuration_is_read() {
  let file = std::env::temp_dir().join(format!("bmo-brain-share-{}.toml", std::process::id()));
  let read = |rules: &str| {
    let written = format!("listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\n[rules]\n{rules}\n");
    std::fs::write(&file, written).unwrap();
    bmo_brain::config::Config::read(&file)
  };
  assert!(read("searched_share = 0.0").is_ok());
  for bad in ["searched_share = -0.1", "searched_share = 1.5"] {
    assert!(read(bad).is_err(), "{bad}");
  }
  std::fs::remove_file(&file).unwrap();
}
