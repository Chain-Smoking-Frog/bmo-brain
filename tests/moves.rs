//! Standing memories moved onto nodes (docs/design.md, 「Moving memories onto nodes」): a proposal keeps no line
//! naming what was not offered and writes nothing, and an applied run can be undone.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::routing::post;
use bmo_brain::base::ClassifierConfig;
use bmo_brain::nodes::{Run, propose, read_proposal};
use bmo_brain::store::moves::{Proposal, ProposedRow, ProposedSame};
use bmo_brain_client::{
  BrainClient, MemoriesQuery, MemoryMove, MemoryStatus, MemoryVersion, NewBrain, NewMemory, RecallAsk,
  SubjectKey,
};
use serde_json::{Value, json};

use crate::support;
use sqlx::{Connection, PgConnection};
use support::{Served, brain_of, locked_out, subject};

/// What the stand-in says of the memories of one ask: the fence's rows are tied, a situation row judged a rule or,
/// where it says "stands", a state; every person offered to a row is taken; a row saying "nowhere" names a matter never offered, and one memory that was not asked about is answered too.
fn tied(words: &str) -> Value {
  let rows: Vec<Value> = words
    .lines()
    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    .map(|row| {
      let said = row["memory"].as_str().unwrap_or_default();
      let matter = if said.contains("nowhere") { "m99" } else { "n1" };
      let judged = if said.contains("stands") { "state" } else { "rule" };
      let kind = if row["give_type"] == json!(true) { json!(judged) } else { Value::Null };
      let people = row.get("offered_people").cloned().unwrap_or_else(|| json!([]));
      json!({ "id": row["id"], "situations": ["s1"], "matters": [matter], "type": kind, "people": people })
    })
    .chain([json!({ "id": 987_654, "situations": ["s1"] })])
    .collect();
  json!({
    "new_matters": [{ "id": "n1", "text": "Fence painting", "phrasings": ["painting the fence"] }],
    "rows": rows,
  })
}

