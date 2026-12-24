//! The memory tool (docs/boundary-api.md, 「The memory tool」): one call handed by the tool host on standard
//! input, answered on standard output. It finds the brain through the data root's env file, the agent's brain
//! by the run's agent, and reads and writes an agent's room memories with the brain's own routes.

use bmo_brain_client::{
  BrainClient, ClientFailure, Learning, MemoriesQuery, MemoryMove, MemoryStatus, MemoryVersion, NewMemory,
  NodeWant, Restoration, Source, SubjectsQuery,
};
use brain_tool_session::{AGENT_VARIABLE, Answer, Handed, Session, brain_at, brain_id, room_of, subject};
use serde::Deserialize;
use serde_json::{Value, json};

/// Who the tool writes as.
pub const ACTOR: &str = "agent-session";

/// The types a call may name.
pub const TYPES: [&str; 5] = ["promise", "check", "followup", "rule", "state"];

/// The entries the manifest declares, by their names.
pub const ENTRIES: [&str; 7] = [
  "memory_list",
  "memory_add",
  "memory_update",
  "memory_done",
  "memory_retire",
  "memory_revive",
  "memory_candidate",
];

/// The agent whose brain the call writes: the run's agent, else the record's holder.
pub fn agent_of(session: &Session) -> Result<String, String> {
  session
    .run_variable(AGENT_VARIABLE)
    .or_else(|| Some(session.holder_name.clone()).filter(|holder| !holder.is_empty()))
    .ok_or_else(|| format!("the call names no agent: neither {AGENT_VARIABLE} nor the record's holder"))
}

fn failed(why: ClientFailure) -> String {
  why.to_string()
}

/// The arguments of a list.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ListArgs {
  #[serde(rename = "type", default)]
  pub kind: Option<String>,
  #[serde(default)]
  pub all: Option<bool>,
  #[serde(default)]
  pub global: Option<bool>,
  #[serde(default)]
  pub chat: Option<i64>,
}

/// The arguments of an add.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AddArgs {
  #[serde(rename = "type", default)]
  pub kind: Option<String>,
  #[serde(default)]
  pub action: Option<String>,
  #[serde(default)]
  pub situations: Option<Vec<NodeWant>>,
  #[serde(default)]
  pub matters: Option<Vec<NodeWant>>,
  #[serde(default)]
  pub slug: Option<String>,
  #[serde(default)]
  pub global: Option<bool>,
  #[serde(default)]
  pub chat: Option<i64>,
  #[serde(rename = "for", default)]
  pub for_: Option<i64>,
}

/// The arguments of an update.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct UpdateArgs {
  #[serde(default)]
  pub memory: Option<String>,
  #[serde(default)]
  pub action: Option<String>,
}

/// The arguments of a done.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct DoneArgs {
  #[serde(default)]
  pub memory: Option<String>,
  #[serde(default)]
  pub text: Option<String>,
}

/// The arguments of a retire and of a candidate.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReasonedArgs {
  #[serde(default)]
  pub memory: Option<String>,
  #[serde(default)]
  pub why: Option<String>,
}

/// The arguments of a revive.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReviveArgs {
  #[serde(default)]
  pub memory: Option<String>,
}

/// One entry called with the arguments that matter to it, after they read.
#[derive(Clone, Debug)]
pub enum Call {
  List {
    kind: Option<String>,
    all: bool,
    global: bool,
    chat: Option<i64>,
  },
  Add {
    kind: String,
    action: String,
    situations: Vec<NodeWant>,
    matters: Vec<NodeWant>,
    slug: Option<String>,
    global: bool,
    chat: Option<i64>,
    person: Option<i64>,
  },
  Update {
    memory: String,
    action: String,
  },
  Done {
    memory: String,
    text: Option<String>,
  },
  Retire {
    memory: String,
    why: String,
  },
  Revive {
    memory: String,
  },
  Candidate {
    memory: String,
    why: String,
  },
}

