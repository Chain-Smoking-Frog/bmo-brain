//! A memory searched by its meaning (docs/design.md, 「Vectors」), over a stand-in gateway that embeds a text
//! into eight dimensions: one for each of four concepts a few words name, and the rest of its words hashed into
//! the other four, so a paraphrase lands near its original with no word in common.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use bmo_brain::store::Store;
use bmo_brain::store::vectors::{EmbedFailure, EmbeddingConfig, says_the_model_is_unknown};
use bmo_brain_client::{
  BrainClient, ConflictsQuery, DuplicatesQuery, MemoriesQuery, NewBrain, NewMemory, NewNode, Recall,
  RecallAsk, RecallPart, RecallState, Rules, SharedRecallAsk, SharedRoomQuery, SharedSimilarAsk,
  SimilarAsk, SubjectKey,
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::support::{Served, TOKEN, brain_of, later, refused, until};

const KEY: &str = "stand-in-key";
const DIMS: usize = 12;

/// The concepts the stand-in places in a dimension of their own, each by the words that name it.
const CONCEPTS: [&[&str]; 8] = [
  &["car", "automobile", "vehicle"],
  &["key", "keys"],
  &["dog", "puppy", "hound"],
  &["garden", "tomato", "tomatoes"],
  &["paint", "painting"],
  &["asked", "request"],
  &["finished", "done"],
  &["deploy"],
];

/// The service searching by meaning, no row cut by its score: the stand-in's cosines stand under the floor the
/// default weights are made for.
async fn unfloored(config: EmbeddingConfig) -> Served {
  let rules = Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    ..Rules::default()
  };
  Served::embedding_by(config, rules).await
}

/// A word the stand-in reads as `asked`, in the language a test of meaning across languages says it in.
pub(crate) fn asked_in_korean() -> &'static str {
  static WORD: LazyLock<String> = LazyLock::new(|| {
    let words: Value = serde_json::from_str(include_str!("fixtures/korean.json")).unwrap();
    words["asked"].as_str().unwrap().to_owned()
  });
  &WORD
}

/// The stand-in's vector of a text.
fn embedded(text: &str) -> Vec<f32> {
  let mut vector = vec![0.0_f32; DIMS];
  for word in text
    .to_lowercase()
    .split(|c: char| !c.is_alphanumeric())
    .filter(|word| !word.is_empty())
  {
    let read = if word == asked_in_korean() { "asked" } else { word };
    match CONCEPTS.iter().position(|names| names.contains(&read)) {
      Some(concept) => vector[concept] += 1.0,
      None => {
        let hashed = word.bytes().map(usize::from).sum::<usize>() % 4;
        vector[CONCEPTS.len() + hashed] += 0.3;
      }
    }
  }
  vector
}

#[derive(Clone)]
pub(crate) struct Gate {
  pub(crate) down: Arc<AtomicBool>,
  pub(crate) asks: Arc<AtomicUsize>,
  /// Whether the model named is out of the stand-in's table: it answers every ask for it as a gateway answers
  /// a model it does not hold, naming the model in its own words.
  unknown: Arc<AtomicBool>,
  /// The most characters of a text the stand-in takes, none where zero; it refuses a batch holding a longer one,
  /// and always refuses a text that says `unembeddable`, as an engine refuses a text past its context.
  limit: Arc<AtomicUsize>,
  /// The most characters of a text it answers at all, none where zero.
  pub(crate) slow_over: Arc<AtomicUsize>,
  /// Whether it leaves every ask unanswered.
  pub(crate) hanging: Arc<AtomicBool>,
  /// The wait each ask named in its header, none where it named none.
  patience: Arc<std::sync::Mutex<Vec<Option<String>>>>,
  /// Every text it was handed, in order.
  seen: Arc<std::sync::Mutex<Vec<String>>>,
  /// The clock of the test's runtime at each ask: the time an ask stands at, rather than the time the test
  /// happens to notice it.
  asked_at: Arc<std::sync::Mutex<Vec<tokio::time::Instant>>>,
}