async fn classifier(folder: &Path) -> (ClassifierConfig, tokio::task::JoinHandle<()>) {
  let app = axum::Router::new().route(
    "/v1/chat/completions",
    post(|Json(ask): Json<Value>| async move {
      let system = ask["messages"][0]["content"].as_str().unwrap_or_default();
      let words = ask["messages"][1]["content"].as_str().unwrap_or_default();
      let said = if system.contains("situations those notes happen in") {
        json!({ "frames": ["Someone asks me to paint."] })
      } else if system.contains("candidate situation frames") {
        json!({ "frames": [{ "text": "Someone asks me to paint.", "phrasings": ["please paint"] }] })
      } else if system.contains("how things stand. Some notes") {
        let wishing: Vec<String> = words
          .lines()
          .filter_map(|line| serde_json::from_str::<Value>(line).ok())
          .filter(|row| row["note"].as_str().is_some_and(|note| note.contains("always")))
          // The model now and then writes an id as a string.
          .filter_map(|row| Some(row["id"].as_i64()?.to_string()))
          .collect();
        json!({ "standing": wishing })
      } else if system.contains("same thing") {
        // Every pair offered, each under its number.
        json!({ "same": words.lines().filter_map(|line| line.parse::<usize>().ok()).collect::<Vec<_>>() })
      } else {
        tied(words)
      };
      // One answer writes a field twice, as a model now and then does.
      let content = said.to_string().replace(r#""phrasings":["#, r#""phrasings":[],"phrasings":["#);
      Json(json!({ "choices": [{ "message": { "content": content } }] }))
    }),
  );
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = format!("http://{}", listener.local_addr().unwrap());
  let serving = tokio::spawn(async move {
    axum::serve(listener, app).await.unwrap();
  });
  let key_file = folder.join("gateway.key");
  std::fs::write(&key_file, "the-gateway-key\n").unwrap();
  let config = ClassifierConfig {
    address,
    key_file,
    keyed: None,
    unit_key: None,
    model: "model-a".to_owned(),
    max_tokens: 400,
    concurrency: 2,
  };
  (config, serving)
}

fn folder(name: &str) -> PathBuf {
  let folder = std::env::temp_dir().join(format!("bmo-brain-moves-{name}-{}", std::process::id()));
  std::fs::create_dir_all(&folder).unwrap();
  let _ = std::fs::remove_file(folder.join("proposal.jsonl"));
  folder
}

async fn added(client: &BrainClient, brain: i64, kind: &str, text: &str, about: Vec<SubjectKey>) -> i64 {
  let memory = NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    subjects: about,
    recall_condition: ["rule", "situation"]
      .contains(&kind)
      .then(|| "someone wants the fence painted".to_owned()),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  client.memory_add(brain, &memory).await.unwrap().id
}

/// Every live memory's id, type, words, ties and subjects.
async fn standing(client: &BrainClient, brain: i64) -> Vec<(i64, String, String, Vec<i64>, Vec<i64>)> {
  let query = MemoriesQuery {
    status: Some("active".to_owned()),
    ..Default::default()
  };
  let mut rows: Vec<_> = client
    .memories(brain, &query)
    .await
    .unwrap()
    .items
    .into_iter()
    .map(|memory| {
      (
        memory.id,
        memory.kind,
        memory.text,
        memory.nodes.iter().map(|node| node.id).collect(),
        memory.subjects.iter().map(|subject| subject.id).collect(),
      )
    })
    .collect();
  rows.sort();
  rows
}

#[tokio::test]
async fn a_proposal_drops_what_was_not_offered_and_an_applied_run_is_undone_whole() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let repo = || vec![subject("repository", "repo-a")];
  let rule = added(client, brain, "situation", "Ask the colour before painting, see Job#42.", vec![]).await;
  let one = added(client, brain, "fact", "The fence paint is in the shed by the gate.", repo()).await;
  let same =
    added(client, brain, "fact", "The fence paint is in the shed by the gate today.", repo()).await;
  let half = added(client, brain, "situation", "The gate stands half painted.", vec![]).await;
  let wish = added(client, brain, "situation", "The shed stands open, so always say so.", vec![]).await;
  let lost = added(client, brain, "fact", "This one is filed nowhere.", vec![]).await;
  let before = standing(client, brain).await;

  let folder = folder("undo");
  let (config, gateway) = classifier(&folder).await;
  let out = folder.join("proposal.jsonl");
  let run = Run {
    brains: vec![brain],
    limit: None,
    own: vec![],
  };
  let came = propose(&served.store, &config, &run, &out).await.unwrap();
  assert!(came.failures.is_empty(), "{:?}", came.failures);
  assert_eq!((came.rows, came.unanswered, came.merges), (5, 1, 2));
  assert_eq!(standing(client, brain).await, before);
  let (name, proposal) = read_proposal(&out).unwrap();
  let mut rows: Vec<i64> = proposal.rows.iter().map(|row| row.memory).collect();
  rows.sort_unstable();
  assert_eq!(rows, [rule, one, same, half, wish]);
  // A run gone on with asks nothing of a row it holds a line for.
  let again = propose(&served.store, &config, &run, &out).await.unwrap();
  assert_eq!((again.rows, again.merges), (0, 0));

  // What a past ask needed of a merged row follows the merge and its undoing.
  sqlx::query(
    "INSERT INTO asks (brain_id, at, words, subject_ids, session_key, needed, passed, handed) \
     VALUES ($1, 0, 'where is the paint', '{}', 'session-a', ARRAY[$2::bigint], ARRAY[$3::bigint], '{}')",
  )
  .bind(brain)
  .bind(one)
  .bind(same)
  .execute(&served.store.pool)
  .await
  .unwrap();
  let needed = || async {
    sqlx::query_as::<_, (Vec<i64>, Vec<i64>, Option<Vec<i64>>)>("SELECT needed, passed, waiting FROM asks")
      .fetch_one(&served.store.pool)
      .await
      .unwrap()
  };

  let applied = served.store.apply_moves(&name, &proposal).await.unwrap();
  assert!(applied.failures.is_empty(), "{:?}", applied.failures);
  assert_eq!((applied.tied, applied.merged), (5, 2));
  let (kept, passed, waiting) = needed().await;
  assert_eq!((kept.len(), passed, waiting), (1, vec![], None));
  assert!(kept[0] != one && kept[0] != same);
  let moved = standing(client, brain).await;
  let ruled = moved.iter().find(|row| row.0 == rule).unwrap();
  // A situation row judged a rule keeps its type, and with it its place on every turn of its room.
  assert_eq!((ruled.1.as_str(), ruled.3.len(), ruled.4.len()), ("situation", 2, 1));
  assert_eq!(moved.iter().find(|row| row.0 == half).unwrap().1, "state");
  // One judged a state that holds a standing wish counts as a rule.
  assert_eq!(moved.iter().find(|row| row.0 == wish).unwrap().1, "situation");
  assert!(moved.iter().all(|row| row.0 != one && row.0 != same));
  assert!(moved.iter().any(|row| row.0 == lost && row.3.is_empty()));
  let twice = served.store.apply_moves(&name, &proposal).await.unwrap();
  assert_eq!((twice.nodes, twice.tied, twice.merged), (0, 0, 0));
  assert_eq!(standing(client, brain).await, moved);

  let undone = served.store.undo_moves(&name).await.unwrap();
  assert_eq!((undone.unmerged, undone.untied, undone.left), (2, 5, 0));
  assert_eq!(standing(client, brain).await, before);
  let mut restored = needed().await.0;
  restored.sort_unstable();
  assert_eq!(restored, [one, same]);
  let nodes = MemoriesQuery {
    node: Some(true),
    status: Some("active".to_owned()),
    ..Default::default()
  };
  assert!(client.memories(brain, &nodes).await.unwrap().items.is_empty());
  assert!(served.store.apply_moves(&name, &proposal).await.is_err());
  gateway.abort();
}