fn read<T: serde::de::DeserializeOwned>(arguments: &Value) -> Result<T, String> {
  serde_json::from_value(arguments.clone()).map_err(|why| format!("the arguments did not read: {why}"))
}

fn required(value: Option<String>, name: &str) -> Result<String, String> {
  value.filter(|value| !value.is_empty()).ok_or_else(|| format!("{name} is required"))
}

fn named_type(kind: &str) -> Result<(), String> {
  if TYPES.contains(&kind) {
    Ok(())
  } else {
    Err(format!("type is {kind:?}; it is promise, check, followup, rule or state"))
  }
}

fn kept(value: Option<String>) -> Option<String> {
  value.filter(|value| !value.is_empty())
}

/// The entry named by `entry`, its arguments read and the required ones checked.
pub fn parse(entry: &str, arguments: &Value) -> Result<Call, String> {
  let name = entry.rsplit('/').next().unwrap_or(entry);
  match name {
    "memory_list" => {
      let args: ListArgs = read(arguments)?;
      let kind = match args.kind {
        Some(kind) => {
          named_type(&kind)?;
          Some(kind)
        }
        None => None,
      };
      Ok(Call::List {
        kind,
        all: args.all.unwrap_or(false),
        global: args.global.unwrap_or(false),
        chat: args.chat,
      })
    }
    "memory_add" => {
      let args: AddArgs = read(arguments)?;
      let kind = required(args.kind, "type")?;
      named_type(&kind)?;
      let action = required(args.action, "action")?;
      Ok(Call::Add {
        kind,
        action,
        situations: args.situations.unwrap_or_default(),
        matters: args.matters.unwrap_or_default(),
        slug: kept(args.slug),
        global: args.global.unwrap_or(false),
        chat: args.chat,
        person: args.for_,
      })
    }
    "memory_update" => {
      let args: UpdateArgs = read(arguments)?;
      Ok(Call::Update {
        memory: required(args.memory, "memory")?,
        action: required(args.action, "action")?,
      })
    }
    "memory_done" => {
      let args: DoneArgs = read(arguments)?;
      Ok(Call::Done {
        memory: required(args.memory, "memory")?,
        text: kept(args.text),
      })
    }
    "memory_retire" => {
      let args: ReasonedArgs = read(arguments)?;
      Ok(Call::Retire {
        memory: required(args.memory, "memory")?,
        why: required(args.why, "why")?,
      })
    }
    "memory_revive" => {
      let args: ReviveArgs = read(arguments)?;
      Ok(Call::Revive {
        memory: required(args.memory, "memory")?,
      })
    }
    "memory_candidate" => {
      let args: ReasonedArgs = read(arguments)?;
      Ok(Call::Candidate {
        memory: required(args.memory, "memory")?,
        why: required(args.why, "why")?,
      })
    }
    other => Err(format!("the tool holds no entry {other}")),
  }
}

/// The room's subject, where one stands, by the chat id the room is keyed by.
async fn room_subject(client: &BrainClient, brain: i64, chat: &str) -> Result<Option<i64>, String> {
  let page = client
    .subjects(
      brain,
      &SubjectsQuery {
        kind: Some("room".to_owned()),
        key: Some(chat.to_owned()),
        limit: Some(2),
        ..Default::default()
      },
    )
    .await
    .map_err(failed)?;
  match page.items.as_slice() {
    [subject] => Ok(Some(subject.id)),
    [] => Ok(None),
    _ => Err(format!("the brain holds more than one room subject for the room {chat:?}")),
  }
}

/// The id of the memory a call names: the id itself where it is all digits, else the key among live rows.
async fn resolve_memory(client: &BrainClient, brain: i64, named: &str) -> Result<i64, String> {
  if !named.is_empty() && named.bytes().all(|byte| byte.is_ascii_digit()) {
    let id: i64 = named.parse().map_err(|_| format!("the memory id {named:?} does not read"))?;
    return match client.memory(brain, id).await {
      Ok(_) => Ok(id),
      Err(ClientFailure::Answered { status: 404, .. }) => Err(format!("no memory with id {id} was found")),
      Err(why) => Err(failed(why)),
    };
  }
  let page = client
    .memories(
      brain,
      &MemoriesQuery {
        key: Some(named.to_owned()),
        status: Some("active,pending".to_owned()),
        ..Default::default()
      },
    )
    .await
    .map_err(failed)?;
  match page.items.as_slice() {
    [memory] => Ok(memory.id),
    [] => Err(format!("no live memory has the key {named:?}")),
    _ => Err(format!("more than one live memory has the key {named:?}")),
  }
}

