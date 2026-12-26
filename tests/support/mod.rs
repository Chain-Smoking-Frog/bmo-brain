//! What the service's tests share: a migrated database of the test's own, and the service answering over it on
//! a port of its own, with a client that reaches it.

mod account;
mod classifier;
pub mod receiver;
mod reranker;
pub mod schedule;
mod scratch;

pub use account::Account;
pub use classifier::Chat;
pub use reranker::Reranking;

/// The clock moved on by these seconds, none of them waited.
pub async fn later(seconds: u64) {
  tokio::time::pause();
  tokio::time::advance(std::time::Duration::from_secs(seconds)).await;
  tokio::time::resume();
}

/// Waits until `arrived` holds, an ask that reached a stand-in, so the clock is moved only past its sending.
pub async fn until(arrived: impl Fn() -> bool) {
  let from = std::time::Instant::now();
  while !arrived() {
    assert!(from.elapsed().as_secs() < 60, "the ask never arrived");
    tokio::task::yield_now().await;
  }
}

use bmo_brain::api::console::Console;
use bmo_brain::api::{Brain, Stopping, router};
use bmo_brain::base::ClassifierConfig;
use bmo_brain::store::Store;
use bmo_brain::store::rerank::RerankerConfig;
use bmo_brain::store::vectors::EmbeddingConfig;
use bmo_brain_client::{BrainClient, NewBrain, Rules, SubjectKey};
use scratch::Scratch;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgConnection, PgPool};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// How many backends of the test's database stand in this state.
pub async fn backends(pool: &PgPool, holding: &str) -> i64 {
  sqlx::query_scalar(&format!(
    "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() \
     AND {holding}"
  ))
  .fetch_one(pool)
  .await
  .unwrap()
}

pub async fn until_backends(pool: &PgPool, holding: &str, held: impl Fn(i64) -> bool) {
  let from = std::time::Instant::now();
  while !held(backends(pool, holding).await) {
    assert!(from.elapsed().as_secs() < 60, "{holding}");
    tokio::task::yield_now().await;
  }
}

/// The token the served brain takes.
pub const TOKEN: &str = "the-brain-token";
/// The console's token the served brain takes.
pub const CONSOLE_TOKEN: &str = "the-console-token";

/// What a served brain is set up with; the default is a plain service.
#[derive(Default)]
struct Setup<'a> {
  bundle: Option<&'a std::path::Path>,
  calls: Vec<String>,
  classifier: Option<ClassifierConfig>,
  embedding: Option<EmbeddingConfig>,
  keys: Option<bmo_brain::chain::Keys>,
  reranker: Option<RerankerConfig>,
  rules: Option<Rules>,
}

/// The service over a migrated, empty database of the test's own, answering on a port of its own until the
/// guard goes.
pub struct Served {
  pub store: Store,
  pub client: BrainClient,
  pub base: String,
  serving: JoinHandle<()>,
  stop: watch::Sender<bool>,
  scratch: Scratch,
}

impl Served {
  pub async fn new() -> Served {
    Self::serving(Setup::default()).await
  }

  /// The service reading by these rules and reranking recall by the reranker named.
  pub async fn reranking(config: RerankerConfig, rules: Rules) -> Served {
    Self::serving(Setup {
      reranker: Some(config),
      rules: Some(rules),
      ..Setup::default()
    })
    .await
  }

  /// The service reading by these rules.
  pub async fn ruled(rules: Rules) -> Served {
    Self::serving(Setup {
      rules: Some(rules),
      ..Setup::default()
    })
    .await
  }

  /// The service searching by meaning with the embedding model named, reading by these rules, its vectors read
  /// in and no embedder standing; a test stands one or fills the backlog itself.
  pub async fn embedding_by(config: EmbeddingConfig, rules: Rules) -> Served {
    Self::serving(Setup {
      embedding: Some(config),
      rules: Some(rules),
      ..Setup::default()
    })
    .await
  }

  /// The service searching by meaning and reranking recall, reading by these rules.
  pub async fn ranking_by_meaning(
    embedding: EmbeddingConfig,
    reranker: RerankerConfig,
    rules: Rules,
  ) -> Served {
    Self::serving(Setup {
      embedding: Some(embedding),
      reranker: Some(reranker),
      rules: Some(rules),
      ..Setup::default()
    })
    .await
  }

  /// The service searching by meaning and reading each answered ask by the chat model named.
  pub async fn reading(embedding: EmbeddingConfig, classifier: ClassifierConfig, rules: Rules) -> Served {
    Self::serving(Setup {
      classifier: Some(classifier),
      embedding: Some(embedding),
      rules: Some(rules),
      ..Setup::default()
    })
    .await
  }

  /// The service searching by meaning, reranking recall and reading each answered ask.
  pub async fn ranking_and_reading(
    embedding: EmbeddingConfig,
    reranker: RerankerConfig,
    classifier: ClassifierConfig,
    rules: Rules,
  ) -> Served {
    Self::serving(Setup {
      classifier: Some(classifier),
      embedding: Some(embedding),
      reranker: Some(reranker),
      rules: Some(rules),
      ..Setup::default()
    })
    .await
  }

  /// The service serving the console bundle built into this folder, where it holds one.
  pub async fn with_bundle(folder: &std::path::Path) -> Served {
    Self::with_bundle_calling(folder, &[]).await
  }

