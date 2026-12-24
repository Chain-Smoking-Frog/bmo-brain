//! A stand-in receiver with a data root naming it: it keeps the instructions posted to it and answers as it is
//! told to.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use bmo_brain::receiver::{Receiver, WAIT};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// The status that answers nothing at all.
pub const SILENT: u16 = 0;

/// The private room of sender 77, the one sender with any.
pub const PRIVATE_ROOM: i64 = 770;

#[derive(Clone)]
struct Gate {
  asked: Arc<Mutex<Vec<Value>>>,
  status: Arc<AtomicU16>,
  held: Arc<watch::Sender<bool>>,
}

async fn instructions(State(gate): State<Gate>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
  gate.asked.lock().unwrap().push(body);
  gate.held.subscribe().wait_for(|held| !held).await.unwrap();
  let status = gate.status.load(Ordering::SeqCst);
  if status == SILENT {
    std::future::pending::<()>().await;
  }

  (StatusCode::from_u16(status).unwrap(), Json(json!({ "id": 1 })))
}

async fn private_room(Path(sender): Path<i64>) -> (StatusCode, Json<Value>) {
  if sender == 77 {
    (StatusCode::OK, Json(json!({ "account": 1, "room": PRIVATE_ROOM })))
  } else {
    (StatusCode::NOT_FOUND, Json(json!({ "code": "private-room-missing" })))
  }
}

pub struct StandIn {
  gate: Gate,
  root: PathBuf,
  serving: JoinHandle<()>,
}

impl StandIn {
  pub async fn new() -> StandIn {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let gate = Gate {
      asked: Arc::default(),
      status: Arc::new(AtomicU16::new(200)),
      held: Arc::new(watch::Sender::new(false)),
    };
    let router = axum::Router::new()
      .route("/instructions", post(instructions))
      .route("/senders/{sender}/private-room", get(private_room))
      .with_state(gate.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
      axum::serve(listener, router).await.unwrap();
    });
    let number = MADE.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("brain-receiver-{}-{number}", std::process::id()));
    std::fs::create_dir_all(root.join("env")).unwrap();
    let env = format!("RECEIVER_ADDRESS={address}\nRECEIVER_TOKEN=the-receiver-token\n");
    std::fs::write(root.join("env/receiver.env"), env).unwrap();

    StandIn {
      gate,
      root,
      serving,
    }
  }

  pub fn receiver(&self) -> Receiver {
    Receiver {
      data_root: self.root.clone(),
      wait: WAIT,
    }
  }

  /// The receiver waited on so briefly that a silent one is given up on at once.
  pub fn impatient(&self) -> Receiver {
    Receiver {
      wait: Duration::from_millis(200),
      ..self.receiver()
    }
  }

  /// Every instruction from now on is answered with `status`.
  pub fn answers(&self, status: u16) {
    self.gate.status.store(status, Ordering::SeqCst);
  }

  /// Every instruction from now on is answered only once released.
  pub fn hold(&self) {
    self.gate.held.send_replace(true);
  }

  pub fn release(&self) {
    self.gate.held.send_replace(false);
  }

  /// The instructions posted, in order.
  pub fn asked(&self) -> Vec<Value> {
    self.gate.asked.lock().unwrap().clone()
  }
}

impl Drop for StandIn {
  fn drop(&mut self) {
    self.serving.abort();
    let _ = std::fs::remove_dir_all(&self.root);
  }
}