/// One list's lines, as the structured value and as the text; a line saying so where nothing stands.
fn lines_answer(lines: Vec<String>) -> Answer {
  let lines = if lines.is_empty() { vec!["No memories stand.".to_owned()] } else { lines };
  let text = lines.join("\n");
  Answer::with_text(text, json!({ "lines": lines }))
}

/// One entry called with its arguments under the session, answered.
pub async fn answer(handed: Handed) -> Result<Answer, String> {
  let name = handed.entry_among(&ENTRIES)?.to_owned();
  let call = match parse(&name, &handed.arguments) {
    Ok(call) => call,
    Err(why) => return Ok(Answer::refusal(why)),
  };
  let client = match brain_at(&handed.session) {
    Ok(client) => client,
    Err(why) => return Ok(Answer::refusal(why)),
  };
  let agent = match agent_of(&handed.session) {
    Ok(agent) => agent,
    Err(why) => return Ok(Answer::refusal(why)),
  };
  let brain = match brain_id(&client, &agent).await {
    Ok(id) => id,
    Err(why) => return Ok(Answer::refusal(why)),
  };
  let answered = entry(&client, brain, &handed.session, call).await;
  Ok(match answered {
    Ok(answer) => answer,
    Err(why) => Answer::refusal(why),
  })
}