async fn embeddings(
  State(gate): State<Gate>,
  headers: HeaderMap,
  Json(ask): Json<Value>,
) -> (StatusCode, Json<Value>) {
  gate.asks.fetch_add(1, Ordering::SeqCst);
  gate.asked_at.lock().unwrap().push(tokio::time::Instant::now());
  let patience = headers.get("x-litellm-timeout").and_then(|value| value.to_str().ok());
  gate.patience.lock().unwrap().push(patience.map(str::to_owned));
  if gate.hanging.load(Ordering::SeqCst) {
    std::future::pending::<()>().await;
  }
  if gate.down.load(Ordering::SeqCst) {
    return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "down" })));
  }
  let bearer = headers.get("authorization").and_then(|value| value.to_str().ok());
  if bearer != Some(&format!("Bearer {KEY}")) {
    return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "unauthorized" })));
  }
  if gate.unknown.load(Ordering::SeqCst) {
    let named = ask["model"].as_str().unwrap_or_default();
    let said = format!(
      "Invalid model name passed in model={named}. \
       Call `/v1/models` to view available models for your key."
    );
    return (
      StatusCode::BAD_REQUEST,
      Json(json!({ "error": { "message": said, "type": "invalid_request_error", "code": "400" } })),
    );
  }
  let texts: Vec<String> = serde_json::from_value(ask["input"].clone()).unwrap_or_default();
  gate.seen.lock().unwrap().extend(texts.iter().cloned());
  let slow_over = gate.slow_over.load(Ordering::SeqCst);
  if slow_over > 0 && texts.iter().any(|text| text.chars().count() > slow_over) {
    std::future::pending::<()>().await;
  }
  let limit = gate.limit.load(Ordering::SeqCst);
  if texts
    .iter()
    .any(|text| text.contains("unembeddable") || (limit > 0 && text.chars().count() > limit))
  {
    return (StatusCode::BAD_REQUEST, Json(json!({ "error": "the input exceeds the context size" })));
  }
  let data: Vec<Value> = texts
    .iter()
    .enumerate()
    .map(|(index, text)| json!({ "object": "embedding", "index": index, "embedding": embedded(text) }))
    .collect();
  (StatusCode::OK, Json(json!({ "object": "list", "data": data })))
}

/// The stand-in gateway answering on a port of its own, and the configuration that names it.
pub(crate) struct Gateway {
  pub(crate) gate: Gate,
  base: String,
  key_file: std::path::PathBuf,
  serving: tokio::task::JoinHandle<()>,
}