  /// The service serving the console bundle built into this folder, its screen calling the services named.
  pub async fn with_bundle_calling(folder: &std::path::Path, calls: &[&str]) -> Served {
    Self::serving(Setup {
      bundle: Some(folder),
      calls: calls.iter().map(|call| (*call).to_owned()).collect(),
      ..Setup::default()
    })
    .await
  }

  /// The service judging the keys it is handed by the account service at this address.
  pub async fn keyed(account: &str) -> Served {
    let service = bmo_brain::chain::AccountService {
      address: account.to_owned(),
      token: "the-account-token".to_owned(),
      key: None,
    };
    Self::serving(Setup {
      keys: Some(bmo_brain::chain::Keys::over(&service)),
      ..Setup::default()
    })
    .await
  }

  async fn serving(setup: Setup<'_>) -> Served {
    let Setup {
      bundle,
      calls,
      classifier,
      embedding,
      keys,
      reranker,
      rules,
    } = setup;
    let scratch = Scratch::copy().await;
    let pool = PgPoolOptions::new().max_connections(8).connect_with(scratch.options()).await.unwrap();
    let mut store = Store::over(pool).embedding(embedding).reranking(reranker).classifying(classifier);
    // A busy machine's recall is not cut short unless a test says when.
    store = store.by(rules.unwrap_or_else(|| Rules {
      recall_ms: 60_000,
      ..Rules::default()
    }));
    store.load_vectors().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let console = match bundle {
      Some(folder) => Console::over(CONSOLE_TOKEN.to_owned(), folder, calls),
      None => Console {
        token: CONSOLE_TOKEN.to_owned(),
        bundle: None,
        calls,
      },
    };
    let (stop, stopping) = Stopping::new();
    let brain = Brain {
      store: store.clone(),
      token: TOKEN.to_owned(),
      console: Some(console),
      keys,
      stopping,
    };
    let serving = tokio::spawn(async move {
      axum::serve(listener, router(brain)).await.unwrap();
    });
    let client = BrainClient::new(&base, TOKEN).unwrap();
    Served {
      store,
      client,
      base,
      serving,
      stop,
      scratch,
    }
  }

  /// The service's stop raised, as a SIGTERM raises it.
  pub fn stop(&self) {
    self.stop.send_replace(true);
  }

  /// A client presenting another token.
  pub fn with_token(&self, token: &str) -> BrainClient {
    BrainClient::new(&self.base, token).unwrap()
  }

  /// The database's address, as a caller handed one opens it.
  pub fn address(&self) -> String {
    self.scratch.address()
  }

  /// The events published so far, every kind.
  pub async fn event_kinds(&self) -> Vec<String> {
    let page = self.client.events(&bmo_brain_client::EventsQuery::default()).await.unwrap();
    page.items.into_iter().map(|event| event.kind).collect()
  }
}

impl Drop for Served {
  fn drop(&mut self) {
    self.serving.abort();
  }
}

/// An empty database of the test's own, not even the migrations' record in it, for a test that lays down what
/// an install already holds before the service migrates it; dropped when the guard goes.
pub struct Bare {
  scratch: Scratch,
}

impl Bare {
  pub async fn blank() -> Bare {
    Bare {
      scratch: Scratch::blank().await,
    }
  }

  pub async fn connect(&self) -> PgConnection {
    self.scratch.connect().await
  }

  /// A pool over the database, as the service holds one.
  pub async fn pool(&self) -> sqlx::PgPool {
    sqlx::postgres::PgPoolOptions::new()
      .max_connections(2)
      .connect_with(self.scratch.options())
      .await
      .unwrap()
  }
}

/// A client calling as the console relays an administrator's screen: the console's token and the role.
pub fn console(served: &Served) -> BrainClient {
  let mut headers = reqwest::header::HeaderMap::new();
  headers.insert("Owner-Role", reqwest::header::HeaderValue::from_static("administrator"));
  let http = reqwest::Client::builder().default_headers(headers).build().unwrap();
  served.with_token(CONSOLE_TOKEN).with_http(http)
}

/// Waits until this many statements of the connection's database wait on a lock.
pub async fn locked_out(watching: &mut PgConnection, count: i64) {
  let from = std::time::Instant::now();
  loop {
    let waiting: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
    )
    .fetch_one(&mut *watching)
    .await
    .unwrap();
    if waiting == count {
      return;
    }
    assert!(from.elapsed().as_secs() < 60, "{waiting} wait");
    tokio::task::yield_now().await;
  }
}

/// The failure a call came to: its status and code.
pub fn refused<T: std::fmt::Debug>(answer: bmo_brain_client::Answer<T>) -> (u16, String) {
  match answer {
    Err(bmo_brain_client::ClientFailure::Answered {
      status,
      answer: Some(answer),
    }) => (status, answer.code),
    other => panic!("a refusal was due, and the call came to {other:?}"),
  }
}

/// Labels from pairs.
pub fn labels(pairs: &[(&str, &str)]) -> bmo_brain_client::Labels {
  pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
}

pub fn subject(kind: &str, key: &str) -> SubjectKey {
  SubjectKey {
    kind: kind.to_owned(),
    key: key.to_owned(),
  }
}

/// A brain made for `agent-a`.
pub async fn brain_of(client: &BrainClient) -> i64 {
  brain_for(client, "agent-a").await
}

/// A brain made for the agent named.
pub async fn brain_for(client: &BrainClient, agent: &str) -> i64 {
  client
    .brain_add(&NewBrain {
      account_key: "account-a".to_owned(),
      agent_key: agent.to_owned(),
      name: None,
      kind: None,
      listed: None,
    })
    .await
    .unwrap()
    .id
}
