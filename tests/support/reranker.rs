//! A stand-in gateway answering the rerank route: it scores each document by the first word of its table the
//! document holds, and keeps what it was asked.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use bmo_brain::store::rerank::RerankerConfig;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

const KEY: &str = "stand-in-key";

#[derive(Clone, Default)]
struct Gate {
  scores: Arc<Mutex<Vec<(&'static str, f64)>>>,
  refusing: Arc<AtomicBool>,
  hanging: Arc<AtomicBool>,
  /// How many asks are answered before the rest are left unanswered, where one is set.
  answering: Arc<Mutex<Option<usize>>>,
  /// The wait each ask named in its header.
  patience: Arc<Mutex<Vec<String>>>,
  asked: Arc<Mutex<Vec<Value>>>,
}

async fn rerank(
  State(gate): State<Gate>,
  headers: HeaderMap,
  Json(ask): Json<Value>,
) -> (StatusCode, Json<Value>) {
  let bearer = headers.get("authorization").and_then(|value| value.to_str().ok());
  if bearer != Some(&format!("Bearer {KEY}")) {
    return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "unauthorized" })));
  }
  let patience = headers.get("x-litellm-timeout").and_then(|value| value.to_str().ok());
  gate.patience.lock().unwrap().extend(patience.map(str::to_owned));
  let asked = {
    let mut asked = gate.asked.lock().unwrap();
    asked.push(ask.clone());
    asked.len()
  };
  let past = gate.answering.lock().unwrap().is_some_and(|most| asked > most);
  if past || gate.hanging.load(Ordering::SeqCst) {
    std::future::pending::<()>().await;
  }
  if gate.refusing.load(Ordering::SeqCst) {
    return (StatusCode::BAD_REQUEST, Json(json!({ "error": { "message": "no such model" } })));
  }
  let scores = gate.scores.lock().unwrap().clone();
  let results: Vec<Value> = ask["documents"]
    .as_array()
    .into_iter()
    .flatten()
    .enumerate()
    .map(|(index, document)| {
      let document = document.as_str().unwrap_or_default();
      let score = scores.iter().find(|(word, _)| document.contains(word)).map_or(0.0, |(_, score)| *score);
      json!({ "index": index, "relevance_score": score })
    })
    .collect();
  (StatusCode::OK, Json(json!({ "results": results })))
}

/// The stand-in answering on a port of its own until the guard goes.
pub struct Reranking {
  gate: Gate,
  base: String,
  key_file: PathBuf,
  serving: JoinHandle<()>,
}

impl Reranking {
  pub async fn new() -> Reranking {
    static FILES: AtomicUsize = AtomicUsize::new(0);
    let key_file = std::env::temp_dir().join(format!(
      "bmo-brain-rerank-key-{}-{}",
      std::process::id(),
      FILES.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&key_file, format!("{KEY}\n")).unwrap();
    let gate = Gate::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new().route("/v1/rerank", post(rerank)).with_state(gate.clone());
    let serving = tokio::spawn(async move {
      axum::serve(listener, router).await.unwrap();
    });
    Reranking {
      gate,
      base,
      key_file,
      serving,
    }
  }

  pub fn config(&self) -> RerankerConfig {
    RerankerConfig {
      address: self.base.clone(),
      key_file: self.key_file.clone(),
      keyed: None,
      unit_key: None,
      model: "reranker".to_owned(),
      max_tokens: 480,
      timeout_ms: 30_000,
    }
  }

  /// The score of a document by the word it holds; a document holding none scores 0.
  pub fn score(&self, scores: &[(&'static str, f64)]) {
    *self.gate.scores.lock().unwrap() = scores.to_vec();
  }

  /// Every ask from here on refused.
  pub fn refuse(&self) {
    self.gate.refusing.store(true, Ordering::SeqCst);
  }

  /// Every ask from here on left unanswered.
  pub fn hang(&self) {
    self.gate.hanging.store(true, Ordering::SeqCst);
  }

  /// Every ask past the first `most` left unanswered.
  pub fn hang_past(&self, most: usize) {
    *self.gate.answering.lock().unwrap() = Some(most);
  }

  /// Every ask from here on answered with scores again.
  pub fn mend(&self) {
    self.gate.refusing.store(false, Ordering::SeqCst);
    self.gate.hanging.store(false, Ordering::SeqCst);
  }

  /// The wait each ask named, in order.
  pub fn patience(&self) -> Vec<String> {
    self.gate.patience.lock().unwrap().clone()
  }

  /// The bodies it was asked with, in order.
  pub fn asked(&self) -> Vec<Value> {
    self.gate.asked.lock().unwrap().clone()
  }
}

impl Drop for Reranking {
  fn drop(&mut self) {
    self.serving.abort();
    let _ = std::fs::remove_file(&self.key_file);
  }
}