impl Gateway {
  pub(crate) async fn new() -> Gateway {
    static FILES: AtomicUsize = AtomicUsize::new(0);
    let key_file = std::env::temp_dir().join(format!(
      "bmo-brain-stand-in-key-{}-{}",
      std::process::id(),
      FILES.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&key_file, format!("{KEY}\n")).unwrap();
    let gate = Gate {
      down: Arc::new(AtomicBool::new(false)),
      asks: Arc::new(AtomicUsize::new(0)),
      unknown: Arc::new(AtomicBool::new(false)),
      limit: Arc::new(AtomicUsize::new(0)),
      slow_over: Arc::new(AtomicUsize::new(0)),
      seen: Arc::new(std::sync::Mutex::new(Vec::new())),
      asked_at: Arc::new(std::sync::Mutex::new(Vec::new())),
      hanging: Arc::new(AtomicBool::new(false)),
      patience: Arc::new(std::sync::Mutex::new(Vec::new())),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new().route("/v1/embeddings", post(embeddings)).with_state(gate.clone());
    let serving = tokio::spawn(async move {
      axum::serve(listener, router).await.unwrap();
    });
    Gateway {
      gate,
      base,
      key_file,
      serving,
    }
  }

  pub(crate) fn config(&self, model: &str) -> EmbeddingConfig {
    EmbeddingConfig {
      address: self.base.clone(),
      key_file: self.key_file.clone(),
      keyed: Some(false),
      unit_key: None,
      model: model.to_owned(),
      dims: DIMS,
      batch: 2,
      max_tokens: 480,
      // Far past what a busy machine takes; a test of the wait names its own.
      query_timeout_ms: 30_000,
      // The stand-in reads every word of a text, so the tests embed queries bare unless one asks otherwise.
      query_instruction: String::new(),
      recall_instruction: String::new(),
      // The waits the service itself stands at: a test that means to wait holds the clock and names its own.
      retry_pause_ms: 30_000,
      unknown_model_pause_ms: 60_000,
      unknown_model_pause_most_ms: 3_600_000,
    }
  }

  /// The stand-in holding no model at all, answering every ask as a gateway answers a model out of its table.
  fn holds_no_model(&self) {
    self.gate.unknown.store(true, Ordering::SeqCst);
  }

  /// The stand-in holding the model again, as a registration made later leaves it.
  fn holds_the_model(&self) {
    self.gate.unknown.store(false, Ordering::SeqCst);
  }

  /// The clock carried on a step at a time until the gateway had been looked at `most` times. The test waits
  /// on no real clock and never parks while a pause runs, which the runtime would sit out for real; a look
  /// that does not come within the window ends the test.
  async fn looked(&self, most: usize) {
    let mut spent = 0;
    while self.gate.asks.load(Ordering::SeqCst) < most {
      assert!(spent < LOOKS_STAND_FOR, "the gateway was not looked at {most} times");
      tokio::time::advance(Duration::from_millis(STEP)).await;
      spent += STEP;
    }
  }

  /// The milliseconds between each look and the one before it.
  fn pauses(&self) -> Vec<u64> {
    let at = self.gate.asked_at.lock().unwrap().clone();
    at.windows(2).map(|pair| (pair[1] - pair[0]).as_millis() as u64).collect()
  }
}

/// The state's first pause, the doubling of it, and the ceiling it stops at, as the test that holds the clock
/// names them and waits for them.
const UNKNOWN_PAUSE: u64 = 60_000;
const UNKNOWN_PAUSE_CEILING: u64 = 240_000;

/// The milliseconds the clock is carried on at a time.
const STEP: u64 = 10;

/// The most virtual time a test carries the clock while waiting for a look: far past every pause these tests
/// name, and nothing on the real clock.
const LOOKS_STAND_FOR: u64 = 3_000_000;

/// A clock the test moves itself: the time is frozen, so `advance` carries it, and a blocking task is held
/// running, so the runtime never carries the clock to the next timer on its own while the test stands aside.
/// The clock runs again when the guard goes.
struct HeldClock {
  release: Option<mpsc::Sender<()>>,
  blocking: Option<JoinHandle<()>>,
}

impl HeldClock {
  fn held() -> HeldClock {
    let (release, waiting) = mpsc::channel();
    let blocking = tokio::task::spawn_blocking(move || {
      let _ = waiting.recv();
    });
    HeldClock {
      release: Some(release),
      blocking: Some(blocking),
    }
  }
}

impl Drop for HeldClock {
  fn drop(&mut self) {
    // Letting go of the sender ends the blocking task, which lets the clock run again.
    drop(self.release.take());
    if let Some(blocking) = self.blocking.take() {
      blocking.abort();
    }
  }
}

impl Drop for Gateway {
  fn drop(&mut self) {
    self.serving.abort();
    let _ = std::fs::remove_file(&self.key_file);
  }
}

fn memory(text: &str) -> NewMemory {
  NewMemory {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

async fn recall(client: &BrainClient, brain: i64, words: &str) -> Recall {
  client
    .recall(
      brain,
      &RecallAsk {
        words: words.to_owned(),
        record: Some(false),
        ..RecallAsk::default()
      },
    )
    .await
    .unwrap()
}

async fn vectors_of(store: &Store, model: &str) -> Vec<i64> {
  sqlx::query_scalar("SELECT memory_id FROM memory_vectors WHERE model = $1 ORDER BY memory_id")
    .bind(model)
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_write_wakes_the_embedder_and_it_keeps_the_rows_vector() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut stored = served.store.vectors.embedded();
  let embedder = bmo_brain::store::vectors::stand(served.store.clone());
  let row = client.memory_add(brain, &memory("The automobile is parked outside.")).await.unwrap();
  while !vectors_of(&served.store, "stand-in").await.contains(&row.id) {
    stored.changed().await.unwrap();
  }
  let (dims, vector): (i32, Vec<f32>) =
    sqlx::query_as("SELECT dims, vector FROM memory_vectors WHERE memory_id = $1")
      .bind(row.id)
      .fetch_one(&served.store.pool)
      .await
      .unwrap();
  assert_eq!((dims, vector), (DIMS as i32, embedded("The automobile is parked outside.")));
  embedder.abort();
}

#[tokio::test]
async fn the_backfill_embeds_every_live_row_lacking_a_vector() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  for text in ["The dog sleeps.", "The garden grows tomatoes.", "The car is red."] {
    client.memory_add(brain, &memory(text)).await.unwrap();
  }
  let before = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((before.vectorised, before.lacking), (0, 3));
  assert_eq!(served.store.embed_backlog().await, Ok(3));
  let after = client.health().await.unwrap().embedding.unwrap();
  assert_eq!(
    (after.vectorised, after.lacking, after.model.as_str(), after.dims),
    (3, 0, "stand-in", 12)
  );
  // Two batches of two at most: the gateway was asked twice.
  assert_eq!(gateway.gate.asks.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_paraphrase_with_no_word_in_common_is_found_by_its_meaning() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let parked = client.memory_add(brain, &memory("The automobile is parked outside.")).await.unwrap();
  client.memory_add(brain, &memory("The garden grows tomatoes.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();

  let turn = recall(client, brain, "where is my car").await;
  let choice = turn.chosen.iter().find(|c| c.memory_id == parked.id).expect("found by meaning");
  assert_eq!(choice.part, RecallPart::Searched);
  assert!(choice.vector_similarity.is_some_and(|cosine| cosine > 0.5), "{choice:?}");
  assert!(choice.activation.is_some_and(|activation| activation >= 0.0), "{choice:?}");

  let likes = client
    .similar(
      brain,
      &SimilarAsk {
        text: "my car".to_owned(),
        subjects: vec![],
        limit: Some(1),
        as_of: None,
      },
    )
    .await
    .unwrap()
    .memories;
  assert_eq!(likes.iter().map(|m| m.id).collect::<Vec<_>>(), [parked.id]);
  let listed = client
    .memories(
      brain,
      &MemoriesQuery {
        q: Some("car".to_owned()),
        limit: Some(1),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(listed.items.iter().map(|m| m.id).collect::<Vec<_>>(), [parked.id]);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vector_asks, health.vector_skipped), (3, 0));
}

#[tokio::test]
async fn meaning_reaches_no_unshared_row_of_a_shared_reading() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let reader = client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: "agent-b".to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap()
    .id;
  let free = client.memory_add(brain, &memory("The automobile is parked outside.")).await.unwrap().id;
  let mut elsewhere = memory("The vehicle of the second room.");
  elsewhere.subjects = vec![SubjectKey {
    kind: "room".to_owned(),
    key: "r2".to_owned(),
  }];
  client.memory_add(brain, &elsewhere).await.unwrap();
  served.store.embed_backlog().await.unwrap();

  let ids = |rows: &[bmo_brain_client::Memory]| rows.iter().map(|row| row.id).collect::<Vec<_>>();
  let turn = SharedRecallAsk {
    ask: RecallAsk {
      words: "where is my car".to_owned(),
      ..RecallAsk::default()
    },
    reader_brain_id: reader,
  };
  let recall = client.shared_recall(brain, &turn).await.unwrap();
  assert_eq!(recall.chosen.iter().map(|c| c.memory_id).collect::<Vec<_>>(), [free]);
  let like = SharedSimilarAsk {
    ask: SimilarAsk {
      text: "my car".to_owned(),
      ..SimilarAsk::default()
    },
    room: None,
  };
  assert_eq!(ids(&client.shared_similar(brain, &like).await.unwrap()), [free]);
  let words = MemoriesQuery {
    q: Some("car".to_owned()),
    ..MemoriesQuery::default()
  };
  let listed = client.shared_memories(brain, &words, &SharedRoomQuery::default()).await.unwrap();
  assert_eq!(ids(&listed.items), [free]);
}

#[tokio::test]
async fn a_row_high_in_both_lists_stands_above_one_high_in_one() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let both = client.memory_add(brain, &memory("The car keys hang by the door.")).await.unwrap();
  let meaning = client.memory_add(brain, &memory("The automobile is parked outside.")).await.unwrap();
  let words = client.memory_add(brain, &memory("Keys to the shed are lost.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();
  let turn = recall(client, brain, "car keys").await;
  let searched: Vec<i64> = turn
    .chosen
    .iter()
    .filter(|c| c.part == RecallPart::Searched)
    .map(|c| c.memory_id)
    .collect();
  assert_eq!(searched.first(), Some(&both.id), "{:?}", turn.chosen);
  let active = |id: i64| turn.chosen.iter().find(|c| c.memory_id == id).and_then(|c| c.activation).unwrap();
  // Seeded by its words and by its meaning both, it is walked to more than a row seeded by one of them.
  assert!(
    active(both.id) > active(meaning.id) && active(both.id) > active(words.id),
    "{:?}",
    turn.chosen
  );
}

#[tokio::test]
async fn a_gateway_that_does_not_answer_leaves_the_words_alone_and_is_counted() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let parked = client.memory_add(brain, &memory("The automobile is parked outside.")).await.unwrap();
  let car = client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();
  gateway.gate.down.store(true, Ordering::SeqCst);
  let turn = recall(client, brain, "where is my car").await;
  let chosen: Vec<i64> = turn.chosen.iter().map(|c| c.memory_id).collect();
  assert_eq!(chosen, [car.id], "by words alone: {:?}", turn.chosen);
  assert!(turn.chosen.iter().all(|c| c.vector_similarity.is_none()));
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vector_skipped, health.word_asks, health.vector_asks), (1, 1, 0));
  assert!(health.last_error.is_some());
  // A write while the gateway is down leaves its row lacking, and the backfill says why.
  client.memory_add(brain, &memory("The dog sleeps.")).await.unwrap();
  assert!(served.store.embed_backlog().await.is_err());
  let _ = parked;
}

#[tokio::test]
async fn a_change_of_model_embeds_every_row_again_and_lets_the_old_vectors_go() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("model-a")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let one = client.memory_add(brain, &memory("The dog sleeps.")).await.unwrap();
  let two = client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();
  assert_eq!(vectors_of(&served.store, "model-a").await, [one.id, two.id]);

  let changed = Store::over(served.store.pool.clone()).embedding(Some(gateway.config("model-b")));
  assert_eq!(changed.load_vectors().await, Ok(0));
  let before = changed.embedding_health().await.unwrap();
  assert_eq!((before.vectorised, before.lacking), (0, 2));
  // Until the new model has filled every row the old model's vectors stay; once it has, they go.
  assert_eq!(changed.embed_backlog().await, Ok(2));
  assert_eq!(vectors_of(&changed, "model-b").await, [one.id, two.id]);
  assert!(vectors_of(&changed, "model-a").await.is_empty());
}

#[test]
fn a_text_is_cut_by_a_conservative_count_of_its_tokens() {
  use bmo_brain::store::vectors::{cut, estimated_tokens, query_text};
  assert_eq!(estimated_tokens("\u{c548}\u{b155}\u{d558}\u{c138}\u{c694}"), 5.0);
  assert_eq!(estimated_tokens("abcdef"), 2.0);
  assert_eq!(estimated_tokens("\u{6f22}\u{5b57}\u{304b}\u{306a}"), 4.0);
  assert_eq!(cut("\u{ac00}\u{b098}\u{b2e4}\u{b77c}\u{b9c8}", 3.0), "\u{ac00}\u{b098}\u{b2e4}");
  assert_eq!(cut("abcdefghi", 2.0), "abcdef");
  assert_eq!(cut("ab\u{ac00}\u{b098}", 2.0), "ab\u{ac00}");
  assert_eq!(cut("short", 480.0), "short");
  // A Korean text of 600 syllables is cut at 480 of them, under an engine's 512.
  let long = "\u{ac00}".repeat(600);
  assert_eq!(cut(&long, 480.0).chars().count(), 480);
  // A query's words are cut so the instruction and the words together stay within the count.
  let asked = query_text(&long, "Given a question, retrieve memories that answer it", 480.0);
  assert!(
    asked.starts_with("Instruct: Given a question, retrieve memories that answer it\nQuery:"),
    "{asked}"
  );
  assert!(estimated_tokens(&asked) <= 480.0, "{}", estimated_tokens(&asked));
  assert_eq!(query_text("my car", "", 480.0), "my car");
}

#[tokio::test]
async fn a_refused_batch_is_embedded_one_by_one_cut_shorter_and_a_text_refused_even_then_is_recorded() {
  let gateway = Gateway::new().await;
  // The stand-in takes texts of 200 characters at most: a text of 300 is taken once cut to 64 tokens.
  gateway.gate.limit.store(200, Ordering::SeqCst);
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let short = client.memory_add(brain, &memory("The dog sleeps.")).await.unwrap();
  let long = client.memory_add(brain, &memory(&"garden ".repeat(43))).await.unwrap();
  let refused = client.memory_add(brain, &memory("An unembeddable row.")).await.unwrap();
  let after = client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  assert_eq!(served.store.embed_backlog().await, Ok(3));
  assert_eq!(vectors_of(&served.store, "stand-in").await, [short.id, long.id, after.id]);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vectorised, health.lacking, health.rejected), (3, 0, 1));
  // The long text went out whole, then cut at 240, 120 and 64 tokens, the last of 192 characters taken.
  let seen = gateway.gate.seen.lock().unwrap().clone();
  let long_sent: Vec<usize> = seen
    .iter()
    .filter(|text| text.starts_with("garden"))
    .map(|text| text.chars().count())
    .collect();
  assert_eq!(long_sent.last(), Some(&192), "{long_sent:?}");
  // The refused row is passed over from then on: nothing more is asked of the gateway for it.
  let asked = gateway.gate.asks.load(Ordering::SeqCst);
  assert_eq!(served.store.embed_backlog().await, Ok(0));
  assert_eq!(gateway.gate.asks.load(Ordering::SeqCst), asked);
  let _ = refused;
}