/// One entry called with its arguments, its failure answered as a refusal.
async fn entry(client: &BrainClient, brain: i64, session: &Session, call: Call) -> Result<Answer, String> {
  match call {
    Call::List {
      kind,
      all,
      global,
      chat,
    } => {
      let room = if global { None } else { chat.map(|id| id.to_string()).or_else(|| room_of(session)) };
      let subject_id = match room {
        Some(chat) => match room_subject(client, brain, &chat).await? {
          Some(id) => Some(id),
          None => return Ok(lines_answer(Vec::new())),
        },
        None => None,
      };
      // A rule an older writer left is of the type situation.
      let kind = kind.map(|kind| if kind == "rule" { "rule,situation".to_owned() } else { kind });
      let page = client
        .memories(
          brain,
          &MemoriesQuery {
            kind,
            status: if all { None } else { Some("active".to_owned()) },
            subject_id,
            ..Default::default()
          },
        )
        .await
        .map_err(failed)?;
      // A global row is one tied to no room: the brain lists by subject and has no filter for its absence,
      // so the roomless rows are picked here.
      let lines: Vec<String> = page
        .items
        .iter()
        .filter(|memory| !global || memory.subjects.iter().all(|about| about.kind != "room"))
        .map(|memory| {
          let mark = if memory.fixed { ", fixed" } else { "" };
          format!("#{} [{}{mark}] {}", memory.id, memory.kind, memory.text)
        })
        .collect();
      Ok(lines_answer(lines))
    }
    Call::Add {
      kind,
      action,
      situations,
      matters,
      slug,
      global,
      chat,
      person,
    } => {
      let mut subjects = Vec::new();
      if !global && let Some(chat) = chat.map(|id| id.to_string()).or_else(|| room_of(session)) {
        subjects.push(subject("room", &chat));
      }
      if let Some(person) = person {
        subjects.push(subject("person", &person.to_string()));
      }
      // A row tied to nodes is written by a learning, which writes it and its ties whole.
      let memory = if situations.is_empty() && matters.is_empty() {
        client
          .memory_add(
            brain,
            &NewMemory {
              key: slug,
              kind: kind.clone(),
              text: action,
              subjects,
              status: Some(MemoryStatus::Active),
              actor_name: ACTOR.to_owned(),
              ..Default::default()
            },
          )
          .await
          .map_err(failed)?
      } else {
        client
          .learn(
            brain,
            &Learning {
              key: slug,
              kind: kind.clone(),
              text: action,
              subjects,
              source: Source::Own,
              situations,
              matters,
              actor_name: ACTOR.to_owned(),
              importance: None,
              confirms: vec![],
              strengthens: None,
              replaces: vec![],
              grounds: vec![],
              concepts: vec![],
              ends: vec![],
              valid_from: None,
              recall_condition: None,
              release_condition: None,
              schedule: None,
              session_key: None,
              probe: None,
              layer_id: None,
              labels: Default::default(),
              internal_only: None,
              shared: None,
              locked: None,
              standing: None,
              fixed: None,
            },
          )
          .await
          .map_err(failed)?
          .written
          .ok_or_else(|| "the brain wrote no row".to_owned())?
      };
      let status = memory.status.name();
      let line = format!("Memory #{} [{}] is {}.", memory.id, kind, status);
      let mut answered = json!({ "memoryId": memory.id, "type": kind, "status": status });
      if !memory.nodes.is_empty() {
        answered["nodes"] = json!(memory.nodes);
      }
      Ok(Answer::with_text(line, answered))
    }
    Call::Update { memory, action } => {
      let id = resolve_memory(client, brain, &memory).await?;
      let version = client
        .memory_version(
          brain,
          id,
          &MemoryVersion {
            text: Some(action),
            actor_name: ACTOR.to_owned(),
            ..Default::default()
          },
        )
        .await
        .map_err(failed)?;
      Ok(Answer::structured(json!({
        "memoryId": version.id,
        "lineageId": version.lineage_id,
        "status": version.status.name(),
      })))
    }
    Call::Done { memory, text } => {
      let id = resolve_memory(client, brain, &memory).await?;
      let moved = client
        .memory_move(
          brain,
          id,
          &MemoryMove {
            status: MemoryStatus::Done,
            at: None,
            actor_name: ACTOR.to_owned(),
            reason: None,
            text,
            standing: None,
          },
        )
        .await
        .map_err(failed)?;
      Ok(Answer::structured(json!({ "memoryId": moved.id, "status": moved.status.name() })))
    }
    Call::Retire { memory, why } => {
      let id = resolve_memory(client, brain, &memory).await?;
      let moved = client
        .memory_move(
          brain,
          id,
          &MemoryMove {
            status: MemoryStatus::Invalidated,
            at: None,
            actor_name: ACTOR.to_owned(),
            reason: Some(why),
            text: None,
            standing: None,
          },
        )
        .await
        .map_err(failed)?;
      Ok(Answer::structured(json!({ "memoryId": moved.id, "status": moved.status.name() })))
    }
    Call::Revive { memory } => {
      let id = resolve_memory(client, brain, &memory).await?;
      let restored = client
        .memory_restore(
          brain,
          id,
          &Restoration {
            text: None,
            actor_name: ACTOR.to_owned(),
            labels: None,
            standing: None,
          },
        )
        .await
        .map_err(failed)?;
      Ok(Answer::structured(json!({
        "memoryId": restored.id,
        "lineageId": restored.lineage_id,
        "status": restored.status.name(),
      })))
    }
    Call::Candidate { memory, why } => {
      let id = resolve_memory(client, brain, &memory).await?;
      let moved = client
        .memory_move(
          brain,
          id,
          &MemoryMove {
            status: MemoryStatus::Pending,
            at: None,
            actor_name: ACTOR.to_owned(),
            reason: Some(why),
            text: None,
            standing: None,
          },
        )
        .await
        .map_err(failed)?;
      Ok(Answer::structured(json!({ "memoryId": moved.id, "status": moved.status.name() })))
    }
  }
}

/// The one request on standard input answered on standard output; the exit code.
pub async fn answer_standard_io() -> std::process::ExitCode {
  brain_tool_session::answer_standard_io("memory-tool", answer).await
}
