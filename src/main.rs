//! The `bmo-brain` command (docs/boundary-api.md, 「Configuration」 and 「The harness plugin」): `serve` runs
//! the migrations, reads the vectors in, stands the clock and the embedder and answers the routes until it is
//! told to stop; `embed` embeds every live row lacking a vector of the configuration's model; `health` ends 0
//! only where the service its configuration names answers ready; `console-reach` prints how a console reaches
//! it; `mcp` serves the harness tools over MCP on standard input and output; `openapi` prints the OpenAPI
//! document; `chain declare` declares the brain's kinds of the delegation chain; `base candidates` raises the
//! candidates of the base from a source brain; `nodes` moves standing memories onto nodes.

use std::path::PathBuf;
use std::process::ExitCode;

use bmo_brain::api::console::{Console, bundle_beside_binary};
use bmo_brain::api::{Brain, Stopping, router};
use bmo_brain::clock;
use bmo_brain::config::Config;
use bmo_brain::mcp::BrainServer;
use bmo_brain::openapi::openapi_json;
use bmo_brain::receiver::{self, Receiver};
use bmo_brain::store::Store;
use bmo_brain::waker;
use bmo_brain_client::BrainClient;
use clap::{Parser, Subcommand};
use rmcp::ServiceExt;
use rmcp::transport::stdio;

#[derive(Parser)]
#[command(name = "bmo-brain", version = bmo_brain::VERSION, about = "The brain service and its command.")]
struct Command {
  /// The configuration file; `BMO_BRAIN_CONFIG` where none is given.
  #[arg(long, global = true, env = "BMO_BRAIN_CONFIG")]
  config: Option<PathBuf>,
  #[command(subcommand)]
  verb: Verb,
}

#[derive(Subcommand)]
enum Verb {
  /// Runs the migrations, then answers the routes until the process is told to stop.
  Serve,
  /// Whether the service the configuration names answers ready: exit code 0 where it does, 1 where not.
  Health,
  /// How a console reaches the service, as one JSON object the testbed's console probe reads; it prints both
  /// the console's credential and the service's token.
  ConsoleReach,
  /// Serves the harness tools over MCP on standard input and output, calling the brain at one address.
  Mcp {
    /// The base address the brain's routes stand at.
    #[arg(long, value_name = "url", env = "BRAIN_URL")]
    brain: String,
    /// The brain's bearer token.
    #[arg(long, env = "BRAIN_TOKEN", hide_env_values = true, default_value = "")]
    token: String,
  },
  /// Prints the OpenAPI document.
  Openapi,
  /// Writes the env file the brain's tool reads the service's address and token from, under the data root.
  ToolEnv {
    /// The data root; the configuration's where none is given.
    #[arg(long, value_name = "dir")]
    data_root: Option<PathBuf>,
  },
  /// Embeds every live row lacking a vector of the configuration's model, and deletes the other models' vectors
  /// once none lacks one.
  Embed,
  /// The brain's kinds of the delegation chain.
  Chain {
    #[command(subcommand)]
    word: ChainWord,
  },
  /// The base every agent may read.
  Base {
    #[command(subcommand)]
    word: BaseWord,
  },
  /// Standing memories moved onto nodes: proposed, applied, undone.
  Nodes {
    #[command(subcommand)]
    word: NodesWord,
  },
  /// A holder's standing set, declared from a file or withdrawn.
  Holder {
    #[command(subcommand)]
    word: HolderWord,
  },
}

#[derive(Subcommand)]
enum NodesWord {
  /// Asks the classifier what each untied memory is about and writes its answers into a file, going on from
  /// where the file stops; writes nothing into the store.
  Propose {
    #[arg(
      long,
      value_name = "id",
      required_unless_present = "every_brain",
      conflicts_with = "every_brain"
    )]
    brain: Option<i64>,
    #[arg(long)]
    every_brain: bool,
    /// Reads at most this many memories of each brain.
    #[arg(long)]
    limit: Option<usize>,
    #[arg(long, value_name = "file")]
    out: PathBuf,
    /// A person who is the agent itself, never offered as whom a memory is about; repeatable.
    #[arg(
      long = "self",
      value_name = "person key",
      requires = "brain",
      conflicts_with = "every_brain"
    )]
    own: Vec<String>,
  },
  /// Ties and merges what a proposal file says, keeping what each memory was.
  Apply { file: PathBuf },
  /// Takes back one applied run.
  Undo { run: String },
}