#[tokio::test]
async fn a_search_and_a_recall_embed_their_words_after_their_own_instructions() {
  let gateway = Gateway::new().await;
  let mut config = gateway.config("stand-in");
  config.query_instruction = "Given a question, retrieve memories that answer it".to_owned();
  config.recall_instruction = "Given a step, retrieve what it needs".to_owned();
  let served = unfloored(config).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  client.memory_add(brain, &memory("The automobile is parked outside.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();
  recall(client, brain, "where is my car").await;
  let like = SimilarAsk {
    text: "my car".to_owned(),
    ..SimilarAsk::default()
  };
  client.similar(brain, &like).await.unwrap();
  let seen = gateway.gate.seen.lock().unwrap().clone();
  assert_eq!(
    seen.first().map(String::as_str),
    Some("The automobile is parked outside."),
    "a row goes raw"
  );
  assert_eq!(
    seen[seen.len() - 2..],
    [
      "Instruct: Given a step, retrieve what it needs\nQuery:where is my car",
      "Instruct: Given a question, retrieve memories that answer it\nQuery:my car"
    ]
  );
}

#[tokio::test]
async fn a_gateway_that_refuses_every_ask_records_no_row_as_refused() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  client.memory_add(brain, &memory("The dog sleeps.")).await.unwrap();
  // Every text of more than one character refused, as a gateway refuses a model out of its table.
  gateway.gate.limit.store(1, Ordering::SeqCst);
  assert!(served.store.embed_backlog().await.is_err());
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vectorised, health.lacking, health.rejected), (0, 1, 0));
  // Once it takes texts again, the row is embedded.
  gateway.gate.limit.store(0, Ordering::SeqCst);
  assert_eq!(served.store.embed_backlog().await, Ok(1));
}

