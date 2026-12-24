//! The units that call under a key (docs/boundary-api.md, 「Who may call」): a key the account service says holds
//! the relation the route asks is let in, any other is refused, the tokens still reach what they did, and the
//! relations the service declares stand inside its own namespace.

use crate::support;

use axum::http::Method;
use bmo_brain::api::callers::asked;
use bmo_brain::chain::{AccountService, Keys};
use bmo_brain_client::{BrainKind, NewBrain};
use serde_json::json;
use support::{Account, Served, TOKEN, brain_of};

async fn call(
  served: &Served,
  method: reqwest::Method,
  path: &str,
  bearer: &str,
  body: Option<serde_json::Value>,
) -> u16 {
  let mut request = reqwest::Client::new()
    .request(method, format!("{}{path}", served.base))
    .bearer_auth(bearer);

  if let Some(body) = body {
    request = request.json(&body);
  }

  request.send().await.unwrap().status().as_u16()
}

fn declaration(holder: &str) -> serde_json::Value {
  json!({ "heldBy": holder, "memories": [
    { "key": "when", "type": "tip", "text": "Use it so.", "recallCondition": "a situation of the unit" }
  ] })
}

#[tokio::test]
async fn a_key_the_account_service_says_holds_nothing_is_refused() {
  let account = Account::new().await;
  account.knows("key-a", "unit-a", &[]);
  let served = Served::keyed(&account.address).await;

  assert_eq!(call(&served, reqwest::Method::GET, "/brains", "key-a", None).await, 403);
  assert_eq!(call(&served, reqwest::Method::GET, "/brains", "key-unknown", None).await, 403);
  assert_eq!(call(&served, reqwest::Method::GET, "/health", "key-a", None).await, 403);
}

#[tokio::test]
async fn a_key_that_holds_the_relation_reaches_what_it_asks_and_nothing_beside() {
  let account = Account::new().await;
  account.knows("key-a", "unit-a", &["viewer brain/brain:*", "viewer brain/health:root"]);
  let served = Served::keyed(&account.address).await;

  assert_eq!(call(&served, reqwest::Method::GET, "/brains", "key-a", None).await, 200);
  assert_eq!(call(&served, reqwest::Method::GET, "/health", "key-a", None).await, 200);
  // A write asks the editor, which the key does not hold; the stand-in answers by exact pair.
  let write = json!({ "accountKey": "account-a", "agentKey": "agent-a", "kind": "agent" });
  assert_eq!(call(&served, reqwest::Method::POST, "/brains", "key-a", Some(write)).await, 403);
  let asks = account.asked();
  assert!(asks.iter().any(|ask| ask["relation"] == "editor" && ask["object"] == "brain/brain:*"));
  assert!(asks.iter().all(|ask| ask.get("for").is_none()), "the brain names no person");
}

#[tokio::test]
async fn a_key_of_one_brain_reads_its_schedules_and_neither_previews_nor_tables_holidays() {
  let account = Account::new().await;
  let served = Served::keyed(&account.address).await;
  let brain = brain_of(&served.client).await;
  let own = format!("viewer brain/brain:{brain}");
  account.knows("key-a", "unit-a", &[own.as_str()]);
  let get = reqwest::Method::GET;

  let listed = format!("/brains/{brain}/schedules");
  assert_eq!(call(&served, get.clone(), &listed, "key-a", None).await, 200);
  let other = format!("/brains/{}/schedules", brain + 1);
  assert_eq!(call(&served, get, &other, "key-a", None).await, 403);
  let change = json!({ "action": "pause", "actorName": "writer-a" });
  let path = format!("/brains/{brain}/memories/1/schedule");
  assert_eq!(call(&served, reqwest::Method::PATCH, &path, "key-a", Some(change)).await, 403);
  let preview = json!({ "schedule": { "rules": [{ "after": { "minutes": 5 } }] }, "brainId": brain });
  let posted = call(&served, reqwest::Method::POST, "/schedule-previews", "key-a", Some(preview)).await;
  assert_eq!(posted, 403);
  let days = json!({ "days": [] });
  assert_eq!(call(&served, reqwest::Method::PUT, "/holidays/KR/2090", "key-a", Some(days)).await, 403);
}