#[tokio::test]
async fn a_rule_or_situation_row_is_never_merged_though_judged_the_same() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let gate = || vec![subject("repository", "repo-a")];
  let shed = || vec![subject("repository", "repo-b")];
  let rule = added(client, brain, "rule", "Close the gate after painting.", gate()).await;
  let longer = added(client, brain, "fact", "Close the gate after painting the fence.", gate()).await;
  let situation = added(client, brain, "situation", "Lock the shed after painting.", shed()).await;
  let other = added(client, brain, "fact", "Lock the shed after painting the fence.", shed()).await;
  let kept = [rule, situation];
  let mut before = Vec::new();
  for id in kept {
    before.push(client.memory(brain, id).await.unwrap());
  }

  let folder = folder("kept");
  let (config, gateway) = classifier(&folder).await;
  let out = folder.join("proposal.jsonl");
  let run = Run {
    brains: vec![brain],
    limit: None,
    own: vec![],
  };
  let came = propose(&served.store, &config, &run, &out).await.unwrap();
  assert_eq!(came.merges, 0);
  let (name, mut proposal) = read_proposal(&out).unwrap();
  // A proposal that names them the same all the same merges none of them.
  let was: Vec<(i64, String)> = proposal.rows.iter().map(|row| (row.memory, row.was.clone())).collect();
  for (keep, merged) in [(longer, rule), (other, situation)] {
    let memories = was.iter().filter(|(id, _)| [keep, merged].contains(id)).cloned().collect();
    proposal.same.push(ProposedSame {
      brain,
      keep,
      memories,
    });
  }
  let applied = served.store.apply_moves(&name, &proposal).await.unwrap();
  assert_eq!((applied.merged, applied.failures.len()), (0, 2), "{:?}", applied.failures);
  for (id, stood) in kept.into_iter().zip(before) {
    let after = client.memory(brain, id).await.unwrap();
    assert_eq!(
      (after.status, after.kind, after.recall_condition),
      (stood.status, stood.kind, stood.recall_condition)
    );
  }
  gateway.abort();
}

