//! The base and its candidates (docs/design.md, 「The base」 and 「Raising a memory to the base」;
//! docs/boundary-api.md, 「Raising candidates」 and 「Declaring the chain's kinds」): a source brain sifted by its
//! subjects, each memory left judged by a stand-in classifier, the candidates written as pending rows of the base
//! once and only once, a dry run writing nothing, and the chain's kinds as the deployment declares them.

use crate::support;

use axum::Json;
use axum::routing::post;
use bmo_brain::base::{ClassifierConfig, Judgement, Run, raise, read_answer};
use bmo_brain::chain::{GLOBAL, ORGANISATION, declaration};
use bmo_brain::store::base::{BASE_KEY, PassOver};
use bmo_brain_client::{
  BrainKind, BrainsQuery, MemoriesQuery, MemoryStatus, NewBrain, NewMemory, SubjectKey,
};
use serde_json::{Value, json};
use support::{Served, subject};

fn tip(kind: &str, text: &str, subjects: Vec<SubjectKey>) -> NewMemory {
  NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    subjects,
    actor_name: "writer-a".to_owned(),
    ..NewMemory::default()
  }
}

/// A classifier standing in for the gateway: yes where the memory's words hold "anyone", no otherwise. It takes
/// the gateway's key alone, so the brain's own is refused and the file's asked under after it.
async fn classifier(folder: &std::path::Path) -> (ClassifierConfig, tokio::task::JoinHandle<()>) {
  let app = axum::Router::new().route(
    "/v1/chat/completions",
    post(|headers: axum::http::HeaderMap, Json(ask): Json<Value>| async move {
      if headers.get("authorization").and_then(|value| value.to_str().ok())
        != Some("Bearer the-gateway-key")
      {
        return Err(axum::http::StatusCode::UNAUTHORIZED);
      }

      let words = ask["messages"][1]["content"].as_str().unwrap_or("").to_owned();
      let said = if words.contains("anyone") { "Yes, it holds for anyone." } else { "No. It is bound." };
      Ok(Json(json!({ "choices": [{ "message": { "content": said } }] })))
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
    keyed: Some(true),
    unit_key: Some("the-brain-key".to_owned()),
    model: "model-a".to_owned(),
    max_tokens: 40,
    concurrency: 2,
  };
  (config, serving)
}

#[tokio::test]
async fn a_source_is_sifted_by_subject_judged_and_raised_as_pending_rows_of_the_base_once() {
  let served = Served::new().await;
  let client = &served.client;
  let source = client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      ..NewBrain::default()
    })
    .await
    .unwrap()
    .id;
  let fits = client
    .memory_add(
      source,
      &NewMemory {
        recall_condition: Some("a formatter runs".to_owned()),
        ..tip(
          "tip",
          "Run the formatter before the linter; it fits anyone.",
          vec![subject("tool", "formatter")],
        )
      },
    )
    .await
    .unwrap();
  for memory in [
    tip(
      "check",
      "Look at the suite's log of repo-a; anyone may.",
      vec![subject("repository", "repo-a")],
    ),
    tip("tip", "Ask the member first; anyone may.", vec![subject("person", "1")]),
    tip("tip", "The room's own way; anyone may.", vec![subject("room", "7")]),
    tip("knowledge", "The own unit's port; anyone may.", vec![subject("tool", "Own-Console")]),
    tip("tip", "Restart the service on host-a.", vec![]),
    tip("fact", "The suite passed; anyone may read it.", vec![]),
  ] {
    client.memory_add(source, &memory).await.unwrap();
  }
  let folder = std::env::temp_dir().join(format!("bmo-brain-base-{}", std::process::id()));
  std::fs::create_dir_all(&folder).unwrap();
  let (config, gateway) = classifier(&folder).await;
  let run = |dry_run: bool| Run {
    from: source,
    pass_over: PassOver {
      types: vec!["repository".to_owned()],
      key_prefixes: vec!["own-".to_owned()],
    },
    limit: None,
    dry_run,
  };

  let dry = raise(&served.store, Some(&config), &run(true)).await.unwrap();
  let sifted = &dry.sifted;
  assert_eq!(
    (sifted.considered, sifted.person_or_room, sifted.by_type, sifted.by_key, sifted.raised),
    (6, 2, 1, 1, 0)
  );
  assert_eq!((dry.judged, dry.fits, dry.does_not_fit, dry.unjudged, dry.written), (2, 1, 1, 0, 0));
  assert_eq!(dry.candidates, vec![(fits.id, None)]);
  let bases = BrainsQuery {
    kind: Some(BrainKind::Org),
    account_key: Some(BASE_KEY.to_owned()),
    agent_key: Some(BASE_KEY.to_owned()),
    ..BrainsQuery::default()
  };
  assert!(client.brains(&bases).await.unwrap().items.is_empty(), "a dry run makes no base");

  let came = raise(&served.store, Some(&config), &run(false)).await.unwrap();
  assert_eq!(came.written, 1);
  let base = client.brains(&bases).await.unwrap().items[0].clone();
  assert_eq!((base.kind, base.name.as_str()), (BrainKind::Org, "base"));
  let candidates = client
    .memories(
      base.id,
      &MemoriesQuery {
        status: Some("pending".to_owned()),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap()
    .items;
  assert_eq!(candidates.len(), 1);
  let candidate = &candidates[0];
  assert_eq!(
    (candidate.status, candidate.kind.as_str(), candidate.text.as_str()),
    (MemoryStatus::Pending, "tip", fits.text.as_str())
  );
  assert_eq!(candidate.recall_condition.as_deref(), Some("a formatter runs"));
  assert_eq!((candidate.locked, candidate.internal_only, candidate.shared), (false, false, false));
  assert_eq!(candidate.labels["sourceBrainId"], source.to_string());
  assert_eq!(candidate.labels["sourceMemoryId"], fits.id.to_string());
  assert_eq!(candidate.labels["candidateModel"], "model-a");
  assert_eq!(candidate.labels["candidateReason"], "it holds for anyone.");
  assert_eq!(candidate.subjects.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(), vec!["tool"]);
  assert_eq!(client.memory(source, fits.id).await.unwrap().status, MemoryStatus::Active);

  // A memory already raised is passed over, whatever became of its candidate.
  let again = raise(&served.store, Some(&config), &run(false)).await.unwrap();
  assert_eq!((again.sifted.raised, again.written), (1, 0));

  // With no classifier nothing is judged.
  let unjudged = raise(&served.store, None, &run(true)).await.unwrap();
  assert_eq!((unjudged.judged, unjudged.unjudged), (0, 1));
  gateway.abort();
  let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn an_answer_is_read_by_its_first_word() {
  assert_eq!(read_answer("Yes. It holds anywhere."), Judgement::Fits("It holds anywhere.".to_owned()));
  assert_eq!(read_answer("  no, bound to one host"), Judgement::DoesNotFit);
  assert!(matches!(read_answer("Perhaps."), Judgement::Unjudged(_)));
}

#[test]
fn the_chain_kinds_are_narrowing_flags_read_by_default_at_the_platform_and_units() {
  for key in [GLOBAL, ORGANISATION] {
    let declared = declaration(key, "What it says.");
    assert_eq!(declared["key"], key);
    assert_eq!(declared["declaredBy"], "brain");
    assert_eq!(
      (declared["shape"].as_str(), declared["mode"].as_str()),
      (Some("flag"), Some("narrowing"))
    );
    assert_eq!(declared["default"], json!(true));
    assert_eq!(declared["levels"], json!(["platform", "unit"]));
    assert_eq!(declared["unitPermission"], "manage");
  }
}

#[test]
fn a_keyed_gateway_setting_reads_the_brain_s_key_from_the_data_root() {
  let root = &std::env::temp_dir().join(format!("bmo-brain-keyed-{}", std::process::id()));
  std::fs::create_dir_all(root.join("env/identity")).unwrap();
  std::fs::write(root.join("env/identity/brain.token"), "key-brain\n").unwrap();
  let file = root.join("brain.toml");
  let written = format!(
    "listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\ndata_root = {root:?}\n\
     [embedding]\naddress = \"http://127.0.0.1:1\"\nkey_file = \"k\"\n\
     [reranker]\naddress = \"http://127.0.0.1:1\"\nkey_file = \"k\"\nkeyed = true\n\
     [classifier]\naddress = \"http://127.0.0.1:1\"\nkey_file = \"k\"\nmodel = \"m\"\nkeyed = true\n"
  );
  std::fs::write(&file, written).unwrap();

  let config = bmo_brain::config::Config::read(&file).unwrap();

  assert_eq!(config.classifier.unwrap().unit_key.as_deref(), Some("key-brain"));
  assert_eq!(config.reranker.unwrap().unit_key.as_deref(), Some("key-brain"));
  assert_eq!(config.embedding.unwrap().unit_key, None, "a setting not keyed holds no key");
  std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_rules_table_naming_an_unknown_setting_is_refused_by_that_name() {
  let file = std::env::temp_dir().join(format!("bmo-brain-rules-{}.toml", std::process::id()));
  let read = |rules: &str| {
    let written = format!("listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\n{rules}");
    std::fs::write(&file, written).unwrap();
    bmo_brain::config::Config::read(&file)
  };
  let weights = "[rules.score_reranked]\nconstant = 0.0\ncosine = 0.0\nrerank = 0.0\nspeaker = 0.0\n\
                 other_room = 0.0\nrepository = 0.0\nother_repository = 0.0\nimportance = 0.0\nage = 0.0\n\
                 needed = 0.0\npassed = 0.0\n";

  assert_eq!(read("[rules]\nrank_rows = 7\n").unwrap().rules.rank_rows, 7);
  let refused = read("[rules]\nrank_row = 7\n").unwrap_err();
  assert!(refused.contains("unknown field `rank_row`"), "{refused}");
  assert!(read(weights).is_ok());
  let refused = read(&format!("{weights}cosin = 0.0\n")).unwrap_err();
  assert!(refused.contains("unknown field `cosin`"), "{refused}");
  std::fs::remove_file(file).unwrap();
}

#[test]
fn a_setting_written_before_keyed_takes_the_brain_s_key_at_the_platforms_gateway_alone() {
  let root = &std::env::temp_dir().join(format!("bmo-brain-unsaid-keyed-{}", std::process::id()));
  std::fs::create_dir_all(root.join("env/identity")).unwrap();
  std::fs::write(root.join("env/identity/brain.token"), "key-brain\n").unwrap();
  let file = root.join("brain.toml");
  let platform = root.join("env/llm-gateway.key");
  let written = |classifier: &str| {
    format!(
      "listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\ndata_root = {root:?}\n\
       [embedding]\naddress = \"http://127.0.0.1:1\"\nkey_file = {platform:?}\n\
       [classifier]\naddress = \"http://127.0.0.1:1\"\nmodel = \"m\"\n{classifier}"
    )
  };
  let read = |classifier: &str| {
    std::fs::write(&file, written(classifier)).unwrap();
    bmo_brain::config::Config::read(&file).unwrap()
  };

  let config = read("key_file = \"elsewhere.key\"\n");

  assert_eq!(config.embedding.unwrap().unit_key.as_deref(), Some("key-brain"));
  assert_eq!(
    config.classifier.unwrap().unit_key,
    None,
    "another gateway's key file takes no key of the brain"
  );

  let said_not = read(&format!("key_file = {platform:?}\nkeyed = false\n"));

  assert_eq!(said_not.classifier.unwrap().unit_key, None, "a setting that says no holds no key");
  std::fs::remove_dir_all(root).unwrap();
}