#[tokio::test]
async fn a_key_writes_the_anchors_of_its_own_unit_alone() {
  let account = Account::new().await;
  account.knows("key-a", "unit-a", &["editor brain/anchor:*"]);
  account.knows("key-b", "unit-b", &[]);
  let served = Served::keyed(&account.address).await;
  let body = json!({ "schedule": { "rules": [{ "at": ["2090-01-01T09:00"] }] } });
  let put = reqwest::Method::PUT;

  assert_eq!(
    call(&served, put.clone(), "/anchors/unit-a/one", "key-a", Some(body.clone())).await,
    200
  );
  assert_eq!(
    call(&served, put.clone(), "/anchors/unit-b/one", "key-a", Some(body.clone())).await,
    403
  );
  assert_eq!(call(&served, put, "/anchors/unit-b/one", "key-b", Some(body)).await, 403);
  assert_eq!(call(&served, reqwest::Method::DELETE, "/anchors/unit-b/one", "key-a", None).await, 403);
  let signal = json!({ "id": "one", "event": "job-ended", "at": 1 });
  assert_eq!(call(&served, reqwest::Method::POST, "/signals", "key-a", Some(signal)).await, 403);
}

#[tokio::test]
async fn a_key_stands_for_its_own_units_set_alone() {
  let account = Account::new().await;
  account.knows("key-a", "unit-a", &["editor brain/declaration:*"]);
  let served = Served::keyed(&account.address).await;
  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: Some(BrainKind::Agent),
      listed: None,
    })
    .await
    .unwrap();

  assert_eq!(
    call(&served, reqwest::Method::POST, "/declarations", "key-a", Some(declaration("unit-b"))).await,
    403
  );
  assert_eq!(call(&served, reqwest::Method::DELETE, "/holders/unit-b", "key-a", None).await, 403);
  assert!(
    call(&served, reqwest::Method::POST, "/declarations", "key-a", Some(declaration("unit-a"))).await < 300
  );
  assert_eq!(call(&served, reqwest::Method::DELETE, "/holders/unit-a", "key-a", None).await, 200);
  // The token still declares for any holder.
  assert!(
    call(&served, reqwest::Method::POST, "/declarations", TOKEN, Some(declaration("unit-b"))).await < 300
  );
}

#[tokio::test]
async fn the_channel_media_and_tool_units_declare_their_sets_and_paint_alone_reads_brains() {
  let account = Account::new().await;
  let lines = bmo_brain::chain::designed().unwrap();
  let units = ["telegram", "eye", "song", "explorer", "paint", "news", "stock-index"];

  for unit in units {
    let held: Vec<String> = lines
      .iter()
      .filter(|line| line.subject == format!("service:{unit}"))
      .flat_map(|line| {
        // The stand-in answers by exact pair, so an editor is written as the viewer it also is.
        [line.relation.as_str(), "viewer"].map(|relation| format!("{relation} {}", line.object))
      })
      .collect();
    let held: Vec<&str> = held.iter().map(String::as_str).collect();

    account.knows(&format!("key-{unit}"), unit, &held);
  }

  let served = Served::keyed(&account.address).await;
  served
    .client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-a".to_owned(),
      name: None,
      kind: Some(BrainKind::Agent),
      listed: None,
    })
    .await
    .unwrap();

  for unit in units {
    let key = format!("key-{unit}");
    let mut set = declaration(unit);
    set["memories"][0]["key"] = json!(format!("when-{unit}"));
    let said = call(&served, reqwest::Method::POST, "/declarations", &key, Some(set)).await;

    assert!(said < 300, "{unit}: {said}");

    let read = call(&served, reqwest::Method::GET, "/brains", &key, None).await;

    assert_eq!(read, if unit == "paint" { 200 } else { 403 }, "{unit}");
  }
}

#[tokio::test]
async fn a_caller_is_asked_about_under_the_brains_own_key_where_it_holds_one() {
  let account = Account::new().await;

  for key in [Some("brain-key".to_owned()), None] {
    let service = AccountService {
      address: account.address.clone(),
      token: "the-account-token".to_owned(),
      key,
    };
    Keys::over(&service).judge("key-a", "viewer", "brain/brain:*").await.unwrap();
  }

  assert_eq!(account.asked_under(), [Some("brain-key".to_owned()), None]);
}

#[tokio::test]
async fn an_account_service_that_does_not_answer_lets_no_key_in() {
  let account = Account::new().await;
  let address = account.address.clone();
  drop(account);
  let served = Served::keyed(&address).await;

  assert_eq!(call(&served, reqwest::Method::GET, "/brains", "key-a", None).await, 500);
  // The tokens never ask the account service.
  assert_eq!(call(&served, reqwest::Method::GET, "/brains", TOKEN, None).await, 200);
  assert_eq!(call(&served, reqwest::Method::GET, "/brains", "", None).await, 401);
}

#[tokio::test]
async fn a_brain_with_no_account_service_takes_the_tokens_alone() {
  let served = Served::new().await;

  assert_eq!(call(&served, reqwest::Method::GET, "/brains", "key-a", None).await, 401);
  assert_eq!(call(&served, reqwest::Method::GET, "/brains", TOKEN, None).await, 200);
}