#[tokio::test]
async fn a_situation_held_back_keeps_its_type_as_a_move_ties_it() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut held = Vec::new();
  for text in ["The gate stands half painted.", "The shed stands open."] {
    let id = added(client, brain, "situation", text, vec![]).await;
    let hold = MemoryMove {
      status: MemoryStatus::Pending,
      at: None,
      actor_name: "writer-a".to_owned(),
      reason: Some("contradicts a later rule".to_owned()),
      text: None,
      standing: None,
    };
    held.push(client.memory_move(brain, id, &hold).await.unwrap());
  }
  let rows = served.store.movable(brain, None).await.unwrap();
  let proposal = Proposal {
    rows: rows
      .iter()
      .zip(["state", "fact"])
      .map(|(row, kind)| ProposedRow {
        brain,
        memory: row.id,
        was: row.was(),
        people: vec!["person-a".to_owned()],
        kind: Some(kind.to_owned()),
        ..Default::default()
      })
      .collect(),
    ..Default::default()
  };

  let applied = served.store.apply_moves("run-a", &proposal).await.unwrap();

  assert_eq!((applied.tied, applied.failures.len()), (2, 0), "{:?}", applied.failures);
  for before in held {
    let after = client.memory(brain, before.id).await.unwrap();
    assert_eq!(after.subjects.len(), 1);
    assert_eq!(
      (after.kind, after.status, after.pending_by),
      ("situation".to_owned(), MemoryStatus::Pending, before.pending_by)
    );
  }
}

#[tokio::test]
async fn a_proposal_ties_a_person_only_to_words_that_name_them_and_never_the_agent_itself() {
  let served = Served::new().await;
  let client = &served.client;
  let agent = NewBrain {
    account_key: "account-a".to_owned(),
    agent_key: "agent-a".to_owned(),
    name: Some("agent-b".to_owned()),
    kind: None,
    listed: None,
  };
  let brain = client.brain_add(&agent).await.unwrap().id;
  let names = [
    ("person-qa", "QA"),
    ("person-garam", "가람"),
    ("person-own", "Agent-B"),
    ("person-said", "Bori"),
  ];
  for (key, name) in names {
    added(client, brain, "name", name, vec![subject("person", key)]).await;
  }
  let rows = [
    ("Patch GHSA-qa58-7h65 before painting.", vec![]),
    ("가람이형이 wants the gate painted.", vec!["person-garam"]),
    ("Restart agent-b/app-web after painting.", vec![]),
    ("Tell agent-b when the fence is done.", vec![]),
    ("Bori checks the paint.", vec![]),
  ];
  let mut expected = Vec::new();
  for (text, people) in rows {
    expected.push((added(client, brain, "rule", text, vec![]).await, people));
  }
  expected.sort();

  let folder = folder("people");
  let (config, gateway) = classifier(&folder).await;
  let out = folder.join("proposal.jsonl");
  let mut run = Run {
    brains: vec![brain],
    limit: None,
    own: vec!["person-nobody".to_owned()],
  };
  let came = propose(&served.store, &config, &run, &out).await.unwrap();
  assert_eq!((came.failures.len(), came.rows), (1, 0), "{:?}", came.failures);

  run.own = vec!["person-said".to_owned()];
  let came = propose(&served.store, &config, &run, &out).await.unwrap();
  assert!(came.failures.is_empty(), "{:?}", came.failures);
  let (_, proposal) = read_proposal(&out).unwrap();
  let mut tied: Vec<(i64, Vec<&str>)> = proposal
    .rows
    .iter()
    .map(|row| (row.memory, row.people.iter().map(String::as_str).collect()))
    .collect();
  tied.sort();
  assert_eq!(tied, expected);
  gateway.abort();
}