#[tokio::test]
async fn two_rows_about_one_subject_close_in_meaning_are_a_duplicate_candidate_with_their_cosine() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let person = SubjectKey {
    kind: "person".to_owned(),
    key: "person:a".to_owned(),
  };
  let about = |text: &str| NewMemory {
    subjects: vec![person.clone()],
    ..memory(text)
  };
  let first = client.memory_add(brain, &about("Member drives the automobile")).await.unwrap();
  let second = client.memory_add(brain, &about("Member drives the car")).await.unwrap();
  client.memory_add(brain, &about("Member grows tomatoes")).await.unwrap();
  served.store.embed_backlog().await.unwrap();

  let pairs = client.duplicates(brain, &DuplicatesQuery::default()).await.unwrap();

  // Two of four stems shared, under the word share; the same concept in meaning, over the cosine.
  assert_eq!(
    pairs.iter().map(|p| (p.first.id, p.second.id)).collect::<Vec<_>>(),
    [(first.id, second.id)]
  );
  assert!((pairs[0].word_share - 0.5).abs() < 1e-9, "{:?}", pairs[0]);
  assert!(pairs[0].vector_similarity.is_some_and(|cosine| cosine > 0.99), "{:?}", pairs[0]);
}

#[test]
fn an_answer_naming_a_model_the_gateway_does_not_hold_reads_as_one_and_a_refused_text_does_not() {
  assert!(says_the_model_is_unknown(
    "Invalid model name passed in model=embedding. Call `/v1/models` to view available models for your key."
  ));
  assert!(says_the_model_is_unknown(
    "The model `embedding` does not exist or you do not have access to it."
  ));
  assert!(says_the_model_is_unknown("model_not_found"));
  assert!(says_the_model_is_unknown("Unknown model: embedding"));
  assert!(says_the_model_is_unknown("No such model is registered: embedding"));
  // A refusal of the text, of the key, or of the ask's shape says nothing of the model being unknown: the
  // cutting of a long text stays the answer to those.
  assert!(!says_the_model_is_unknown("the input exceeds the context size"));
  assert!(!says_the_model_is_unknown(
    "This model's maximum context length is 512 tokens; the ask carried 900 of them."
  ));
  assert!(!says_the_model_is_unknown("Required parameter 'input' is missing or empty"));
  assert!(!says_the_model_is_unknown("The gateway's key is missing or wrong"));
}