#[derive(Subcommand)]
enum HolderWord {
  /// Stands the holder's set the TOML file declares.
  Declare { file: PathBuf },
  /// Withdraws the holder from every brain.
  Withdraw { key: String },
}

#[derive(Subcommand)]
enum ChainWord {
  /// Declares whether the base and the org brains are read, on the account service.
  Declare,
}

#[derive(Subcommand)]
enum BaseWord {
  /// Raises the candidates of the base from a source brain: sifted by subject, judged by the classifier and
  /// written as pending rows; prints ids and counts alone.
  Candidates {
    /// The source brain.
    #[arg(long, value_name = "brainId")]
    from: i64,
    /// The subject types a memory is passed over for, beside a person and a room; comma-separated.
    #[arg(long, value_name = "types", value_delimiter = ',')]
    pass_over_types: Vec<String>,
    /// The beginnings of subject keys a memory is passed over for, case set aside; comma-separated.
    #[arg(long, value_name = "prefixes", value_delimiter = ',')]
    pass_over_keys: Vec<String>,
    /// Reads at most this many memories of the source, the oldest.
    #[arg(long)]
    limit: Option<usize>,
    /// Judges and prints the same, and writes nothing.
    #[arg(long)]
    dry_run: bool,
  },
}

async fn stopped() {
  let interrupted = tokio::signal::ctrl_c();
  let terminated = async {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
      Ok(mut terminate) => {
        terminate.recv().await;
      }
      Err(_) => std::future::pending::<()>().await,
    }
  };
  tokio::select! {
    _ = interrupted => {}
    () = terminated => {}
  }
}

async fn serve(config: &Config) -> Result<(), String> {
  let store = Store::lazy(&config.database)?
    .by(config.rules.clone())
    .embedding(config.embedding.clone())
    .reranking(config.reranker.clone())
    .classifying(config.classifier.clone())
    .scheduling(config.schedule.clone());
  store.migrate().await.map_err(|why| format!("the migrations: {why}"))?;
  // The vectors of the current model read in, then the embedder standing: it first fills every live row lacking
  // one (docs/design.md, 「Vectors」).
  let vectorised = store.load_vectors().await.map_err(|why| format!("the vectors: {why}"))?;
  if store.vectors.configured() {
    println!("bmo-brain: {vectorised} vectors read in");
  }
  let held = store.hold_brains().await.map_err(|why| format!("the brains: {why}"))?;
  println!("bmo-brain: {held} brains read in");
  let embedder = bmo_brain::store::vectors::stand(store.clone());
  let listener = tokio::net::TcpListener::bind(&config.listen)
    .await
    .map_err(|why| format!("{}: {why}", config.listen))?;
  println!("bmo-brain: answering on {}", config.listen);
  let clock = clock::stand(store.clone());
  let receiver = config.data_root.clone().map(|data_root| Receiver {
    data_root,
    wait: receiver::WAIT,
  });
  let waker = waker::stand(store.clone(), receiver);
  let console = config.console.as_ref().map(|console| {
    let folder = console.bundle.clone().or_else(bundle_beside_binary).unwrap_or_default();
    Console::over(console.token.clone(), &folder, console.calls.clone())
  });
  let (raise, stopping) = Stopping::new();
  // The account service, where one is named: it judges the units that call under a key, and takes the relations the
  // brain's design allows, declared in the background so a service that does not answer holds nothing up.
  let account = bmo_brain::chain::account_service(config.data_root.as_deref()).unwrap_or_else(|why| {
    eprintln!("bmo-brain: the account service is not used: {why}");
    None
  });
  let keys = account.as_ref().map(bmo_brain::chain::Keys::over);
  let declaring = account.map(|service| {
    let data_root = config.data_root.clone();
    tokio::spawn(async move {
      println!(
        "bmo-brain: {}",
        bmo_brain::chain::declare_relations(&service, data_root.as_deref()).await
      );
    })
  });
  let brain = Brain {
    store,
    token: config.token.clone(),
    console,
    keys,
    stopping,
  };
  // Both roads answer this router: the address configured, and the machine's socket beside its port.
  let served = bmo_app_transport::serving(listener, router(brain))
    .with_graceful_shutdown(async move {
      stopped().await;
      let _ = raise.send(true);
    })
    .await
    .map_err(|why| why.to_string());
  clock.abort();
  waker.abort();
  embedder.abort();
  if let Some(declaring) = declaring {
    declaring.abort();
  }
  served
}