#[test]
fn each_route_asks_the_object_of_its_kind() {
  let asks = [
    (Method::GET, "/health", "viewer", "brain/health:root"),
    (Method::GET, "/events", "viewer", "brain/stream:events"),
    (Method::GET, "/console-bundle/words", "viewer", "brain/console:bundle"),
    (Method::GET, "/console-manifest", "viewer", "brain/console:bundle"),
    (Method::POST, "/declarations", "editor", "brain/declaration:*"),
    (Method::DELETE, "/holders/unit-a", "editor", "brain/declaration:*"),
    (Method::GET, "/accounts/account-a/removal", "viewer", "brain/removal:*"),
    (Method::DELETE, "/org-units/unit-a", "editor", "brain/removal:*"),
    (Method::POST, "/room-moves", "editor", "brain/room:*"),
    (Method::POST, "/person-joins", "editor", "brain/person:*"),
    (Method::GET, "/brains", "viewer", "brain/brain:*"),
    (Method::GET, "/org-topics", "viewer", "brain/brain:*"),
    (Method::POST, "/brains/7/recall", "editor", "brain/brain:7"),
    (Method::GET, "/brains/7/memories", "viewer", "brain/brain:7"),
    (Method::PUT, "/brains/7/memories/9/fixed", "editor", "brain/brain:7"),
    (Method::DELETE, "/brains/7/memories/9/fixed", "viewer", "brain/console:bundle"),
    (Method::DELETE, "/holders/fixed", "editor", "brain/declaration:*"),
    (Method::GET, "/brains/7/schedules", "viewer", "brain/brain:7"),
    (Method::GET, "/brains/7/memories/9/schedule", "viewer", "brain/brain:7"),
    (Method::PATCH, "/brains/7/memories/9/schedule", "editor", "brain/brain:7"),
    (Method::POST, "/schedule-previews", "editor", "brain/brain:*"),
    (Method::PUT, "/holidays/KR/2090", "editor", "brain/holiday:*"),
    (Method::POST, "/signals", "editor", "brain/signal:*"),
    (Method::PUT, "/anchors/unit-a/one", "editor", "brain/anchor:*"),
    (Method::DELETE, "/anchors/unit-a/one", "editor", "brain/anchor:*"),
  ];

  for (method, path, relation, object) in asks {
    let got = asked(&method, path);
    assert_eq!((got.relation, got.object.as_str()), (relation, object), "{method} {path}");
  }
}

#[test]
fn each_unit_that_declares_a_set_is_given_the_declarations() {
  let lines = bmo_brain::chain::designed().expect("relations.toml reads");
  let need = asked(&Method::POST, "/declarations");
  let units = [
    "drive", "mail", "note", "project", "schedule", "work", "research", "review", "voice", "theater",
    "house",
  ];

  for unit in units {
    let subject = format!("service:{unit}");
    let given = lines
      .iter()
      .filter(|line| {
        line.subject == subject && line.relation == need.relation && line.object == need.object.as_str()
      })
      .count();
    assert_eq!(given, 1, "{unit} holds {given} lines on {}", need.object.as_str());
  }
}

#[test]
fn the_agency_unit_reads_the_brains_health() {
  let lines = bmo_brain::chain::designed().expect("relations.toml reads");
  let given = lines
    .iter()
    .filter(|line| line.subject == "service:agency" && line.object == "brain/health:root")
    .map(|line| line.relation.as_str())
    .collect::<Vec<_>>();
  assert_eq!(given, ["viewer"]);
}

#[test]
fn the_declared_relations_stand_inside_the_brains_own_namespace() {
  let lines = bmo_brain::chain::designed().expect("relations.toml reads");
  let objects = [
    "brain/brain:*",
    "brain/removal:*",
    "brain/room:*",
    "brain/person:*",
    "brain/signal:*",
    "brain/anchor:*",
    "brain/declaration:*",
    "brain/console:bundle",
  ];
  let relations = ["owner", "editor", "viewer", "member", "admin", "act_for"];

  assert!(!lines.is_empty());

  for line in &lines {
    assert!(line.object.starts_with("brain/"), "{} is outside the brain's namespace", line.object);
    assert!(relations.contains(&line.relation.as_str()), "{} is no relation", line.relation);
    assert!(!line.why.trim().is_empty(), "{} has no why", line.object);
    let subject_ok = line.subject == "system:root"
      || line.subject == "public:anyone"
      || line.subject == "user:*"
      || line.subject.strip_prefix("service:").is_some_and(|unit| {
        !unit.is_empty()
          && unit
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_'))
      })
      || line.subject.contains('/');
    assert!(subject_ok, "{} is no subject a declaration takes", line.subject);
    assert!(
      objects.contains(&line.object.as_str())
        || ["brain/stream:events", "brain/health:root"].contains(&line.object.as_str()),
      "{} is not an object a route asks",
      line.object
    );
  }
}
