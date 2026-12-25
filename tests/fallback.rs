//! The call that a brain still on a release without keys refuses (docs/boundary-api.md, 「Who may call」): the key
//! first, and once more under the old token on a 401 or 403, never a third time.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{any, get};
use bmo_brain::holder::{declare_at, withdraw_at};
use bmo_brain_client::{BrainClient, BrainsQuery, ClientFailure, Declared, Withdrawn};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::time::Instant;

const KEY: &str = "secret-key-unit-a";
const OLD: &str = "secret-old-token";

/// What a stand-in brain admits and what it was called with.
#[derive(Clone)]
struct Brain {
  admits: Arc<Vec<&'static str>>,
  refuses_with: StatusCode,
  seen: Arc<Mutex<Vec<(String, usize)>>>,
}

/// A stand-in brain admitting the bearers named, refusing every other with `refuses_with`, and keeping the bearer and
/// the body length of each request it got.
async fn stand_in(
  admits: &[&'static str],
  refuses_with: StatusCode,
) -> (String, Brain, tokio::task::JoinHandle<()>) {
  stand_in_at("127.0.0.1:0", admits, refuses_with).await
}

/// As `stand_in`, listening at `address`.
async fn stand_in_at(
  address: &str,
  admits: &[&'static str],
  refuses_with: StatusCode,
) -> (String, Brain, tokio::task::JoinHandle<()>) {
  async fn answer(
    State(brain): State<Brain>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
  ) -> (StatusCode, axum::Json<Value>) {
    let bearer = headers
      .get("authorization")
      .and_then(|value| value.to_str().ok())
      .and_then(|value| value.strip_prefix("Bearer "))
      .unwrap_or_default()
      .to_owned();
    let admitted = brain.admits.contains(&bearer.as_str());

    brain.seen.lock().unwrap().push((bearer, body.len()));

    if !admitted {
      return (brain.refuses_with, axum::Json(json!({ "error": "refused", "code": "refused" })));
    }

    let path = uri.path();
    let answer = if path == "/brains" {
      json!({ "items": [], "more": false })
    } else if path == "/declarations" {
      json!(Declared::default())
    } else if path.ends_with("/injections") {
      json!({ "subjectsAdded": 0, "layersAdded": 0, "memoriesAdded": 0, "memoriesSuperseded": 0 })
    } else {
      json!(Withdrawn::default())
    };

    (StatusCode::OK, axum::Json(answer))
  }

  let brain = Brain {
    admits: Arc::new(admits.to_vec()),
    refuses_with,
    seen: Arc::default(),
  };
  let listener = TcpListener::bind(address).await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let app = Router::new()
    .route("/brains", get(answer))
    .fallback(any(answer))
    .with_state(brain.clone());

  (base, brain, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
}

fn bearers(brain: &Brain) -> Vec<String> {
  brain.seen.lock().unwrap().iter().map(|(bearer, _)| bearer.clone()).collect()
}

fn client(base: &str, fallback: Option<&str>) -> BrainClient {
  BrainClient::new(base, KEY).unwrap().with_fallback(fallback.map(str::to_owned))
}

#[tokio::test]
async fn a_brain_on_an_old_release_is_called_under_the_key_and_then_once_under_the_old_token() {
  for refusal in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
    let (base, brain, serving) = stand_in(&[OLD], refusal).await;

    client(&base, Some(OLD)).brains(&BrainsQuery::default()).await.unwrap();

    assert_eq!(bearers(&brain), [KEY, OLD]);
    serving.abort();
  }
}

#[tokio::test]
async fn a_body_is_sent_whole_under_each_try() {
  let (base, brain, serving) = stand_in(&[OLD], StatusCode::FORBIDDEN).await;

  client(&base, Some(OLD)).inject(1, vec![7; 300]).await.unwrap();

  assert_eq!(*brain.seen.lock().unwrap(), [(KEY.to_owned(), 300), (OLD.to_owned(), 300)]);
  serving.abort();
}

#[tokio::test]
async fn a_brain_taking_the_key_is_called_once() {
  let (base, brain, serving) = stand_in(&[KEY, OLD], StatusCode::FORBIDDEN).await;

  client(&base, Some(OLD)).brains(&BrainsQuery::default()).await.unwrap();

  assert_eq!(bearers(&brain), [KEY]);
  serving.abort();
}

#[tokio::test]
async fn a_refusal_of_both_credentials_stands_after_two_tries() {
  let (base, brain, serving) = stand_in(&[], StatusCode::FORBIDDEN).await;

  let failure = client(&base, Some(OLD)).brains(&BrainsQuery::default()).await.unwrap_err();

  assert!(matches!(failure, ClientFailure::Answered { status: 403, .. }), "{failure:?}");
  assert_eq!(bearers(&brain), [KEY, OLD]);
  serving.abort();
}

#[tokio::test]
async fn no_old_token_named_leaves_the_refusal_after_one_try() {
  let (base, brain, serving) = stand_in(&[OLD], StatusCode::UNAUTHORIZED).await;

  for fallback in [None, Some("")] {
    let failure = client(&base, fallback).brains(&BrainsQuery::default()).await.unwrap_err();

    assert!(matches!(failure, ClientFailure::Answered { status: 401, .. }), "{failure:?}");
  }

  assert_eq!(bearers(&brain), [KEY, KEY]);
  serving.abort();
}

#[tokio::test]
async fn an_answer_other_than_a_refusal_is_not_retried() {
  let (base, brain, serving) = stand_in(&[OLD], StatusCode::NOT_FOUND).await;

  let failure = client(&base, Some(OLD)).brains(&BrainsQuery::default()).await.unwrap_err();

  assert!(matches!(failure, ClientFailure::Answered { status: 404, .. }), "{failure:?}");
  assert_eq!(bearers(&brain), [KEY]);
  serving.abort();
}

/// A data root of this test's own: the env file naming `base` and the token, and the key of `unit-a`.
fn data_root(name: &str, base: &str) -> std::path::PathBuf {
  let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("brain-fallback-{name}"));
  let _ = std::fs::remove_dir_all(&root);
  std::fs::create_dir_all(root.join("env/identity")).unwrap();
  std::fs::write(root.join("env/brain.env"), format!("BRAIN_ADDRESS={base}\nBRAIN_TOKEN={OLD}\n")).unwrap();
  std::fs::write(root.join("env/identity/unit-a.token"), format!("{KEY}\n")).unwrap();
  root
}

#[tokio::test]
async fn the_holder_command_presents_its_key_and_then_the_token_of_the_env_file_to_an_old_brain() {
  let (base, brain, serving) = stand_in(&[OLD], StatusCode::FORBIDDEN).await;
  let root = data_root("holder", &base);
  let file = root.join("holder.toml");

  std::fs::write(
    &file,
    "held_by = \"unit-a\"\n\n[[memory]]\nkey = \"when\"\ntype = \"tip\"\ntext = \"Use it so.\"\n\
     situations = [\"a situation\"]\nalways = true\n",
  )
  .unwrap();

  let declared = declare_at(&root, &file).await;
  let withdrawn = withdraw_at(&root, "unit-a").await;

  assert_eq!(declared.code, 0, "{}", declared.line);
  assert_eq!(withdrawn.code, 0, "{}", withdrawn.line);
  assert_eq!(bearers(&brain), [KEY, OLD, KEY, OLD]);
  for line in [&declared.line, &withdrawn.line] {
    assert!(!line.contains(KEY) && !line.contains(OLD), "{line}");
  }
  serving.abort();
}

#[tokio::test]
async fn a_holder_without_a_key_calls_once_under_the_token() {
  let (base, brain, serving) = stand_in(&[], StatusCode::FORBIDDEN).await;
  let root = data_root("holder-bare", &base);

  let withdrawn = withdraw_at(&root, "unit-b").await;

  assert_eq!(withdrawn.code, 1, "{}", withdrawn.line);
  assert_eq!(bearers(&brain), [OLD]);
  assert!(!withdrawn.line.contains(OLD), "{}", withdrawn.line);
  serving.abort();
}

/// An address nothing listens at, so a call to it is refused.
async fn closed_address() -> String {
  TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().to_string()
}

#[tokio::test(start_paused = true)]
async fn a_holder_command_waits_for_a_brain_that_answers_late() {
  const DOWN: Duration = Duration::from_secs(10);

  for verb in ["declare", "withdraw"] {
    let address = closed_address().await;
    let root = data_root(&format!("late-{verb}"), &format!("http://{address}"));
    let file = root.join("holder.toml");
    std::fs::write(&file, "held_by = \"unit-a\"\n").unwrap();
    let started = Instant::now();
    let starting = tokio::spawn(async move {
      tokio::time::sleep(DOWN).await;
      stand_in_at(&address, &[KEY], StatusCode::FORBIDDEN).await
    });

    let outcome = match verb {
      "declare" => declare_at(&root, &file).await,
      _ => withdraw_at(&root, "unit-a").await,
    };

    assert_eq!(outcome.code, 0, "{}", outcome.line);
    assert!(started.elapsed() >= DOWN);
    let (_, brain, serving) = starting.await.unwrap();
    assert_eq!(bearers(&brain), [KEY]);
    serving.abort();
  }
}

#[tokio::test(start_paused = true)]
async fn a_holder_command_gives_up_on_a_brain_that_never_answers() {
  let root = data_root("never", &format!("http://{}", closed_address().await));
  let file = root.join("holder.toml");
  std::fs::write(&file, "held_by = \"unit-a\"\n").unwrap();

  for verb in ["declare", "withdraw"] {
    let started = Instant::now();

    let outcome = match verb {
      "declare" => declare_at(&root, &file).await,
      _ => withdraw_at(&root, "unit-a").await,
    };

    assert_eq!(outcome.code, 1, "{}", outcome.line);
    assert!(outcome.line.contains("the brain did not answer"), "{}", outcome.line);
    assert!(started.elapsed() >= Duration::from_secs(60));
  }
}