/// Every live row lacking a vector of the configuration's model embedded, the other models' vectors deleted once
/// none lacks one; prints how many it embedded.
async fn embed(config: &Config) -> Result<(), String> {
  if config.embedding.is_none() {
    return Err("the configuration names no [embedding]".to_owned());
  }
  let store = Store::lazy(&config.database)?
    .by(config.rules.clone())
    .embedding(config.embedding.clone());
  let embedded = store.embed_backlog().await.map_err(|why| why.to_string())?;
  println!("embedded {embedded}");
  Ok(())
}

async fn mcp(brain: &str, token: String) -> Result<(), String> {
  let server = BrainServer::new(BrainClient::new(brain, token)?);
  let served = server
    .serve(stdio())
    .await
    .map_err(|why| format!("the MCP session did not start: {why}"))?;
  served
    .waiting()
    .await
    .map(drop)
    .map_err(|why| format!("the MCP session ended in a failure: {why}"))
}

fn configured(path: Option<&PathBuf>) -> Result<Config, String> {
  let path = path.ok_or("--config names no configuration file")?;
  Config::read(path).map_err(|why| format!("the configuration could not be read: {why}"))
}

/// The kinds declared on the account service the environment or the data root names; nothing where none is
/// named.
async fn chain_declare(config: &Config) -> Result<(), String> {
  match bmo_brain::chain::account_service(config.data_root.as_deref())? {
    None => {
      println!("no account service is named; nothing declared");
      Ok(())
    }
    Some(service) => {
      for key in bmo_brain::chain::declare(&service).await? {
        println!("declared {key}");
      }
      Ok(())
    }
  }
}

/// The candidates of the base raised, or judged alone in a dry run, as lines of ids and counts.
async fn base_candidates(config: &Config, run: bmo_brain::base::Run) -> Result<(), String> {
  let store = Store::lazy(&config.database)?.by(config.rules.clone());
  let came = bmo_brain::base::raise(&store, config.classifier.as_ref(), &run).await?;
  for (source, written) in &came.candidates {
    let base = written.map_or_else(|| "-".to_owned(), |id| id.to_string());
    println!("candidate {source} base {base}");
  }
  let sifted = &came.sifted;
  println!(
    "considered {} person-or-room {} type {} key {} raised {} judged {} fits {} does-not-fit {} unjudged {} \
     written {}",
    sifted.considered,
    sifted.person_or_room,
    sifted.by_type,
    sifted.by_key,
    sifted.raised,
    came.judged,
    came.fits,
    came.does_not_fit,
    came.unjudged,
    came.written
  );
  for (kind, count) in &sifted.passed_over {
    println!("passed-over {kind} {count}");
  }
  for failure in &came.failures {
    eprintln!("bmo-brain: {failure}");
  }
  Ok(())
}

