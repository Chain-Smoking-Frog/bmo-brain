//! The bearer the executable presents to the brain: the unit's key where the data root holds one, over the token
//! the environment gives (docs/boundary-api.md, 「Who may call」).

use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::get;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const TOKEN: &str = "the-brain-token";
const KEY: &str = "the-unit-key";

type Bearers = Arc<Mutex<Vec<String>>>;

/// A stand-in brain that answers every brain list with none and keeps each bearer it was called with.
async fn stand_in() -> (String, Bearers, tokio::task::JoinHandle<()>) {
  async fn brains(State(bearers): State<Bearers>, headers: HeaderMap) -> axum::Json<Value> {
    let bearer = headers
      .get("authorization")
      .and_then(|value| value.to_str().ok())
      .and_then(|value| value.strip_prefix("Bearer "))
      .unwrap_or_default()
      .to_owned();

    bearers.lock().unwrap().push(bearer);

    axum::Json(json!({ "items": [], "more": false }))
  }

  let bearers = Bearers::default();
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let app = Router::new().route("/brains", get(brains)).with_state(bearers.clone());
  let serving = tokio::spawn(async move {
    axum::serve(listener, app).await.unwrap();
  });
  (base, bearers, serving)
}

/// A data root of this test's own, holding the unit's key file.
struct DataRoot(std::path::PathBuf);

impl DataRoot {
  fn new() -> Self {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("memory-key");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("env/identity")).unwrap();
    std::fs::write(root.join(brain_tool_session::KEY_FILE), format!("{KEY}\n")).unwrap();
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
    "entry": "bmo/memory_list",
    "arguments": {},
    "session": {
      "holderName": "agent-a",
      "namespaces": ["bmo"],
      "capabilities": ["room.tools"],
      "variables": { "BMO_TURN_AGENT": "agent-a", "BMO_DATA_DIR": root.0.to_string_lossy() },
    },
  });
  let mut child = Command::new(env!("CARGO_BIN_EXE_memory-tool"))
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
  let (base, bearers, serving) = stand_in().await;
  let root = DataRoot::new();

  tokio::task::block_in_place(|| call(&base, &root));

  let seen = bearers.lock().unwrap().clone();
  assert!(!seen.is_empty());
  assert!(seen.iter().all(|bearer| bearer == KEY), "{seen:?}");
  serving.abort();
}