#[tokio::test]
async fn while_the_gateway_does_not_know_the_model_a_search_asks_it_nothing_and_words_alone_answer() {
  let gateway = Gateway::new().await;
  gateway.holds_no_model();
  let mut config = gateway.config("stand-in");
  config.unknown_model_pause_ms = UNKNOWN_PAUSE;
  config.unknown_model_pause_most_ms = UNKNOWN_PAUSE_CEILING;
  let served = unfloored(config).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let car = client.memory_add(brain, &memory("The car is red.")).await.unwrap();

  // One pass of the embedder is one ask: no text is cut and sent again beside it, and no row is recorded as
  // one the model refuses.
  assert!(matches!(served.store.embed_backlog().await, Err(EmbedFailure::UnknownModel(_))));
  assert_eq!(gateway.gate.asks.load(Ordering::SeqCst), 1);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vectorised, health.lacking, health.rejected), (0, 1, 0));
  assert_eq!((health.searches_by.as_str(), health.vector_skipped), ("words-only", 0));
  assert!(
    health
      .unknown_model
      .as_deref()
      .is_some_and(|said| said.contains("Invalid model name passed in model")),
    "{:?}",
    health.unknown_model
  );
  assert!(health.last_error.is_some());
  assert_eq!(served.store.vectors.unknown_model_pause(), Duration::from_millis(UNKNOWN_PAUSE));

  // A search reaches the gateway not at all and counts as an ask by words alone.
  let turn = recall(client, brain, "where is my car").await;
  assert!(turn.chosen.iter().any(|c| c.memory_id == car.id), "{:?}", turn.chosen);
  assert!(turn.chosen.iter().all(|c| c.vector_similarity.is_none()), "{:?}", turn.chosen);
  let asked = gateway.gate.asks.load(Ordering::SeqCst);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vector_asks, health.word_asks, health.vector_skipped), (0, 1, 0));

  // An answer that still does not know the model grows the pause; the state was opened by the first of them,
  // so a state reopened would stand at the first pause again.
  assert!(matches!(served.store.embed_backlog().await, Err(EmbedFailure::UnknownModel(_))));
  assert_eq!(gateway.gate.asks.load(Ordering::SeqCst), asked + 1);
  assert_eq!(served.store.vectors.unknown_model_pause(), Duration::from_millis(UNKNOWN_PAUSE * 2));

  // Each further answer doubles the pause until it reaches the ceiling the configuration names, and stands
  // there: the growing bounds the gateway, it does not overwhelm it.
  assert!(matches!(served.store.embed_backlog().await, Err(EmbedFailure::UnknownModel(_))));
  assert_eq!(served.store.vectors.unknown_model_pause(), Duration::from_millis(UNKNOWN_PAUSE_CEILING));
  assert!(matches!(served.store.embed_backlog().await, Err(EmbedFailure::UnknownModel(_))));
  assert_eq!(served.store.vectors.unknown_model_pause(), Duration::from_millis(UNKNOWN_PAUSE_CEILING));

  // The gateway holds the model again: the answer that carries vectors ends the state and fills the row.
  gateway.holds_the_model();
  assert_eq!(served.store.embed_backlog().await, Ok(1));
  assert_eq!(vectors_of(&served.store, "stand-in").await, [car.id]);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!(
    (
      health.searches_by.as_str(),
      health.unknown_model.as_deref(),
      health.last_error.as_deref()
    ),
    ("meaning", None, None)
  );
  assert_eq!(served.store.vectors.unknown_model_pause(), Duration::from_millis(UNKNOWN_PAUSE));
  // And a search reaches the gateway again.
  recall(client, brain, "where is my car").await;
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vector_asks, health.word_asks, health.vector_skipped), (1, 1, 0));
}

