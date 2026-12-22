//! The bearer the executable presents to the brain: the unit's key where the data root holds one, else the token
//! the environment gives (docs/boundary-api.md, 「Who may call」).

use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const TOKEN: &str = "the-brain-token";
const KEY: &str = "the-unit-key";

type Bearers = Arc<Mutex<Vec<String>>>;

/// What the stand-in admits and what it was called with.
#[derive(Clone)]
struct Brain {
  admits: Arc<Vec<&'static str>>,
  bearers: Bearers,
}

/// A stand-in brain that answers every brain list with none to the bearers it admits, refuses every other with 403,
/// and keeps each bearer it was called with.
async fn stand_in(admits: &[&'static str]) -> (String, Bearers, tokio::task::JoinHandle<()>) {
  async fn brains(State(brain): State<Brain>, headers: HeaderMap) -> (StatusCode, axum::Json<Value>) {
    let bearer = headers
      .get("authorization")
      .and_then(|value| value.to_str().ok())
      .and_then(|value| value.strip_prefix("Bearer "))
      .unwrap_or_default()
      .to_owned();
    let admitted = brain.admits.contains(&bearer.as_str());

    brain.bearers.lock().unwrap().push(bearer);

    if admitted {
      (StatusCode::OK, axum::Json(json!({ "items": [], "more": false })))
    } else {
      (StatusCode::FORBIDDEN, axum::Json(json!({ "error": "refused", "code": "refused" })))
    }
  }

  let bearers = Bearers::default();
  let brain = Brain {
    admits: Arc::new(admits.to_vec()),
    bearers: bearers.clone(),
  };
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let app = Router::new().route("/brains", get(brains)).with_state(brain);
  let serving = tokio::spawn(async move {
    axum::serve(listener, app).await.unwrap();
  });
  (base, bearers, serving)
}

/// A data root of this test's own, holding the key file where `key` is given.
struct DataRoot(std::path::PathBuf);

impl DataRoot {
  fn new(name: &str, key: Option<&str>) -> Self {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("brain-key-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("env/identity")).unwrap();
    if let Some(key) = key {
      std::fs::write(root.join(brain_tool_session::KEY_FILE), format!("{key}\n")).unwrap();
    }
    Self(root)
  }
}

impl Drop for DataRoot {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

/// The executable handed one call whose record names `root` as the data root, with the token in its environment.
fn call(base: &str, root: &DataRoot) -> std::process::Output {
  let handed = json!({
    "protocol": 1,
    "kind": "call",
    "entry": "bmo/brain_list",
    "arguments": {},
    "session": {
      "holderName": "agent-a",
      "namespaces": ["bmo"],
      "capabilities": ["room.chat"],
      "variables": { "BMO_TURN_AGENT": "agent-a", "BMO_DATA_DIR": root.0.to_string_lossy() },
    },
  });
  let mut child = Command::new(env!("CARGO_BIN_EXE_brain-tool"))
    .env_clear()
    .env("BRAIN_ADDRESS", base)
    .env("BRAIN_TOKEN", TOKEN)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  child.stdin.take().unwrap().write_all(handed.to_string().as_bytes()).unwrap();
  let out = child.wait_with_output().unwrap();
  assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
  out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_data_root_holding_the_units_key_has_the_executable_call_under_it() {
  let (base, bearers, serving) = stand_in(&[KEY, TOKEN]).await;
  let root = DataRoot::new("keyed", Some(KEY));

  tokio::task::block_in_place(|| call(&base, &root));

  let seen = bearers.lock().unwrap().clone();
  assert!(!seen.is_empty());
  assert!(seen.iter().all(|bearer| bearer == KEY), "{seen:?}");
  serving.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_data_root_holding_no_key_has_the_executable_call_under_the_token() {
  let (base, bearers, serving) = stand_in(&[KEY, TOKEN]).await;
  let root = DataRoot::new("bare", None);

  tokio::task::block_in_place(|| call(&base, &root));

  let seen = bearers.lock().unwrap().clone();
  assert!(!seen.is_empty());
  assert!(seen.iter().all(|bearer| bearer == TOKEN), "{seen:?}");
  serving.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_brain_on_an_old_release_is_called_under_the_key_and_then_once_under_the_token() {
  let (base, bearers, serving) = stand_in(&[TOKEN]).await;
  let root = DataRoot::new("old", Some(KEY));

  let out = tokio::task::block_in_place(|| call(&base, &root));

  let seen = bearers.lock().unwrap().clone();
  assert_eq!(seen, [KEY, TOKEN]);
  for text in [&out.stdout, &out.stderr] {
    let text = String::from_utf8_lossy(text);
    assert!(!text.contains(KEY) && !text.contains(TOKEN), "{text}");
  }
  serving.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_brain_refusing_both_is_called_twice_and_the_refusal_stands() {
  let (base, bearers, serving) = stand_in(&[]).await;
  let root = DataRoot::new("refused", Some(KEY));

  let out = tokio::task::block_in_place(|| call(&base, &root));

  let seen = bearers.lock().unwrap().clone();
  assert_eq!(seen, [KEY, TOKEN]);
  assert!(
    String::from_utf8_lossy(&out.stdout).contains("403"),
    "{}",
    String::from_utf8_lossy(&out.stdout)
  );
  serving.abort();
}
