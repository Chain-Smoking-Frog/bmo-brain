//! `bmo-brain health` against a stand-in service on the loopback: the brain's key is presented first, and the
//! service's token where the key is refused or cannot be judged.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use bmo_brain::config::Config;
use serde_json::{Value, json};

// A stand-in answering `/health` to `admitted` alone, any other bearer `refusal`, keeping the bearers it was sent.
async fn admitting(admitted: &'static str, refusal: u16) -> (String, Arc<Mutex<Vec<String>>>) {
  let heard = Arc::new(Mutex::new(Vec::new()));
  let keep = heard.clone();
  let app = axum::Router::new().route(
    "/health",
    get(move |headers: HeaderMap| async move {
      let given = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();

      keep.lock().unwrap().push(given.clone());

      if given != admitted {
        return Err(StatusCode::from_u16(refusal).unwrap());
      }

      Ok::<Json<Value>, StatusCode>(Json(json!({ "ready": true, "version": "9.9.9", "rules": {} })))
    }),
  );
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listener.local_addr().unwrap().to_string();

  tokio::spawn(async move { axum::serve(listener, app).await });

  (address, heard)
}

fn configured(root: &std::path::Path, listen: &str) -> Config {
  std::fs::create_dir_all(root.join("env/identity")).unwrap();
  std::fs::write(root.join("env/identity/brain.token"), "key-brain\n").unwrap();
  let file = root.join("brain.toml");
  let written =
    format!("listen = \"{listen}\"\ntoken = \"the-token\"\ndatabase = \"d\"\ndata_root = {root:?}\n");
  std::fs::write(&file, written).unwrap();

  Config::read(&file).unwrap()
}

#[tokio::test]
async fn health_is_asked_under_the_brain_s_key_and_under_the_token_where_the_key_does_not_pass() {
  for (admitted, refusal, sent) in [
    ("key-brain", 403, &["key-brain"][..]),
    ("the-token", 401, &["key-brain", "the-token"][..]),
    ("the-token", 403, &["key-brain", "the-token"][..]),
    ("the-token", 500, &["key-brain", "the-token"][..]),
  ] {
    let root = std::env::temp_dir().join(format!(
      "bmo-brain-health-{}-{refusal}-{}",
      std::process::id(),
      sent.len()
    ));
    let (listen, heard) = admitting(admitted, refusal).await;
    let config = configured(&root, &listen);

    bmo_brain::health::ask(&config).await.unwrap();

    assert_eq!(*heard.lock().unwrap(), sent, "{admitted} {refusal}");
    std::fs::remove_dir_all(root).unwrap();
  }
}