/// A move's command, the store reading by meaning so near nodes and near rows are seen.
async fn nodes(config: &Config, word: NodesWord) -> Result<(), String> {
  let store = Store::lazy(&config.database)?
    .by(config.rules.clone())
    .embedding(config.embedding.clone());
  store.load_vectors().await.map_err(|why| format!("the vectors: {why}"))?;
  match word {
    NodesWord::Propose {
      brain,
      every_brain: _,
      limit,
      out,
      own,
    } => {
      let classifier = config.classifier.as_ref().ok_or("the configuration names no [classifier]")?;
      let brains = match brain {
        Some(brain) => vec![brain],
        None => store.movable_brains().await.map_err(|why| why.to_string())?,
      };
      let run = bmo_brain::nodes::Run { brains, limit, own };
      let came = bmo_brain::nodes::propose(&store, classifier, &run, &out).await?;
      for failure in &came.failures {
        eprintln!("bmo-brain: {failure}");
      }
      println!(
        "situations {} matters {} rows {} unanswered {} instructions-left {} pairs {} merged {}",
        came.situations, came.matters, came.rows, came.unanswered, came.unframed, came.pairs, came.merges
      );
    }
    NodesWord::Apply { file } => {
      let (run, proposal) = bmo_brain::nodes::read_proposal(&file)?;
      let came = store.apply_moves(&run, &proposal).await.map_err(|why| why.to_string())?;
      for failure in &came.failures {
        eprintln!("bmo-brain: {failure}");
      }
      println!(
        "run {run} nodes {} tied {} merged {} left {} changed {} done {} failed {}",
        came.nodes,
        came.tied,
        came.merged,
        came.left,
        came.changed,
        came.done,
        came.failures.len()
      );
      // What a model too slow for one write left without a vector.
      if config.embedding.is_some() {
        let embedded = store.embed_backlog().await.map_err(|why| why.to_string())?;
        println!("embedded {embedded}");
      }
    }
    NodesWord::Undo { run } => {
      let came = store.undo_moves(&run).await.map_err(|why| why.to_string())?;
      println!(
        "run {run} unmerged {} untied {} closed {} left {}",
        came.unmerged, came.untied, came.closed, came.left
      );
    }
  }
  Ok(())
}

/// The verb carried out, the configuration read for those that take one; why not where it failed.
async fn run(path: Option<PathBuf>, verb: Verb) -> Result<ExitCode, String> {
  let config = || configured(path.as_ref());
  match verb {
    Verb::Serve => serve(&config()?).await?,
    Verb::Health => bmo_brain::health::ask(&config()?).await?,
    Verb::ConsoleReach => println!("{}", config()?.console_reach()?),
    Verb::Embed => embed(&config()?).await?,
    Verb::Mcp { brain, token } => mcp(&brain, token).await?,
    Verb::Nodes { word } => nodes(&config()?, word).await?,
    Verb::Holder { word } => {
      let outcome = match word {
        HolderWord::Declare { file } => bmo_brain::holder::declare(&file).await,
        HolderWord::Withdraw { key } => bmo_brain::holder::withdraw(&key).await,
      };

      println!("{}", outcome.line);

      return Ok(ExitCode::from(outcome.code));
    }
    Verb::Openapi => print!("{}", openapi_json()),
    Verb::ToolEnv { data_root } => {
      let config = config()?;
      let root = data_root
        .or_else(|| config.data_root.clone())
        .ok_or("--data-root names no data root, and the configuration names none")?;
      match bmo_brain::tool_env::write_env(&config, &root)? {
        bmo_brain::tool_env::Written::Written(path) => println!("written {}", path.display()),
        bmo_brain::tool_env::Written::Unchanged(path) => println!("unchanged {}", path.display()),
      }
    }
    Verb::Chain {
      word: ChainWord::Declare,
    } => chain_declare(&config()?).await?,
    Verb::Base {
      word:
        BaseWord::Candidates {
          from,
          pass_over_types,
          pass_over_keys,
          limit,
          dry_run,
        },
    } => {
      let config = config()?;
      let run = bmo_brain::base::Run {
        from,
        pass_over: bmo_brain::store::base::PassOver {
          types: pass_over_types,
          key_prefixes: pass_over_keys,
        },
        limit,
        dry_run,
      };
      base_candidates(&config, run).await?
    }
  }
  Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn main() -> ExitCode {
  let Command { config, verb } = Command::parse();
  run(config, verb).await.unwrap_or_else(|why| {
    eprintln!("bmo-brain: {why}");
    ExitCode::FAILURE
  })
}
