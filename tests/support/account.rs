//! A stand-in for the account service's `POST /callers/check`: keys it knows, what each holds, and what it was asked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

#[derive(Default)]
struct Table {
  /// Each key's unit, and the `relation object` pairs it holds.
  keys: HashMap<String, (String, Vec<String>)>,
  asked: Vec<Value>,
  /// The `Caller-Key` each ask carried.
  under: Vec<Option<String>>,
}

/// The stand-in, answering on a port of its own until the guard goes.
pub struct Account {
  pub address: String,
  table: Arc<Mutex<Table>>,
  serving: JoinHandle<()>,
}

async fn check(
  State(table): State<Arc<Mutex<Table>>>,
  headers: HeaderMap,
  Json(body): Json<Value>,
) -> Json<Value> {
  let mut table = table.lock().unwrap();
  table.asked.push(body.clone());
  table.under.push(headers.get("caller-key").map(|key| key.to_str().unwrap().to_owned()));
  let key = body["key"].as_str().unwrap_or_default();
  let pair = format!(
    "{} {}",
    body["relation"].as_str().unwrap_or_default(),
    body["object"].as_str().unwrap_or_default()
  );

  Json(match table.keys.get(key) {
    Some((unit, held)) => json!({ "caller": unit, "holds": held.contains(&pair) }),
    None => json!({ "caller": null, "holds": false }),
  })
}

impl Account {
  pub async fn new() -> Self {
    let table = Arc::new(Mutex::new(Table::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route("/callers/check", post(check)).with_state(table.clone());
    let serving = tokio::spawn(async move {
      axum::serve(listener, router).await.unwrap();
    });

    Self {
      address,
      table,
      serving,
    }
  }

  /// The key belongs to `unit`, which holds each `relation object` pair.
  pub fn knows(&self, key: &str, unit: &str, held: &[&str]) {
    self
      .table
      .lock()
      .unwrap()
      .keys
      .insert(key.to_owned(), (unit.to_owned(), held.iter().map(|pair| (*pair).to_owned()).collect()));
  }

  /// The `Caller-Key` of each ask made so far.
  pub fn asked_under(&self) -> Vec<Option<String>> {
    self.table.lock().unwrap().under.clone()
  }

  /// The asks made so far.
  pub fn asked(&self) -> Vec<Value> {
    self.table.lock().unwrap().asked.clone()
  }
}

impl Drop for Account {
  fn drop(&mut self) {
    self.serving.abort();
  }
}