/// Two rows of the brain merged as one by the run `run-a`: the merged row.
async fn merged_row(served: &Served, brain: i64) -> i64 {
  let client = &served.client;
  let one = added(client, brain, "fact", "The fence paint is in the shed.", vec![]).await;
  added(client, brain, "fact", "The fence paint is in the shed today.", vec![]).await;
  let rows = served.store.movable(brain, None).await.unwrap();
  let proposal = Proposal {
    same: vec![ProposedSame {
      brain,
      keep: one,
      memories: rows.iter().map(|row| (row.id, row.was())).collect(),
    }],
    ..Default::default()
  };
  let applied = served.store.apply_moves("run-a", &proposal).await.unwrap();
  assert_eq!((applied.merged, applied.failures.len()), (2, 0), "{:?}", applied.failures);
  standing(client, brain).await[0].0
}

#[tokio::test]
async fn an_undo_leaves_a_merged_row_worded_anew_as_it_began_alone_live() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let merged = merged_row(&served, brain).await;
  let mut holding = PgConnection::connect(&served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; LOCK TABLE order_verdicts IN SHARE MODE")
    .execute(&mut holding)
    .await
    .unwrap();

  let anew = MemoryVersion {
    text: Some("The fence paint is in the barn.".to_owned()),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  // The version is written and not yet kept as the undo reads the merged row.
  let undone = async {
    locked_out(&mut watching, 1).await;
    tokio::join!(served.store.undo_moves("run-a"), async {
      locked_out(&mut watching, 2).await;
      sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
    })
  };
  let (versioned, (undone, ())) = tokio::join!(client.memory_version(brain, merged, &anew), undone);

  let undone = undone.unwrap();
  assert_eq!((undone.unmerged, undone.left), (0, 2));
  let live: Vec<i64> = standing(client, brain).await.iter().map(|row| row.0).collect();
  assert_eq!(live, [versioned.unwrap().id]);
}

#[tokio::test]
async fn an_undo_and_a_recall_handing_the_merged_row_at_once_both_go_through() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let merged = merged_row(&served, brain).await;
  let ask = |session: &str| RecallAsk {
    words: "the garden".to_owned(),
    session_key: Some(session.to_owned()),
    ..Default::default()
  };
  // The first recall writes the new row's words, which would hold the row before the ask.
  served.client.recall(brain, &ask("session-b")).await.unwrap();
  // What the reading of an ask of the session before picked: the merged row, whose lineage is its own.
  sqlx::query(
    "INSERT INTO asks (brain_id, at, words, subject_ids, session_key, needed, handed, waiting) \
     VALUES ($1, 1000, 'the gate', '{}', 'session-a', ARRAY[$2], '{}', ARRAY[$2])",
  )
  .bind(brain)
  .bind(merged)
  .execute(&served.store.pool)
  .await
  .unwrap();
  let mut holding = PgConnection::connect(&served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; LOCK TABLE asks IN SHARE MODE")
    .execute(&mut holding)
    .await
    .unwrap();

  let ask = ask("session-a");
  // The recall holds the ask, and has not yet recorded a use of the row, as the undo begins.
  let undone = async {
    locked_out(&mut watching, 1).await;
    tokio::join!(served.store.undo_moves("run-a"), async {
      locked_out(&mut watching, 2).await;
      sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
    })
  };
  let (recalled, (undone, ())) = tokio::join!(served.client.recall(brain, &ask), undone);

  recalled.unwrap();
  assert_eq!(undone.unwrap().unmerged, 2);
  // An answer goes out even where its writes are lost, so the use kept shows they were not.
  let hits: i32 = sqlx::query_scalar("SELECT hits::int FROM memories WHERE id = $1")
    .bind(merged)
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(hits, 1);
}