#[tokio::test(start_paused = true)]
async fn a_model_the_gateway_does_not_know_waits_the_long_pause_and_no_write_shortens_it() {
  // The runtime's clock stands still and moves only where this test carries it: no pause of the configuration
  // is waited on the real clock, and none is measured by it. A look never stands before its pause has run
  // out, and the held clock makes that a bound which holds however busy the machine is. How far past its pause
  // a look does stand is the store's reading of the rows and the ask itself, which the clock carries on while
  // those wait, so this test reads it nowhere; that one look and no more comes per pause is read as a count.
  let held = HeldClock::held();
  let gateway = Gateway::new().await;
  gateway.holds_no_model();
  let mut config = gateway.config("stand-in");
  config.unknown_model_pause_ms = UNKNOWN_PAUSE;
  config.unknown_model_pause_most_ms = UNKNOWN_PAUSE_CEILING;
  let served = unfloored(config).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut embedded = served.store.vectors.embedded();
  let embedder = bmo_brain::store::vectors::stand(served.store.clone());

  // The first write wakes the embedder, and the gateway answers that it does not know the model.
  let dog = client.memory_add(brain, &memory("The dog sleeps.")).await.unwrap();
  gateway.looked(1).await;

  // A further write wakes the embedder while the first pause runs. The looks go on standing one per pause: at
  // the pause the state opens with, at its double, and at the ceiling it stops at. None of them stands before
  // the pause it waits for, so the write cut none of them short, and none of them stands beside a pause, so the
  // wake asked the gateway nothing at all.
  let car = client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  let waits = [UNKNOWN_PAUSE, UNKNOWN_PAUSE * 2, UNKNOWN_PAUSE_CEILING, UNKNOWN_PAUSE_CEILING];
  for (look, pause) in waits.iter().enumerate() {
    gateway.looked(look + 2).await;
    let stood = *gateway.pauses().last().expect("the gateway has been looked at twice");
    assert!(
      stood >= *pause,
      "a look stood {stood}ms after the last, where none earlier than {pause}ms was due"
    );
    let asks = gateway.gate.asks.load(Ordering::SeqCst);
    assert_eq!(asks, look + 2, "one look per pause was due, the gateway was looked at {asks} times");
  }

  // The model is registered while a pause runs: no restart is needed, the next look ends the state and fills
  // both rows in one batch.
  gateway.holds_the_model();
  gateway.looked(6).await;
  let mut stored = vectors_of(&served.store, "stand-in").await;
  while stored.len() < 2 {
    embedded.changed().await.unwrap();
    stored = vectors_of(&served.store, "stand-in").await;
  }
  assert_eq!(stored, [dog.id, car.id]);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.searches_by.as_str(), health.vectorised, health.lacking), ("meaning", 2, 0));
  assert!(health.unknown_model.is_none());
  embedder.abort();
  drop(held);
}

#[tokio::test]
async fn a_gateway_that_does_not_answer_is_waited_for_its_time_and_words_alone_answer() {
  let gateway = Gateway::new().await;
  let mut config = gateway.config("stand-in");
  config.query_timeout_ms = 5_000;
  let served = unfloored(config).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let car = client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();
  gateway.gate.hanging.store(true, Ordering::SeqCst);

  let (turn, ()) = tokio::join!(recall(client, brain, "where is my car"), async {
    until(|| gateway.gate.asks.load(Ordering::SeqCst) == 2).await;
    later(5).await;
  });

  assert!(turn.chosen.iter().any(|c| c.memory_id == car.id), "{:?}", turn.chosen);
  assert!(turn.chosen.iter().all(|c| c.vector_similarity.is_none()), "{:?}", turn.chosen);
  let health = client.health().await.unwrap().embedding.unwrap();
  assert_eq!((health.vector_asks, health.word_asks, health.vector_skipped), (0, 1, 1));
  // The backlog's ask names no wait; the query's names its own.
  assert_eq!(*gateway.gate.patience.lock().unwrap(), [None, Some("5".to_owned())]);
}

#[tokio::test]
async fn recalls_their_callers_left_before_their_answer_are_counted_as_cut() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  served.store.embed_backlog().await.unwrap();
  gateway.gate.hanging.store(true, Ordering::SeqCst);
  let callers: Vec<_> = (0..5)
    .map(|_| {
      let client = served.with_token(TOKEN);
      tokio::spawn(async move { recall(&client, brain, "where is my car").await })
    })
    .collect();
  until(|| gateway.gate.asks.load(Ordering::SeqCst) == 6).await;
  later(5).await;
  callers.iter().for_each(|caller| caller.abort());

  let from = std::time::Instant::now();
  let health = loop {
    let health = client.health().await.unwrap().recall.unwrap();
    if health.recalls == 5 {
      break health;
    }
    assert!(from.elapsed().as_secs() < 60, "{health:?}");
    tokio::task::yield_now().await;
  };
  assert_eq!((health.state, health.late), (RecallState::Well, 0), "{health:?}");
  assert!(health.longest.is_some_and(|longest| longest.cut && longest.total_ms >= 5_000));
}

