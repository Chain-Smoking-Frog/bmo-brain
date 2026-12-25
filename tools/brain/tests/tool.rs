//! The brain's tool: its manifest held to the entries the executable answers, each entry's schema a JSON
//! Schema beside it, and the executable answering a call against a served brain (docs/boundary-api.md,
//! 「Its tool」).

use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use bmo_brain::api::{Brain, Stopping, router};
use bmo_brain::store::Store;
use bmo_brain_client::{BrainClient, MemoriesQuery, NewBrain, RecallAsk, SubjectKey};
use brain_tool::{ACTOR, ENTRIES};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;

use crate::scratch::Scratch;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const TOKEN: &str = "the-brain-token";

#[test]
fn the_manifest_declares_exactly_the_entries_the_executable_answers_each_with_a_schema_beside_it() {
  let manifest: toml::Value =
    toml::from_str(&std::fs::read_to_string(format!("{ROOT}/tool.toml")).unwrap()).unwrap();
  assert_eq!(manifest["tool"]["name"].as_str(), Some("brain"));
  assert_eq!(manifest["tool"]["protocol"].as_integer(), Some(1));
  assert_eq!(manifest["tool"]["run"].as_array().unwrap()[0].as_str(), Some("brain-tool"));
  let entries = manifest["entry"].as_array().unwrap();
  let declared: Vec<&str> = entries.iter().map(|entry| entry["name"].as_str().unwrap()).collect();
  assert_eq!(declared, ENTRIES);
  for entry in entries {
    assert_eq!(entry["namespace"].as_str(), Some("bmo"));
    assert!(
      entry["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c.as_str() == Some("room.chat"))
    );
    let schema = entry["input"].as_str().unwrap();
    let text = std::fs::read_to_string(format!("{ROOT}/{schema}")).unwrap();
    let schema: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(schema["type"].as_str(), Some("object"), "{schema}");
    assert_eq!(schema["additionalProperties"].as_bool(), Some(false), "{schema}");

    // A run working for a chat agent holds the reading and the lessons alone, each argument it is shown one the
    // entry takes.
    let name = entry["name"].as_str().unwrap();
    let lessons = entry.get("bundle").and_then(|bundle| bundle.get("brain.lessons"));

    assert_eq!(lessons.is_some(), LESSONS.contains(&name), "{name}");

    for shown in lessons.map(|form| form["shown"].as_array().unwrap().clone()).unwrap_or_default() {
      let shown = shown.as_str().unwrap();

      assert!(
        schema["properties"].get(shown).is_some(),
        "{name} shows {shown}, which it does not take"
      );
    }
  }
}

// The entries a run working for a chat agent holds.
const LESSONS: [&str; 4] = ["brain_similar", "brain_learn", "brain_list", "brain_recall"];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_working_for_a_chat_agent_reads_and_writes_that_agents_brain() {
  let served = Served::new().await;

  let supervisor = served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  // The run is a job's turn on a worker, which holds a brain of its own, working for agent-a, the supervisor
  // that ordered the job.
  let worker = served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "worker-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let session = json!({
    "holderName": "worker-a",
    "namespaces": ["bmo"],
    "capabilities": ["brain.lessons"],
    "variables": { "BMO_RUN_AGENT": "worker-a", "BMO_BRAIN_AGENT": "agent-a", "BMO_RUN_NAME": "job-1" },
  });
  let learned = called_under(
    &served,
    "brain_learn",
    json!({ "type": "tip", "text": "The suite of repo-a needs its database up first.", "source": "inferred", "concepts": ["test database"] }),
    session.clone(),
  );

  assert_eq!(learned["isError"], json!(false), "{learned}");

  let found = called_under(&served, "brain_list", json!({ "words": "database up first" }), session);
  let memories = found["structuredContent"]["memories"].as_array().unwrap();

  assert_eq!(memories.len(), 1, "{found}");

  let everything = MemoriesQuery::default();
  let in_supervisor = served.client.memories(supervisor.id, &everything).await.unwrap();
  let in_worker = served.client.memories(worker.id, &everything).await.unwrap();

  assert_eq!(in_supervisor.items.len(), 1, "the lesson lands in the supervisor's brain");
  assert!(in_worker.items.is_empty(), "the run's own brain is never written");
  let nodes = &in_supervisor.items[0].nodes;
  assert!(
    nodes.iter().any(|node| node.kind == "matter" && node.text == "test database"),
    "{nodes:?}"
  );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_recall_leaves_out_what_the_run_wrote_and_is_not_asked_where_the_record_turns_it_off() {
  let served = Served::new().await;

  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let session = |agent: &str, run: &str, loop_recall: &str| {
    json!({
      "holderName": "worker-a",
      "namespaces": ["bmo"],
      "capabilities": ["brain.lessons"],
      "variables": { "BMO_BRAIN_AGENT": agent, "BMO_RUN_NAME": run, "BMO_BRAIN_LOOP_RECALL": loop_recall },
    })
  };
  let learned = called_under(
    &served,
    "brain_learn",
    json!({ "type": "tip", "text": "The suite needs its database up.", "source": "inferred", "probe": "running the suite" }),
    session("agent-a", "job-1", "on"),
  );

  assert_eq!(learned["structuredContent"]["probe"]["found"], json!(true), "{learned}");

  let asked = json!({ "words": "running the suite", "step": true, "moment": "message" });
  let own = called_under(&served, "brain_recall", asked.clone(), session("agent-a", "job-1", "on"));

  assert_eq!(own["structuredContent"], json!({ "block": "", "chosen": [] }), "{own}");

  let other = called_under(&served, "brain_recall", asked.clone(), session("agent-a", "job-2", "on"));
  let block = other["structuredContent"]["block"].as_str().unwrap();

  assert!(block.contains("database up"), "{other}");

  // A brain asked for an agent that has none refuses, so this answer is the tool's own.
  let off = called_under(&served, "brain_recall", asked, session("agent-none", "job-3", "off"));

  assert_eq!(off["isError"], json!(false), "{off}");
  assert_eq!(off["structuredContent"], json!({ "block": "", "chosen": [] }), "{off}");

  let opening = called_under(&served, "brain_recall", json!({}), session("agent-none", "job-3", "off"));

  assert_eq!(opening["isError"], json!(true), "{opening}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_working_for_no_chat_agent_is_refused_plainly_rather_than_handed_its_own_brain() {
  let served = Served::new().await;

  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "worker-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let session = json!({
    "holderName": "worker-a",
    "namespaces": ["bmo"],
    "capabilities": ["brain.lessons"],
    "variables": { "BMO_RUN_AGENT": "worker-a", "BMO_RUN_NAME": "job-1" },
  });
  let refused = called_under(&served, "brain_list", json!({ "situation": "a suite" }), session);
  let said = refused["content"][0]["text"].as_str().unwrap_or_default();

  assert_eq!(refused["isError"], json!(true), "{refused}");
  assert!(said.starts_with("the run works for no chat agent"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fold_whose_record_names_no_run_is_refused_rather_than_keyed_by_the_agent() {
  let served = Served::new().await;

  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let session = json!({
    "holderName": "agent-a",
    "namespaces": ["bmo"],
    "capabilities": ["room.chat"],
    "variables": { "BMO_RUN_AGENT": "agent-a" },
  });
  let refused = called_under(&served, "brain_fold", json!({}), session);
  let said = refused["content"][0]["text"].as_str().unwrap_or_default();

  assert_eq!(refused["isError"], json!(true), "{refused}");
  assert!(said.contains("BMO_RUN_NAME") && said.contains("BMO_SESSION_KEY"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_key_keys_the_marks_where_the_record_names_no_run() {
  let served = Served::new().await;

  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let session = |variables: Value| {
    json!({
      "holderName": "agent-a",
      "namespaces": ["bmo"],
      "capabilities": ["room.chat"],
      "variables": variables,
    })
  };
  let unnamed = session(json!({ "BMO_RUN_AGENT": "agent-a", "BMO_RUN_NAME": "" }));
  let named = session(json!({ "BMO_RUN_AGENT": "agent-a", "BMO_RUN_NAME": "run-1" }));
  let call = |entry: &str, arguments: Value, record: &Value, key: &str| {
    let answer = called_in(&served, entry, arguments, record.clone(), &[("BMO_SESSION_KEY", key)]);
    assert_eq!(answer["isError"], json!(false), "{answer}");
    answer["structuredContent"].clone()
  };
  let step = |record: &Value, key: &str| {
    let asked = json!({ "words": "running the suite", "step": true, "moment": "message" });
    call("brain_recall", asked, record, key)["block"].as_str().unwrap().to_owned()
  };
  let learn = |text: &str, key: &str| {
    let learning =
      json!({ "type": "tip", "text": text, "source": "inferred", "probe": "running the suite" });
    call("brain_learn", learning, &unnamed, key);
  };

  learn("The suite needs its database up.", "session-z");
  assert!(step(&unnamed, "session-a").contains("database up"));
  assert_eq!(step(&unnamed, "session-a"), "");

  learn("The suite runs from the root.", "session-a");
  assert_eq!(step(&unnamed, "session-a"), "");

  assert!(step(&unnamed, "session-a:2").contains("database up"));

  call("brain_fold", json!({}), &unnamed, "session-a");
  assert!(step(&unnamed, "session-a").contains("database up"));

  // The record's run wins over the session key: the marks of the key are not its marks.
  assert!(step(&named, "session-a").contains("database up"));
  assert_eq!(step(&named, "session-b"), "");

  let empty = called_in(&served, "brain_fold", json!({}), unnamed.clone(), &[("BMO_SESSION_KEY", "")]);
  assert_eq!(empty["isError"], json!(true), "{empty}");
}

#[test]
fn a_call_reaching_no_token_is_refused_naming_it_and_the_data_root_it_could_not_find() {
  let handed = json!({
    "protocol": 1,
    "kind": "call",
    "entry": "bmo/brain_list",
    "arguments": {},
    "session": {
      "holderName": "agent-a",
      "namespaces": ["bmo"],
      "capabilities": ["room.chat"],
      "variables": { "BMO_RUN_AGENT": "agent-a", "BMO_RUN_NAME": "run-1" },
    },
  });
  let mut child = Command::new(env!("CARGO_BIN_EXE_brain-tool"))
    .env_clear()
    .env("BRAIN_ADDRESS", "http://127.0.0.1:9")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  child.stdin.take().unwrap().write_all(handed.to_string().as_bytes()).unwrap();
  let out = child.wait_with_output().unwrap();
  let refused: Value = serde_json::from_slice(&out.stdout).unwrap();
  let said = refused["content"][0]["text"].as_str().unwrap_or_default();

  assert_eq!(refused["isError"], json!(true), "{refused}");
  assert!(said.starts_with("no BRAIN_TOKEN"), "{said}");
  assert!(said.contains("neither BMO_DATA_DIR nor HOME is set"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sleep_reads_the_duplicate_candidates_and_merges_a_pair_into_one_row() {
  let served = Served::new().await;

  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  // The agent's own turn outside every room: no room in its record.
  let session = json!({
    "holderName": "agent-a",
    "namespaces": ["bmo"],
    "capabilities": ["room.chat"],
    "variables": { "BMO_RUN_AGENT": "agent-a", "BMO_RUN_NAME": "sleep-1" },
  });
  let person = json!([{ "type": "person", "key": "person:a" }]);
  for text in ["The member keeps bees behind the barn.", "The member keeps bees behind the old barn."] {
    let learned = called_under(
      &served,
      "brain_learn",
      json!({ "type": "fact", "text": text, "source": "own", "subjects": person }),
      session.clone(),
    );

    assert_eq!(learned["isError"], json!(false), "{learned}");
  }

  let found = called_under(&served, "brain_duplicates", json!({}), session.clone());
  let pairs = found["structuredContent"]["pairs"].as_array().unwrap().clone();

  assert_eq!(pairs.len(), 1, "{found}");
  assert_eq!(pairs[0]["open"], json!(false), "{found}");

  for text in ["The member sells honey at the market.", "The member sells honey at the old market."] {
    let learned = called_under(
      &served,
      "brain_learn",
      json!({ "type": "fact", "text": text, "source": "own", "subjects": person }),
      session.clone(),
    );

    assert_eq!(learned["isError"], json!(false), "{learned}");
  }

  let both = called_under(&served, "brain_duplicates", json!({}), session.clone());
  let honey = both["structuredContent"]["pairs"]
    .as_array()
    .unwrap()
    .iter()
    .find(|pair| pair["first"]["text"].as_str().unwrap().contains("honey"))
    .unwrap_or_else(|| panic!("{both}"))
    .clone();
  let apart = called_under(
    &served,
    "brain_apart",
    json!({ "pairs": [[honey["second"]["id"], honey["first"]["id"]]] }),
    session.clone(),
  );

  assert_eq!(apart["structuredContent"]["recordedCount"], json!(1), "{apart}");

  let ids = [pairs[0]["first"]["id"].clone(), pairs[0]["second"]["id"].clone()];
  let merged = called_under(
    &served,
    "brain_merge",
    json!({ "memory_ids": ids, "type": "fact", "text": "The member keeps bees behind the old barn." }),
    session.clone(),
  );

  assert_eq!(merged["isError"], json!(false), "{merged}");
  assert_eq!(merged["structuredContent"]["supersedes"].as_array().unwrap().len(), 2, "{merged}");

  let after = called_under(&served, "brain_duplicates", json!({}), session);

  assert_eq!(after["structuredContent"]["pairs"], json!([]), "{after}");
}

/// An agent's brain and its own turn outside every room, as a sleep runs.
struct Asleep {
  served: Served,
  brain: i64,
  session: Value,
}

impl Asleep {
  async fn new() -> Self {
    let served = Served::new().await;
    let brain = served
      .client
      .brain_add(&NewBrain {
        account_key: "account-a".to_owned(),
        agent_key: "agent-a".to_owned(),
        name: None,
        kind: None,
        listed: None,
      })
      .await
      .unwrap()
      .id;
    let session = json!({
      "holderName": "agent-a",
      "namespaces": ["bmo"],
      "capabilities": ["room.chat"],
      "variables": { "BMO_RUN_AGENT": "agent-a", "BMO_RUN_NAME": "sleep-1" },
    });
    Self {
      served,
      brain,
      session,
    }
  }

  fn call(&self, entry: &str, arguments: Value) -> Value {
    let answer = called_under(&self.served, entry, arguments, self.session.clone());
    assert_eq!(answer["isError"], json!(false), "{entry}: {answer}");
    answer["structuredContent"].clone()
  }

  fn refused(&self, entry: &str, arguments: Value) -> String {
    let answer = called_under(&self.served, entry, arguments, self.session.clone());
    assert_eq!(answer["isError"], json!(true), "{entry}: {answer}");
    answer["content"][0]["text"].as_str().unwrap().to_owned()
  }

  /// An order of the owner's, person:a, about room:a.
  fn order(&self, text: &str, more: Value) -> Value {
    let mut arguments = json!({
      "type": "rule", "text": text, "source": "owner",
      "subjects": [{ "type": "person", "key": "person:a" }, { "type": "room", "key": "room:a" }],
    });
    arguments.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    self.call("brain_learn", arguments)
  }

  fn conflicts(&self) -> Vec<Value> {
    self.call("brain_conflicts", json!({}))["pairs"].as_array().unwrap().clone()
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contradicting_order_is_shown_as_it_is_learned_and_held_back_with_its_reason_for_a_person_to_approve()
 {
  let asleep = Asleep::new().await;

  let first = asleep.order("Answer the lantern club in verse.", json!({}));
  assert!(first.get("relatedOrders").is_none(), "{first}");
  let reworded = asleep.order(
    "Answer the lantern club in rhymed verse.",
    json!({ "strengthens": first["written"]["id"] }),
  );
  let older = &reworded["written"]["id"];
  let second = asleep.order("Never answer the lantern club in verse.", json!({}));
  let newer = &second["written"]["id"];

  let related = second["relatedOrders"].as_array().unwrap();
  assert_eq!(related.len(), 1, "{second}");
  assert_eq!(&related[0]["id"], older, "{second}");
  let pairs = asleep.conflicts();
  assert_eq!(pairs.len(), 1, "{pairs:?}");
  assert_eq!((&pairs[0]["first"]["id"], &pairs[0]["second"]["id"]), (older, newer));
  for order in [&related[0], &pairs[0]["first"]] {
    let wordings = order["wordings"].as_array().unwrap_or_else(|| panic!("{order}"));
    let texts: Vec<&str> = wordings.iter().map(|wording| wording["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Answer the lantern club in verse.", "Answer the lantern club in rhymed verse."]);
    assert_eq!(order["givenAt"], wordings[0]["at"], "{order}");
  }

  let why = format!("contradicts {newer}");
  let held = asleep.call("brain_move", json!({ "memory_id": older, "status": "pending", "reason": why }));
  assert_eq!(held["status"], json!("pending"));
  assert_eq!(held["text"], json!("Answer the lantern club in rhymed verse."), "{held}");
  let listed = asleep.call("brain_list", json!({ "status": "pending" }));
  for row in [&held, &listed["memories"][0]] {
    assert_eq!(
      (&row["id"], &row["reason"], &row["pendingBy"]),
      (older, &json!(why), &json!(ACTOR)),
      "{row}"
    );
  }

  let refused = asleep.refused("brain_move", json!({ "memory_id": older, "status": "active" }));
  assert!(refused.contains("person at the console"), "{refused}");
  assert_eq!(asleep.conflicts(), [] as [Value; 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pair_of_live_orders_is_settled_through_the_tool_by_a_verdict_it_knows() {
  let asleep = Asleep::new().await;
  let first = asleep.order("Answer the lantern club in verse.", json!({ "fixed": true }));
  let second = asleep.order("Never answer the lantern club in verse.", json!({}));
  let pair = json!([[first["written"]["id"], second["written"]["id"]]]);

  for arguments in [json!({ "pairs": pair }), json!({ "pairs": pair, "verdict": "apart" })] {
    let refused = asleep.refused("brain_settled", arguments);
    assert!(refused.contains("together or told"), "{refused}");
  }
  assert_eq!(asleep.conflicts().len(), 1);

  let settled = asleep.call("brain_settled", json!({ "pairs": pair, "verdict": "told" }));
  assert_eq!(settled, json!({ "recordedCount": 1 }));
  assert_eq!(asleep.conflicts(), [] as [Value; 0]);

  let told = asleep.call("brain_conflicts", json!({ "verdict": "told" }));
  assert_eq!(told["pairs"][0]["first"]["id"], first["written"]["id"], "{told}");
  assert_eq!(told["pairs"][0]["reopened"], json!(false), "{told}");
  let refused = asleep.refused("brain_conflicts", json!({ "verdict": "apart" }));
  assert!(refused.contains("together or told"), "{refused}");

  // Worded anew, the order that is not fixed brings the pair back.
  let anew = asleep.order(
    "Do not answer the lantern club in verse.",
    json!({ "strengthens": second["written"]["id"] }),
  );
  let pairs = asleep.conflicts();
  assert_eq!(pairs.len(), 1, "{pairs:?}");
  assert_eq!(
    (&pairs[0]["second"]["id"], &pairs[0]["reopened"]),
    (&anew["written"]["id"], &json!(true))
  );
  assert!(pairs[0]["second"]["wordings"][0]["writtenAt"].is_i64(), "{pairs:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_left_at_a_sleep_reaches_the_owners_next_turn_and_is_no_order_of_theirs() {
  let asleep = Asleep::new().await;
  asleep.order("Answer the lantern club in verse.", json!({}));
  asleep.order("Never answer the lantern club in verse.", json!({}));
  let before = asleep.conflicts();
  let text = "Tell them: held back the order to answer the lantern club in verse.";
  let left = asleep.call(
    "brain_learn",
    json!({
      "type": "rule", "text": text, "source": "inferred", "room": "",
      "subjects": [{ "type": "person", "key": "person:a" }],
    }),
  );
  let notice = left["written"]["id"].as_i64().unwrap();

  let turn = |speaker: &str| RecallAsk {
    room: Some(SubjectKey {
      kind: "room".to_owned(),
      key: "room:b".to_owned(),
    }),
    speakers: vec![SubjectKey {
      kind: "person".to_owned(),
      key: speaker.to_owned(),
    }],
    words: "Good morning.".to_owned(),
    ..Default::default()
  };
  let theirs = asleep.served.client.recall(asleep.brain, &turn("person:a")).await.unwrap();
  let anothers = asleep.served.client.recall(asleep.brain, &turn("person:b")).await.unwrap();

  assert!(theirs.block.contains(text), "{}", theirs.block);
  assert!(!anothers.block.contains(text), "{}", anothers.block);
  assert_eq!((before.len(), asleep.conflicts()), (1, before));

  asleep.call("brain_move", json!({ "memory_id": notice, "status": "done" }));
  let after = asleep.served.client.recall(asleep.brain, &turn("person:a")).await.unwrap();
  assert!(!after.block.contains(text), "{}", after.block);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_back_order_given_again_by_its_owner_is_learned_anew_with_its_key() {
  let asleep = Asleep::new().await;
  for key in [None, Some("club-verse")] {
    let named = key.map_or(json!({}), |key| json!({ "key": key }));
    let old = asleep.order("Answer the lantern club in verse.", named.clone())["written"]["id"].clone();
    asleep.call(
      "brain_move",
      json!({ "memory_id": old, "status": "pending", "reason": "contradicts another" }),
    );

    let mut again = named;
    again["replaces"] = json!([old]);
    let learned = asleep.order("Answer the lantern club in verse again.", again);

    assert_eq!(learned["written"]["status"], json!("active"), "{learned}");
    assert_eq!(learned["invalidatedIds"], json!([old]), "{learned}");
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_written_or_fixed_through_the_tool_is_marked_and_refuses_to_be_overwritten() {
  let served = Served::new().await;

  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let learn = |arguments: Value| called(&served, "brain_learn", arguments, "agent-a", "");
  let written = |arguments: Value| learn(arguments)["structuredContent"]["written"]["id"].clone();
  let rule = written(
    json!({ "type": "tip", "text": "Members speak politely here.", "source": "owner", "fixed": true }),
  );
  let habit = written(json!({ "type": "tip", "text": "Answers are kept short.", "source": "owner" }));

  let fixed = called(&served, "brain_fix", json!({ "memory_id": habit }), "agent-a", "");

  assert_eq!(
    fixed["structuredContent"],
    json!({ "id": habit, "status": "active", "fixed": true }),
    "{fixed}"
  );

  let listed = called(&served, "brain_list", json!({ "type": "tip" }), "agent-a", "");
  let likes = called(
    &served,
    "brain_similar",
    json!({ "text": "Members speak politely here." }),
    "agent-a",
    "",
  );

  for answer in [&listed, &likes] {
    let memories = answer["structuredContent"]["memories"].as_array().unwrap();

    assert!(!memories.is_empty() && memories.iter().all(|m| m["fixed"] == json!(true)), "{answer}");
  }

  let moved = called(
    &served,
    "brain_move",
    json!({ "memory_id": rule, "status": "invalidated" }),
    "agent-a",
    "",
  );
  let replaced = learn(
    json!({ "type": "tip", "text": "Members may be curt here.", "source": "owner", "replaces": [habit] }),
  );

  for refused in [moved, replaced] {
    let said = refused["content"][0]["text"].as_str().unwrap_or_default();

    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(said.contains("409") && said.contains("is fixed"), "{said}");
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recall_asked_for_people_answers_them_with_the_step_recall_off_too() {
  let served = Served::new().await;
  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();
  let session = |switched: &str| {
    json!({
      "holderName": "agent-a",
      "namespaces": ["bmo"],
      "capabilities": ["room.chat"],
      "variables": { "BMO_RUN_CHAT": "7", "BMO_RUN_NAME": "run-1", "BMO_BRAIN_LOOP_RECALL": switched },
    })
  };
  let written = called_under(
    &served,
    "brain_learn",
    json!({ "type": "name", "text": "Call them \"Boss\".", "source": "own", "subjects": [{ "type": "person", "key": "1" }] }),
    session("on"),
  );
  assert_eq!(written["isError"], json!(false), "{written}");
  let id = written["structuredContent"]["written"]["id"].clone();

  let recall = |arguments: Value, switched: &str| {
    let answer = called_under(&served, "brain_recall", arguments, session(switched));
    assert_eq!(answer["isError"], json!(false), "{answer}");
    answer["structuredContent"].clone()
  };
  // The name was learned in the run's room, so another room reads none of it.
  let here =
    json!([{ "key": "1", "names": ["Boss"], "lines": [{ "id": id, "text": "Call them \"Boss\"." }] }]);
  let asked = json!({ "words": "greet them", "step": true, "people": true });

  assert_eq!(recall(asked.clone(), "on")["people"], here);
  assert_eq!(recall(asked, "off"), json!({ "block": "", "chosen": [], "people": here }));
  let elsewhere = json!({ "people": true, "subjects": [{ "type": "room", "key": "8" }] });
  assert_eq!(recall(elsewhere, "on")["people"], json!([]));
  assert!(recall(json!({ "words": "greet them" }), "on").get("people").is_none());
  assert_eq!(recall(json!({ "step": true }), "off"), json!({ "block": "", "chosen": [] }));
}

/// A migrated database of this test's own, served on a port of its own; the database is dropped with the guard.
struct Served {
  base: String,
  client: BrainClient,
  serving: tokio::task::JoinHandle<()>,
  _scratch: Scratch,
}

impl Served {
  async fn new() -> Self {
    let scratch = Scratch::copy().await;
    let pool = PgPoolOptions::new().max_connections(4).connect_with(scratch.options()).await.unwrap();
    let store = Store::over(pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let brain = Brain {
      store,
      token: TOKEN.to_owned(),
      console: None,
      keys: None,
      stopping: Stopping::new().1,
    };
    let serving = tokio::spawn(async move {
      axum::serve(listener, router(brain)).await.unwrap();
    });
    let client = BrainClient::new(&base, TOKEN).unwrap();
    Self {
      base,
      client,
      serving,
      _scratch: scratch,
    }
  }
}

impl Drop for Served {
  fn drop(&mut self) {
    self.serving.abort();
  }
}

/// The executable handed one call, as the host hands it, with the brain's address in its environment.
fn called(served: &Served, entry: &str, arguments: Value, agent: &str, chat: &str) -> Value {
  let session = json!({
    "holderName": agent,
    "namespaces": ["bmo"],
    "capabilities": ["room.chat"],
    "variables": { "BMO_RUN_AGENT": agent, "BMO_RUN_CHAT": chat, "BMO_RUN_NAME": "run-1" },
  });

  called_under(served, entry, arguments, session)
}

/// The executable handed one call under the session record given.
fn called_under(served: &Served, entry: &str, arguments: Value, session: Value) -> Value {
  called_in(served, entry, arguments, session, &[])
}

/// The same call, with these variables in the tool's environment too.
fn called_in(
  served: &Served,
  entry: &str,
  arguments: Value,
  session: Value,
  environment: &[(&str, &str)],
) -> Value {
  let handed = json!({
    "protocol": 1,
    "kind": "call",
    "entry": format!("bmo/{entry}"),
    "arguments": arguments,
    "session": session,
  });
  let mut child = Command::new(env!("CARGO_BIN_EXE_brain-tool"))
    .env_clear()
    .env("BRAIN_ADDRESS", &served.base)
    .env("BRAIN_TOKEN", TOKEN)
    .envs(environment.iter().copied())
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  child.stdin.take().unwrap().write_all(handed.to_string().as_bytes()).unwrap();
  let out = child.wait_with_output().unwrap();
  assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
  serde_json::from_slice(&out.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_episode_lands_in_the_brain_and_room_of_the_run_the_records_place_names() {
  let served = Served::new().await;
  let brain = served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();
  let place = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("brain-place");
  std::fs::create_dir_all(&place).unwrap();
  let run = json!({ "env": { "BMO_RUN_AGENT": "agent-a", "BMO_RUN_CHAT": "7" } });
  std::fs::write(place.join("run.json"), run.to_string()).unwrap();
  let session = json!({
    "holderName": "holder-a",
    "namespaces": ["bmo"],
    "capabilities": ["room.chat"],
    "variables": {},
    "labels": { "place": place },
  });

  let episode =
    called_under(&served, "brain_episode", json!({ "text": "I moved.", "speaker": "1" }), session);

  assert_eq!(episode["isError"], json!(false), "{episode}");
  let id = episode["structuredContent"]["memoryId"].as_i64().unwrap();
  let written = served.client.memory(brain.id, id).await.unwrap();
  assert!(
    written.subjects.iter().any(|s| s.kind == "room" && s.key == "7"),
    "{:?}",
    written.subjects
  );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_executable_writes_an_episode_and_a_learning_into_the_agents_brain() {
  let served = Served::new().await;
  let brain = served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  let episode = called(
    &served,
    "brain_episode",
    json!({ "text": "I moved to the south.", "speaker": "1", "importance": 7 }),
    "agent-a",
    "7",
  );
  assert_eq!(episode["isError"], json!(false), "{episode}");
  let id = episode["structuredContent"]["memoryId"].as_i64().unwrap();
  let written = served.client.memory(brain.id, id).await.unwrap();
  assert_eq!(
    (written.kind.as_str(), written.importance, written.actor_name.as_str()),
    ("episode", 7, ACTOR)
  );
  let keys: Vec<(String, String)> =
    written.subjects.iter().map(|s| (s.kind.clone(), s.key.clone())).collect();
  assert!(
    keys.contains(&("person".to_owned(), "1".to_owned()))
      && keys.contains(&("room".to_owned(), "7".to_owned())),
    "{keys:?}"
  );

  let learned = called(
    &served,
    "brain_learn",
    json!({ "type": "fact", "text": "The member lives in the south.", "source": "own", "subjects": [{"type": "person", "key": "1"}], "grounds": [id] }),
    "agent-a",
    "7",
  );
  assert_eq!(learned["isError"], json!(false), "{learned}");
  assert_eq!(learned["structuredContent"]["written"]["type"], json!("fact"));

  let likes = called(
    &served,
    "brain_similar",
    json!({ "text": "where does the member live", "subjects": [{"type": "person", "key": "1"}] }),
    "agent-a",
    "7",
  );
  assert_eq!(likes["structuredContent"]["memories"].as_array().unwrap().len(), 1, "{likes}");

  let listed = served
    .client
    .memories(
      brain.id,
      &MemoriesQuery {
        kind: Some("fact".to_owned()),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(listed.items.len(), 1);

  // A room given as a number links that room, not the turn's.
  let numbered = called(
    &served,
    "brain_learn",
    json!({ "type": "fact", "text": "The member keeps a boat.", "source": "own", "room": 9 }),
    "agent-a",
    "7",
  );
  assert_eq!(numbered["isError"], json!(false), "{numbered}");
  let numbered_id = numbered["structuredContent"]["written"]["id"].as_i64().unwrap();
  let written = served.client.memory(brain.id, numbered_id).await.unwrap();
  assert!(
    written.subjects.iter().any(|subject| subject.kind == "room" && subject.key == "9"),
    "{:?}",
    written.subjects
  );

  // A room given as two quote marks links no room, neither that nor the turn's.
  let quoted = called(
    &served,
    "brain_learn",
    json!({ "type": "fact", "text": "The member plays the cello.", "source": "own", "room": "\"\"" }),
    "agent-a",
    "7",
  );
  assert_eq!(quoted["isError"], json!(false), "{quoted}");
  let quoted_id = quoted["structuredContent"]["written"]["id"].as_i64().unwrap();
  let written = served.client.memory(brain.id, quoted_id).await.unwrap();
  assert!(written.subjects.iter().all(|subject| subject.kind != "room"), "{:?}", written.subjects);

  let unknown = called(&served, "brain_episode", json!({ "text": "x", "speaker": "1" }), "agent-none", "7");
  assert_eq!(unknown["isError"], json!(true), "{unknown}");
  assert!(unknown["content"][0]["text"].as_str().unwrap().contains("no brain"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_takes_the_base_in_beside_the_agents_brain_unless_the_record_turns_it_off() {
  use bmo_brain_client::{BrainKind, Labels, MemoryStatus, NewMemory, Standing};

  let served = Served::new().await;
  let own = served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();
  let base = served
    .client
    .brain_add(&NewBrain {
      account_key: "platform".to_owned(),
      agent_key: "platform".to_owned(),
      name: Some("base".to_owned()),
      kind: Some(BrainKind::Org),
      listed: None,
    })
    .await
    .unwrap();
  let shared = |text: &str, status: MemoryStatus, source: Option<i64>| {
    let mut labels = Labels::new();
    if let Some(source) = source {
      labels.insert("sourceBrainId".to_owned(), source.to_string());
    }
    NewMemory {
      kind: "tip".to_owned(),
      text: text.to_owned(),
      status: Some(status),
      actor_name: "writer-a".to_owned(),
      labels,
      internal_only: Some(false),
      standing: Some(Standing::Head),
      ..NewMemory::default()
    }
  };
  let raised = served
    .client
    .memory_add(
      base.id,
      &shared("Run the formatter before the linter.", MemoryStatus::Active, Some(999)),
    )
    .await
    .unwrap();
  // A candidate still waiting, and a memory raised from the agent's own brain, are not handed to it.
  for memory in [
    shared("Run the formatter twice.", MemoryStatus::Pending, None),
    shared("Run the formatter from the root.", MemoryStatus::Active, Some(own.id)),
  ] {
    served.client.memory_add(base.id, &memory).await.unwrap();
  }
  let learned = called(
    &served,
    "brain_learn",
    json!({ "type": "tip", "text": "Run the formatter on save.", "source": "inferred" }),
    "agent-a",
    "",
  );
  assert_eq!(learned["isError"], json!(false), "{learned}");

  let listed = called(&served, "brain_list", json!({ "words": "formatter" }), "agent-a", "");
  let ids = |answer: &Value, part: &str| -> Vec<i64> {
    answer["structuredContent"][part]
      .as_array()
      .unwrap()
      .iter()
      .map(|m| m["id"].as_i64().unwrap())
      .collect()
  };
  assert_eq!(ids(&listed, "memories").len(), 1, "{listed}");
  assert_eq!(ids(&listed, "base"), vec![raised.id], "{listed}");

  let liked = called(&served, "brain_similar", json!({ "text": "run the formatter" }), "agent-a", "");
  assert_eq!(ids(&liked, "base"), vec![raised.id], "{liked}");

  let off = json!({
    "holderName": "agent-a",
    "namespaces": ["bmo"],
    "capabilities": ["room.chat"],
    "variables": { "BMO_RUN_AGENT": "agent-a", "BMO_BRAIN_BASE": "off" },
  });
  let without = called_under(&served, "brain_list", json!({ "words": "formatter" }), off);
  assert_eq!(ids(&without, "base"), Vec::<i64>::new(), "{without}");
  assert_eq!(ids(&without, "memories").len(), 1, "{without}");
}

/// A stand-in agency pairing `agent-a` with `agent-b` of account-b; it answers 404 for every other name and keeps
/// each name it was asked for.
async fn paired() -> (u16, Asked, tokio::task::JoinHandle<()>) {
  async fn shares(
    State(asked): State<Asked>,
    Path(name): Path<String>,
    headers: HeaderMap,
  ) -> (StatusCode, axum::Json<Value>) {
    let bearer = headers.get("authorization").and_then(|value| value.to_str().ok());

    assert_eq!(bearer, Some(format!("Bearer {UNIT_KEY}").as_str()));
    asked.lock().unwrap().push(name.clone());

    if name != "agent-a" {
      return (StatusCode::NOT_FOUND, axum::Json(json!({ "code": "not-found" })));
    }

    let reads = json!([{ "name": "agent-b", "label": "B", "ownerAccount": "account-b" }]);

    (StatusCode::OK, axum::Json(json!({ "with": ["agent-b"], "reads": reads })))
  }

  let asked = Asked::default();
  let app = Router::new()
    .route("/supervisors/{name}/memory-shares", get(shares))
    .with_state(asked.clone());
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  let serving = tokio::spawn(async move {
    axum::serve(listener, app).await.unwrap();
  });

  (port, asked, serving)
}

type Asked = Arc<Mutex<Vec<String>>>;

const UNIT_KEY: &str = "the-unit-key";

/// A data root of this test's own holding the unit's key and naming the port agency answers on.
struct AgencyRoot(std::path::PathBuf);

impl AgencyRoot {
  fn new(name: &str, port: u16) -> Self {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("brain-shared-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("env/identity")).unwrap();
    std::fs::write(root.join(brain_tool_session::KEY_FILE), UNIT_KEY).unwrap();
    std::fs::write(root.join("env/agency.env"), format!("AGENCY_CONTROL_PORT={port}\n")).unwrap();
    Self(root)
  }

  fn session(&self, agent: &str, run: &str) -> Value {
    json!({
      "holderName": agent,
      "namespaces": ["bmo"],
      "capabilities": ["room.chat"],
      "variables": {
        "BMO_RUN_AGENT": agent, "BMO_RUN_CHAT": "7", "BMO_RUN_NAME": run,
        "BMO_DATA_DIR": self.0.to_string_lossy(),
      },
    })
  }
}

impl Drop for AgencyRoot {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

/// A brain of its own for the agent, holding one tip for each text, about its subjects, brought out by the words
/// `firing the kiln`.
async fn holding(served: &Served, account: &str, agent: &str, tips: &[(&str, Value)]) -> i64 {
  let brain = served
    .client
    .brain_add(&NewBrain {
      account_key: account.to_owned(),
      agent_key: agent.to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();

  for (text, subjects) in tips {
    let tip = serde_json::from_value(json!({
      "type": "tip", "text": text, "subjects": subjects,
      "actorName": "tester",
    }))
    .unwrap();

    served.client.memory_add(brain.id, &tip).await.unwrap();
  }

  brain.id
}

/// The texts of the rows an answer holds under `shared`, sorted, each said to be `agent-b`'s.
fn shared_texts(answer: &Value) -> Vec<String> {
  let rows = answer["structuredContent"]["shared"].as_array().unwrap_or_else(|| panic!("{answer}"));

  assert!(rows.iter().all(|row| row["from"] == json!("agent-b")), "{answer}");

  let mut texts: Vec<String> = rows.iter().map(|row| row["text"].as_str().unwrap().to_owned()).collect();

  texts.sort();
  texts
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_agents_memories_are_read_beside_the_agents_own_and_no_other_agents() {
  let served = Served::new().await;
  let (port, asked, serving) = paired().await;
  let root = AgencyRoot::new("paired", port);
  let room = |key: &str| json!([{ "type": "room", "key": key }]);

  holding(&served, "account-a", "agent-a", &[("Own kiln tip.", json!([]))]).await;
  holding(
    &served,
    "account-b",
    "agent-b",
    &[
      ("Paired kiln tip.", json!([{ "type": "topic", "key": "glaze" }])),
      ("Paired kiln tip of this room.", room("7")),
      ("Paired kiln tip of another room.", room("9")),
    ],
  )
  .await;
  holding(&served, "account-c", "agent-c", &[("Unpaired kiln tip.", json!([]))]).await;
  // The same agent name under another account is another agent.
  holding(&served, "account-z", "agent-b", &[("Namesake kiln tip.", json!([]))]).await;

  let both = ["Paired kiln tip of this room.", "Paired kiln tip."];
  let listed = called_under(&served, "brain_list", json!({}), root.session("agent-a", "run-1"));

  assert_eq!(shared_texts(&listed), both, "{listed}");
  assert_eq!(listed["structuredContent"]["memories"].as_array().unwrap().len(), 1, "{listed}");

  // A subject the agent's own brain holds none of is still looked up in the partner's.
  let glaze = json!({ "subject": { "type": "topic", "key": "glaze" } });
  let about = called_under(&served, "brain_list", glaze, root.session("agent-a", "run-1"));

  assert_eq!(shared_texts(&about), ["Paired kiln tip."], "{about}");
  assert_eq!(about["structuredContent"]["memories"], json!([]), "{about}");

  let nothing = json!({ "subject": { "type": "topic", "key": "clay" } });
  let none = called_under(&served, "brain_list", nothing, root.session("agent-a", "run-1"));

  assert!(shared_texts(&none).is_empty(), "{none}");

  let liked = called_under(
    &served,
    "brain_similar",
    json!({ "text": "kiln tip" }),
    root.session("agent-a", "run-1"),
  );

  assert_eq!(shared_texts(&liked), both, "{liked}");

  let words = json!({ "words": "firing the kiln" });
  let step = json!({ "words": "firing the kiln", "step": true });

  for (arguments, run) in [(&words, "run-2"), (&step, "run-3")] {
    let recalled = called_under(&served, "brain_recall", arguments.clone(), root.session("agent-a", run));
    let block = recalled["structuredContent"]["block"].as_str().unwrap();
    let (own, shared) =
      block.split_once("Shared memories of agent-b:").unwrap_or_else(|| panic!("{block}"));

    assert!(own.contains("Own kiln tip."), "{block}");
    assert!(shared.contains("Paired kiln tip of this room."), "{block}");

    for hidden in ["another room", "Unpaired", "Namesake"] {
      assert!(!block.contains(hidden), "{block}");
    }
  }

  // What the session was handed of the partner is not handed to its next step again.
  let again = called_under(&served, "brain_recall", step, root.session("agent-a", "run-3"));
  let block = again["structuredContent"]["block"].as_str().unwrap();

  assert!(!block.contains("Paired kiln tip"), "{block}");

  // A run working for agent-a reads what agent-a is paired with.
  asked.lock().unwrap().clear();

  let mut job = root.session("worker-a", "job-1");

  job["capabilities"] = json!(["brain.lessons"]);
  job["variables"]["BMO_BRAIN_AGENT"] = json!("agent-a");

  let worked = called_under(&served, "brain_list", json!({}), job);

  assert_eq!(shared_texts(&worked), both, "{worked}");
  assert_eq!(*asked.lock().unwrap(), ["agent-a"]);
  serving.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agency_answering_404_or_nothing_leaves_the_agents_own_memories_alone() {
  let served = Served::new().await;
  let (port, _, serving) = paired().await;
  // A port nothing listens on once its listener is dropped.
  let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

  holding(&served, "account-d", "agent-d", &[("Own kiln tip.", json!([]))]).await;
  holding(&served, "account-b", "agent-b", &[("Paired kiln tip.", json!([]))]).await;

  for (name, port) in [("unknown", port), ("closed", closed)] {
    let root = AgencyRoot::new(name, port);
    let listed = called_under(&served, "brain_list", json!({}), root.session("agent-d", "run-1"));

    assert!(shared_texts(&listed).is_empty(), "{listed}");
    assert_eq!(listed["structuredContent"]["memories"].as_array().unwrap().len(), 1, "{listed}");

    let recalled = called_under(
      &served,
      "brain_recall",
      json!({ "words": "firing the kiln" }),
      root.session("agent-d", name),
    );
    let block = recalled["structuredContent"]["block"].as_str().unwrap();

    assert!(block.contains("Own kiln tip.") && !block.contains("Paired"), "{recalled}");
  }

  serving.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lesson_tied_to_a_node_is_found_by_its_situation_and_a_check_walks_the_unconfirmed_first() {
  let served = Served::new().await;
  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();
  let call = |entry: &str, arguments: Value| called(&served, entry, arguments, "agent-a", "7");
  let learn = |text: &str, situation: Value| {
    call(
      "brain_learn",
      json!({ "type": "tip", "text": text, "source": "own", "situations": [situation] }),
    )
  };

  let first = learn("Ask which day first.", json!({ "text": "Someone asks me to book a room" }));
  let node = first["structuredContent"]["written"]["nodes"][0]["id"].as_i64().unwrap();
  let near = json!({ "text": "Someone asks me to book a room today" });
  let refused = learn("Ask for how long.", near);
  assert_eq!(refused["isError"], json!(true), "{refused}");
  let why = refused["content"][0]["text"].as_str().unwrap();
  assert!(why.contains(&format!("#{node} situation")), "{why}");
  let unread = call(
    "brain_learn",
    json!({ "type": "tip", "text": "Ask who comes.", "source": "own", "situations": [{ "words": "x" }] }),
  );
  assert_eq!(unread["isError"], json!(true), "{unread}");
  learn("Ask for how long.", json!({ "id": node }));
  learn("Ask who comes.", json!({ "id": node }));

  let ids = |listed: &Value| -> Vec<i64> {
    let rows = listed["structuredContent"]["memories"].as_array().unwrap();
    rows.iter().map(|row| row["id"].as_i64().unwrap()).collect()
  };
  let found = ids(&call("brain_list", json!({ "situation": "book a room", "order": "id" })));
  assert_eq!(found.len(), 3);

  let confirmed = call("brain_confirm", json!({ "memory_ids": [found[0]] }));
  assert_eq!(confirmed["structuredContent"], json!({ "recordedCount": 1 }), "{confirmed}");
  let walk = json!({ "type": "tip", "order": "lastConfirmedAt", "limit": 2 });
  let page = ids(&call("brain_list", walk.clone()));
  assert_eq!(page, found[1..]);
  let mut next = walk;
  next["after"] = json!(page[1]);
  assert_eq!(ids(&call("brain_list", next)), [found[0]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_promise_is_refused_without_a_room_and_changed_by_each_action() {
  let served = Served::new().await;
  let brain = served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap();
  let call = |entry: &str, arguments: Value| called(&served, entry, arguments, "agent-a", "5");
  let ok = |entry: &str, arguments: Value| {
    let answer = call(entry, arguments);
    assert_eq!(answer["isError"], json!(false), "{answer}");
    answer["structuredContent"].clone()
  };
  let refusal = |entry: &str, arguments: Value| {
    let answer = call(entry, arguments);
    assert_eq!(answer["isError"], json!(true), "{answer}");
    answer.to_string()
  };
  let daily = json!({ "zone": "UTC", "rules": [{ "every": { "unit": "day", "times": [{ "at": "09:00" }] },
    "start": "2090-01-01T00:00" }] });
  let mut roomed = daily.clone();
  roomed["room"] = json!(5);
  let promise = |schedule: &Value| json!({ "type": "promise", "text": "Water the plants.", "source": "own", "schedule": schedule });

  assert!(refusal("brain_learn", promise(&daily)).contains("names no room"));
  let learned = ok("brain_learn", promise(&roomed));
  let written = &learned["written"];
  assert_eq!(
    written["reading"]["turns"][0]["shown"],
    json!("Sun 2090-01-01 09:00 +00:00"),
    "{learned}"
  );
  let id = written["id"].as_i64().unwrap();
  let confirming = json!({ "type": "promise", "text": "Water the plants.", "source": "own", "schedule": roomed,
    "confirms": [id] });
  assert!(refusal("brain_learn", confirming).contains("writes no schedule"));

  let listed = ok("brain_list", json!({ "type": "promise" }));
  assert_eq!(listed["memories"][0]["nextAt"], json!("Sun 2090-01-01 09:00 +00:00"), "{listed}");
  assert_eq!(listed["memories"][0]["schedule"]["room"], json!(5));

  let previewed = ok("brain_schedule", json!({ "action": "preview", "schedule": daily }));
  assert_eq!(previewed["reading"]["turns"][1]["shown"], json!("Mon 2090-01-02 09:00 +00:00"));

  let mut id = id;
  let mut change = |mut arguments: Value| {
    arguments["memory_id"] = json!(id);
    let answer = ok("brain_schedule", arguments);
    id = answer["memoryId"].as_i64().unwrap();
    answer
  };
  let next =
    |answer: &Value| answer["reading"]["turns"][0]["shown"].as_str().unwrap_or_default().to_owned();
  assert_eq!(next(&change(json!({ "action": "skip" }))), "Mon 2090-01-02 09:00 +00:00");
  assert_eq!(
    next(&change(json!({ "action": "move", "to": "2090-01-02T15:00" }))),
    "Mon 2090-01-02 15:00 +00:00"
  );
  assert_eq!(change(json!({ "action": "pause" }))["standing"], json!("paused"));
  assert_eq!(change(json!({ "action": "resume" }))["standing"], json!("due"));

  let chain = json!({ "zone": "UTC", "room": "private",
    "rules": [{ "every": { "unit": "day", "n": 3, "from": "done" } }] });
  let chained = change(json!({ "action": "set", "schedule": chain }));
  assert!(
    chained["reading"]["words"].as_str().unwrap().contains("after the last one was done"),
    "{chained}"
  );
  assert_eq!(change(json!({ "action": "done" }))["standing"], json!("due"));
  change(json!({ "action": "remove" }));
  let kept = served.client.memory(brain.id, id).await.unwrap();
  assert_eq!((kept.text.as_str(), kept.schedule), ("Water the plants.", None));

  let unroomed = json!({ "action": "set", "memory_id": id, "schedule": daily });
  assert!(refusal("brain_schedule", unroomed).contains("names no room"));
  assert!(refusal("brain_schedule", json!({ "action": "later", "memory_id": id })).contains("action is"));
}
