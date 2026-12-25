//! A stand-in gateway answering the chat route: of the numbered rows of a question it picks those holding one
//! of its words, the last reading of a check answerable otherwise, and it can be held, or made to refuse a
//! question holding a word.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use bmo_brain::base::ClassifierConfig;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Clone)]
struct Gate {
  needed: Arc<Mutex<Vec<&'static str>>>,
  picked: Arc<Mutex<Option<Vec<&'static str>>>>,
  refused: Arc<Mutex<Option<&'static str>>>,
  open: watch::Sender<bool>,
  asked: Arc<AtomicUsize>,
}

async fn chat(State(gate): State<Gate>, Json(ask): Json<Value>) -> (StatusCode, Json<Value>) {
  gate.asked.fetch_add(1, Ordering::SeqCst);
  let mut open = gate.open.subscribe();
  open.wait_for(|open| *open).await.ok();
  let system = (ask["messages"][0]["role"] == "system")
    .then(|| ask["messages"][0]["content"].as_str().unwrap_or_default());
  let words = ask["messages"][usize::from(system.is_some())]["content"].as_str().unwrap_or_default();
  if gate.refused.lock().unwrap().is_some_and(|word| words.contains(word)) {
    return (StatusCode::BAD_REQUEST, Json(json!({ "error": "refused" })));
  }
  let content = match system {
    Some(system) if system.contains("Sort every pair") && words.contains("garbled") => json!({}),
    Some(system) if system.contains("Sort every pair") => sorted(words),
    Some(system)
      if system.contains("situations those notes happen in")
        || system.contains("candidate situation frames") =>
    {
      json!({ "frames": [] })
    }
    Some(_) => tied(words),
    None => {
      let needed = gate.needed.lock().unwrap().clone();
      let last = words.contains("do the words above themselves show");
      match gate.picked.lock().unwrap().clone().filter(|_| last) {
        // Named in the order of the words, whatever order the rows are listed in.
        Some(picked) => {
          json!({ "needed": picked.iter().flat_map(|word| holding(words, &[word])).collect::<Vec<_>>() })
        }
        None => json!({ "needed": holding(words, &needed) }),
      }
    }
  }
  .to_string();
  (
    StatusCode::OK,
    Json(json!({ "choices": [{ "message": { "content": content }, "finish_reason": "stop" }] })),
  )
}

/// The numbers of the listed rows holding one of these words.
fn holding(question: &str, words: &[&str]) -> Vec<usize> {
  question
    .lines()
    .filter(|line| words.iter().any(|word| line.contains(word)))
    .filter_map(|line| line.split_once(". (").and_then(|(number, _)| number.parse().ok()))
    .collect()
}

/// Each pair sorted by its words: one saying `newer` is left open, one saying `another` apart, the rest the
/// same.
fn sorted(words: &str) -> Value {
  let lines: Vec<&str> = words.lines().collect();
  let (mut same, mut open) = (Vec::new(), Vec::new());
  for pair in lines.chunks(3) {
    let [number, first, second] = pair else {
      continue;
    };
    let number: usize = number.parse().unwrap();
    let says = |word: &str| first.contains(word) || second.contains(word);
    if says("newer") {
      open.push(number);
    } else if !says("another") {
      same.push(number);
    }
  }
  json!({ "same": same, "open": open })
}

/// Every memory offered tied to one matter, but one saying `nowhere` to none, and one saying `numbered` to the
/// first standing matter offered, named by its number without the mark.
fn tied(words: &str) -> Value {
  let standing = words
    .lines()
    .find_map(|line| line.strip_prefix('#')?.split_once(':').map(|(number, _)| number));
  let rows: Vec<Value> = words
    .lines()
    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    .map(|row| {
      let said = row["memory"].as_str().unwrap_or_default();
      let matters = match standing {
        _ if said.contains("nowhere") => Vec::new(),
        Some(number) if said.contains("numbered") => vec![number],
        _ => vec!["m1"],
      };
      json!({ "id": row["id"], "matters": matters })
    })
    .collect();
  json!({ "new_matters": [{ "id": "m1", "text": "Fence painting" }], "rows": rows })
}

/// The stand-in answering on a port of its own until the guard goes.
pub struct Chat {
  gate: Gate,
  base: String,
  key_file: PathBuf,
  serving: JoinHandle<()>,
}

impl Chat {
  /// The stand-in picking the rows that hold one of these words.
  pub async fn needing(needed: &[&'static str]) -> Chat {
    static FILES: AtomicUsize = AtomicUsize::new(0);
    let key_file = std::env::temp_dir().join(format!(
      "bmo-brain-chat-key-{}-{}",
      std::process::id(),
      FILES.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&key_file, "stand-in-key\n").unwrap();
    let gate = Gate {
      needed: Arc::new(Mutex::new(needed.to_vec())),
      picked: Arc::default(),
      refused: Arc::default(),
      open: watch::Sender::new(true),
      asked: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new().route("/v1/chat/completions", post(chat)).with_state(gate.clone());
    let serving = tokio::spawn(async move {
      axum::serve(listener, router).await.unwrap();
    });
    Chat {
      gate,
      base,
      key_file,
      serving,
    }
  }

  pub fn config(&self) -> ClassifierConfig {
    ClassifierConfig {
      address: self.base.clone(),
      key_file: self.key_file.clone(),
      keyed: Some(false),
      unit_key: None,
      model: "classifier".to_owned(),
      max_tokens: 400,
      concurrency: 4,
    }
  }

  /// The last reading of a check answered with the rows holding these words, in the words' order.
  pub fn picking(&self, words: &[&'static str]) {
    *self.gate.picked.lock().unwrap() = Some(words.to_vec());
  }

  /// No question answered until `release`.
  pub fn hold(&self) {
    self.gate.open.send_replace(false);
  }

  pub fn release(&self) {
    self.gate.open.send_replace(true);
  }

  /// Every question holding this word refused.
  pub fn refuse(&self, word: &'static str) {
    *self.gate.refused.lock().unwrap() = Some(word);
  }

  /// How many questions arrived.
  pub fn asked(&self) -> usize {
    self.gate.asked.load(Ordering::SeqCst)
  }
}

impl Drop for Chat {
  fn drop(&mut self) {
    self.serving.abort();
    let _ = std::fs::remove_file(&self.key_file);
  }
}