#[tokio::test]
async fn recalls_mostly_answered_by_words_alone_say_so() {
  let gateway = Gateway::new().await;
  let rules = Rules {
    recall_ms: 60_000,
    ..Rules::default()
  };
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  client.memory_add(brain, &memory("The car is red.")).await.unwrap();
  gateway.holds_no_model();
  for _ in 0..5 {
    recall(client, brain, "where is my car").await;
  }
  let health = client.health().await.unwrap().recall.unwrap();
  assert_eq!((health.state, health.words_only), (RecallState::WordsOnly, 5), "{health:?}");
}

#[tokio::test]
async fn a_nodes_phrasings_are_embedded_and_a_learning_finds_it_near_in_meaning() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let node = client
    .node_add(
      brain,
      &NewNode {
        kind: "matter".to_owned(),
        text: "automobile".to_owned(),
        actor_name: "writer-a".to_owned(),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(served.store.embed_backlog().await, Ok(0));
  let embedded: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM node_phrasings WHERE vector IS NOT NULL")
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(embedded, 1);
  // No word in common, the same place in the stand-in's vectors.
  let similar = client
    .similar(
      brain,
      &SimilarAsk {
        text: "vehicle".to_owned(),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  assert_eq!(similar.nodes.iter().map(|n| n.id).collect::<Vec<_>>(), [node.id]);
  let body = serde_json::from_value(json!({
    "type": "tip", "text": "Check the tyres.", "source": "own", "actorName": "writer-a",
    "matters": [{ "text": "vehicle" }],
  }))
  .unwrap();
  assert_eq!(refused(client.learn(brain, &body).await), (409, "similar-node".to_owned()));
}

#[tokio::test]
async fn orders_that_share_a_topic_and_few_words_meet_by_their_meaning_and_orders_on_two_topics_do_not() {
  let gateway = Gateway::new().await;
  let served = unfloored(gateway.config("stand-in")).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let learned = async |text: &str| {
    let body = serde_json::from_value(json!({
      "type": "rule", "text": text, "source": "owner", "actorName": "writer-a",
      "subjects": [{ "type": "room", "key": "room:a" }],
    }))
    .unwrap();
    let learned = client.learn(brain, &body).await.unwrap();
    served.store.embed_backlog().await.unwrap();
    let related: Vec<i64> = learned.related_orders.iter().map(|order| order.memory.id).collect();
    (learned.written.unwrap().id, related)
  };
  let (wash, _) = learned("Wash the automobile").await;
  let (_, beside_tomatoes) = learned("Water the tomatoes").await;
  let (leave, beside_leave) = learned("Keep the vehicle dusty").await;

  assert_eq!(beside_tomatoes, Vec::<i64>::new());
  assert_eq!(beside_leave, [wash]);
  let pairs = client.conflicts(brain, &ConflictsQuery::default()).await.unwrap();
  assert_eq!(
    pairs.iter().map(|p| (p.first.memory.id, p.second.memory.id)).collect::<Vec<_>>(),
    [(wash, leave)]
  );
  assert!(pairs[0].word_share < 0.2, "{:?}", pairs[0]);
}

#[tokio::test]
async fn two_orders_that_share_only_the_words_of_their_conditions_meet_beside_a_new_one_and_at_a_sleep() {
  let gateway = Gateway::new().await;
  // No cosine reaches the bound, so the words alone bring two orders together.
  let rules = Rules {
    conflict_similarity: 2.0,
    ..Rules::default()
  };
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let learned = async |text: &str, condition: &str| {
    let body = serde_json::from_value(json!({
      "type": "rule", "text": text, "source": "owner", "actorName": "writer-a", "recallCondition": condition,
      "subjects": [{ "type": "room", "key": "room:a" }],
    }))
    .unwrap();
    let learned = client.learn(brain, &body).await.unwrap();
    served.store.embed_backlog().await.unwrap();
    let related: Vec<i64> = learned.related_orders.iter().map(|order| order.memory.id).collect();
    (learned.written.unwrap().id, related)
  };
  let (verse, _) = learned("Answer in verse.", "the lantern club writes a letter").await;
  learned("Water the tomatoes.", "the greenhouse is dry").await;
  let (quiet, beside) = learned("Stay quiet.", "the lantern club writes a letter").await;

  assert_eq!(beside, [verse]);
  let pairs = client.conflicts(brain, &ConflictsQuery::default()).await.unwrap();
  let ids: Vec<_> = pairs.iter().map(|pair| (pair.first.memory.id, pair.second.memory.id)).collect();
  assert_eq!(ids, [(verse, quiet)]);
}
