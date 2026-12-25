//! The brain's tool (docs/boundary-api.md, 「Its tool」): one call handed by the tool host on standard input,
//! answered on standard output. It finds the brain through the data root's env file, the agent's brain by the
//! turn's agent, and answers each entry with one call of the brain's client; a reading also asks the platform's
//! base, unless the record turns it off, and the brains of the agents agency pairs the agent with.

mod agency;
mod promises;

use bmo_brain_client::{
  AddressedPerson, BrainClient, BrainKind, BrainsQuery, ClientFailure, Confirmations, ConflictCandidate,
  ConflictsQuery, ConflictsSettled, Consolidated, DuplicateCandidate, DuplicatesQuery, Fold, Learning,
  MemoriesQuery, Memory, MemoryFix, MemoryMerge, MemoryMove, MemoryStatus, Moment, NewMemory, NodeWant,
  Only, Order, OrderVerdict, PairsApart, PeopleQuery, Recall, RecallAsk, SharedRecallAsk, SharedRoomQuery,
  SharedSimilarAsk, SimilarAsk, Source, SubjectKey, UnconsolidatedQuery,
};
use brain_tool_session::{
  AGENT_VARIABLE, Answer, Handed, Session, brain_at, brain_id, room_of, subject, variable,
};
use futures_util::future::join_all;
use serde_json::{Value, json};

/// The variable naming the chat agent a run works for, whose brain its calls read and write.
pub const BRAIN_AGENT_VARIABLE: &str = "BMO_BRAIN_AGENT";
/// The record's variable naming the turn's run, the key of the marks its calls leave and a fold clears.
const RUN_VARIABLE: &str = "BMO_RUN_NAME";
/// The variable of the process's environment naming that key where the record names no run.
const SESSION_KEY_VARIABLE: &str = "BMO_SESSION_KEY";
/// The variable turning the base off for the session's readings, where it says `off`.
pub const BASE_VARIABLE: &str = "BMO_BRAIN_BASE";
/// The variable turning the recall of each step of a turn off for the session, where it says `off`.
pub const LOOP_RECALL_VARIABLE: &str = "BMO_BRAIN_LOOP_RECALL";

/// The account key and the agent key the base is filed under, an org brain (docs/design.md, 「The base」).
pub const BASE_KEY: &str = "platform";

/// The label naming the brain a memory of the base was raised from.
pub const SOURCE_BRAIN_LABEL: &str = "sourceBrainId";

/// The capability a chat agent's own session holds, and the one a run working for a chat agent holds.
pub const CHAT_CAPABILITY: &str = "room.chat";
pub const LESSONS_CAPABILITY: &str = "brain.lessons";

/// Who the tool writes as.
pub const ACTOR: &str = "agent-session";

/// The entries the manifest declares, by their names.
pub const ENTRIES: [&str; 17] = [
  "brain_episode",
  "brain_similar",
  "brain_learn",
  "brain_schedule",
  "brain_move",
  "brain_confirm",
  "brain_fix",
  "brain_list",
  "brain_recall",
  "brain_unconsolidated",
  "brain_consolidated",
  "brain_fold",
  "brain_conflicts",
  "brain_settled",
  "brain_duplicates",
  "brain_merge",
  "brain_apart",
];

/// Whether the session is a run working for a chat agent's brain rather than its own: it holds the narrower
/// lessons form and not a chat agent's own entries.
fn works_for_another(session: &Session) -> bool {
  let holds = |capability: &str| session.capabilities.iter().any(|held| held == capability);

  holds(LESSONS_CAPABILITY) && !holds(CHAT_CAPABILITY)
}

/// The agent whose brain the call writes: the chat agent the run works for, else the run's agent, else the
/// record's holder. A run working for another agent's brain has that agent alone, never its own.
pub fn agent_of(session: &Session) -> Result<String, String> {
  let named = |variable: &str| session.variables.get(variable).cloned().filter(|agent| !agent.is_empty());

  if works_for_another(session) {
    return named(BRAIN_AGENT_VARIABLE).ok_or_else(|| {
      format!(
        "the run works for no chat agent: its record names none in {BRAIN_AGENT_VARIABLE}, and it holds no brain of its own"
      )
    });
  }

  named(BRAIN_AGENT_VARIABLE)
    .or_else(|| session.run_variable(AGENT_VARIABLE))
    .or_else(|| Some(session.holder_name.clone()).filter(|holder| !holder.is_empty()))
    .ok_or_else(|| {
      format!(
        "the call names no agent: neither {BRAIN_AGENT_VARIABLE}, {AGENT_VARIABLE} nor the record's holder"
      )
    })
}

/// The key of the session's marks: the record's run, else the session key of the process's environment.
fn session_key_of(session: &Session) -> Option<String> {
  let run = session.variables.get(RUN_VARIABLE).cloned().filter(|run| !run.is_empty());
  run.or_else(|| variable(SESSION_KEY_VARIABLE, &[]))
}

/// Whether the session's steps are asked of the brain: unless the record says `off`.
fn recalls_steps(session: &Session) -> bool {
  session.variables.get(LOOP_RECALL_VARIABLE).is_none_or(|said| said.trim() != "off")
}

/// Whether a recall asks for the people beside its block.
fn asks_people(arguments: &Value) -> bool {
  arguments.get("people").and_then(Value::as_bool) == Some(true)
}

/// The room the people are read in: the one room among the subjects named, else the run's; none where several
/// are named.
fn people_room(arguments: &Value, session: &Session) -> Option<String> {
  let mut rooms = subjects(arguments, "subjects").into_iter().filter(|subject| subject.kind == "room");
  match (rooms.next(), rooms.next()) {
    (Some(room), None) => Some(room.key),
    (Some(_), Some(_)) => None,
    (None, _) => room_of(session),
  }
}

/// The people a recall asks for; none where they cannot be read, which leaves the recall as it is.
async fn people_of(
  client: &BrainClient,
  brain: i64,
  arguments: &Value,
  session: &Session,
) -> Option<Vec<AddressedPerson>> {
  let query = PeopleQuery {
    room: people_room(arguments, session),
  };
  client
    .people(brain, &query)
    .await
    .map_err(|why| eprintln!("the people could not be read: {why}"))
    .ok()
}

/// The same for a call that asks no recall of the brain, which has yet to find it.
async fn people_unrecalled(handed: &Handed) -> Option<Vec<AddressedPerson>> {
  let session = &handed.session;
  let client = brain_at(session).ok()?;
  let brain = brain_id(&client, &agent_of(session).ok()?).await.ok()?;
  people_of(&client, brain, &handed.arguments, session).await
}

fn failed(why: ClientFailure) -> String {
  why.to_string()
}

/// Whether the session's readings take the base in: unless the record says `off`.
pub fn reads_base(session: &Session) -> bool {
  session.variables.get(BASE_VARIABLE).is_none_or(|said| said.trim() != "off")
}

/// The base, where one stands; none where none does or it cannot be read.
pub async fn base_id(client: &BrainClient) -> Option<i64> {
  let page = client
    .brains(&BrainsQuery {
      kind: Some(BrainKind::Org),
      account_key: Some(BASE_KEY.to_owned()),
      agent_key: Some(BASE_KEY.to_owned()),
      limit: Some(1),
      ..Default::default()
    })
    .await
    .ok()?;
  page.items.first().map(|brain| brain.id)
}

/// Whether a memory of the base is one to hand this brain: active, and not raised from this brain, which holds
/// its source.
fn handed_from_base(memory: &Memory, brain: i64) -> bool {
  memory.status == MemoryStatus::Active
    && memory.labels.get(SOURCE_BRAIN_LABEL).is_none_or(|source| source != &brain.to_string())
}

fn listed_memory(m: &Memory) -> Value {
  let mut row = json!({
    "id": m.id, "type": m.kind, "text": m.text, "status": m.status, "importance": m.importance,
    "subjects": m.subjects, "validFrom": m.valid_from, "validTo": m.valid_to,
    "fixed": m.fixed,
    "lastConfirmedAt": m.last_confirmed_at,
  });
  if let Some(reason) = &m.reason {
    row["reason"] = json!(reason);
  }
  if let Some(pending_by) = &m.pending_by {
    row["pendingBy"] = json!(pending_by);
  }
  row
}

/// An order as a list shows it, with when it was first given and how it was worded.
fn listed_order(order: &Order) -> Value {
  let mut row = listed_memory(&order.memory);
  row["givenAt"] = json!(order.given_at);
  row["wordings"] = json!(order.wordings);
  row
}

fn liked_memory(m: &Memory) -> Value {
  json!({
    "id": m.id, "type": m.kind, "text": m.text, "importance": m.importance,
    "subjects": m.subjects, "validFrom": m.valid_from, "status": m.status, "fixed": m.fixed,
  })
}

/// A subject of a brain found by its type and key: its id, none where the brain holds none, or why it was not read.
async fn subject_in(
  client: &BrainClient,
  brain: i64,
  named: &SubjectKey,
) -> Result<Option<i64>, ClientFailure> {
  let page = client
    .subjects(
      brain,
      &bmo_brain_client::SubjectsQuery {
        kind: Some(named.kind.clone()),
        key: Some(named.key.clone()),
        ..Default::default()
      },
    )
    .await?;
  Ok(page.items.first().map(|found| found.id))
}

/// The same list asked of the base, for the agent's brain: its active rows less those raised from that brain;
/// none where no base stands, the list names a subject the base holds none of, or the base cannot be read.
async fn base_listed(
  client: &BrainClient,
  brain: i64,
  named: Option<&SubjectKey>,
  query: &MemoriesQuery,
) -> Vec<Value> {
  let Some(base) = base_id(client).await else {
    return vec![];
  };
  let subject_id = match named {
    None => None,
    Some(named) => match subject_in(client, base, named).await {
      Ok(Some(id)) => Some(id),
      Ok(None) | Err(_) => return vec![],
    },
  };
  let asked = MemoriesQuery {
    status: Some(MemoryStatus::Active.name().to_owned()),
    subject_id,
    ..query.clone()
  };
  match client.memories(base, &asked).await {
    Ok(page) => page.items.iter().filter(|m| handed_from_base(m, brain)).map(listed_memory).collect(),
    Err(_) => vec![],
  }
}

/// The same ask of the base, for the agent's brain: its active rows less those raised from that brain; none
/// where no base stands or it cannot be read.
async fn base_liked(client: &BrainClient, brain: i64, ask: &SimilarAsk) -> Vec<Value> {
  let Some(base) = base_id(client).await else {
    return vec![];
  };
  match client.similar(base, ask).await {
    Ok(likes) => likes.memories.iter().filter(|m| handed_from_base(m, brain)).map(liked_memory).collect(),
    Err(_) => vec![],
  }
}

/// The brains the agent reads beside its own, each under its agent's name: the one brain of each partner agency
/// names, found by the partner's account and name; a partner without exactly one is left out.
async fn shared_brains(client: &BrainClient, session: &Session, agent: &str) -> Vec<(String, i64)> {
  let partners = agency::partners(session, agent).await;
  let found = join_all(partners.into_iter().map(|partner| async move {
    let page = client
      .brains(&BrainsQuery {
        kind: Some(BrainKind::Agent),
        account_key: Some(partner.account),
        agent_key: Some(partner.name.clone()),
        limit: Some(2),
        ..Default::default()
      })
      .await
      .ok()?;
    match page.items.as_slice() {
      [brain] => Some((partner.name, brain.id)),
      _ => None,
    }
  }))
  .await;

  found.into_iter().flatten().collect()
}

/// A row of a partner's brain, saying whose it is.
fn from(mut row: Value, name: &str) -> Value {
  row["from"] = json!(name);
  row
}

/// The same list asked of each partner's shared reading in this room, its active rows alone; a partner that
/// holds none of the named subject, or cannot be read, hands nothing.
async fn shared_listed(
  client: &BrainClient,
  shared: &[(String, i64)],
  named: Option<&SubjectKey>,
  query: &MemoriesQuery,
  room: Option<String>,
) -> Vec<Value> {
  let room = SharedRoomQuery { room };
  let listed = join_all(shared.iter().map(|(name, brain)| {
    let room = &room;
    async move {
      let subject_id = match named {
        None => None,
        Some(named) => match subject_in(client, *brain, named).await {
          Ok(Some(id)) => Some(id),
          Ok(None) | Err(_) => return vec![],
        },
      };
      let asked = MemoriesQuery {
        status: Some(MemoryStatus::Active.name().to_owned()),
        subject_id,
        ..query.clone()
      };
      match client.shared_memories(*brain, &asked, room).await {
        Ok(page) => page.items.iter().map(|m| from(listed_memory(m), name)).collect(),
        Err(_) => vec![],
      }
    }
  }))
  .await;

  listed.into_iter().flatten().collect()
}

/// The same ask of each partner's shared reading in this room.
async fn shared_liked(
  client: &BrainClient,
  shared: &[(String, i64)],
  ask: &SimilarAsk,
  room: Option<String>,
) -> Vec<Value> {
  let asked = SharedSimilarAsk {
    ask: ask.clone(),
    room,
  };
  let liked = join_all(shared.iter().map(|(name, brain)| {
    let asked = &asked;
    async move {
      match client.shared_similar(*brain, asked).await {
        Ok(likes) => likes.iter().map(|m| from(liked_memory(m), name)).collect(),
        Err(_) => vec![],
      }
    }
  }))
  .await;

  liked.into_iter().flatten().collect()
}

/// The agent's own recall block with each partner's shared recall under a line naming it. The partners split a
/// third of the budget the own recall ran under.
async fn with_shared(
  client: &BrainClient,
  reader: i64,
  shared: &[(String, i64)],
  ask: &RecallAsk,
  own: &Recall,
) -> String {
  let share = own.budget_tokens / 3 / i64::try_from(shared.len().max(1)).unwrap_or(i64::MAX);
  let mut blocks = vec![own.block.clone()];

  if share > 0 {
    let asked = SharedRecallAsk {
      ask: RecallAsk {
        budget_tokens: Some(share),
        ..ask.clone()
      },
      reader_brain_id: reader,
    };
    let recalled = join_all(shared.iter().map(|(name, brain)| {
      let asked = &asked;
      async move {
        let recall = client.shared_recall(*brain, asked).await.ok()?;
        (!recall.block.is_empty()).then(|| format!("Shared memories of {name}:\n{}", recall.block))
      }
    }))
    .await;

    blocks.extend(recalled.into_iter().flatten());
  }

  blocks.retain(|block| !block.is_empty());
  blocks.join("\n\n")
}

fn string(arguments: &Value, name: &str) -> Option<String> {
  arguments.get(name).and_then(Value::as_str).map(str::to_owned).filter(|s| !s.is_empty())
}

fn integer(arguments: &Value, name: &str) -> Option<i64> {
  arguments.get(name).and_then(Value::as_i64)
}

/// A moment given as a date (`YYYY-MM-DD`, its start in UTC) or an RFC 3339 time, as epoch milliseconds;
/// none where the argument is absent, and why where it does not read.
fn moment(arguments: &Value, name: &str) -> Result<Option<i64>, String> {
  let Some(text) = string(arguments, name) else {
    return Ok(None);
  };
  let text = text.trim();
  if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
    return Ok(Some(at.timestamp_millis()));
  }
  chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
    .ok()
    .and_then(|date| date.and_hms_opt(0, 0, 0))
    .map(|start| Some(start.and_utc().timestamp_millis()))
    .ok_or_else(|| format!("{name} is {text:?}; give a date (YYYY-MM-DD) or an RFC 3339 time"))
}

fn integers(arguments: &Value, name: &str) -> Vec<i64> {
  arguments
    .get(name)
    .and_then(Value::as_array)
    .map(|items| items.iter().filter_map(Value::as_i64).collect())
    .unwrap_or_default()
}

fn strings(arguments: &Value, name: &str) -> Vec<String> {
  arguments
    .get(name)
    .and_then(Value::as_array)
    .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
    .unwrap_or_default()
}

fn subjects(arguments: &Value, name: &str) -> Vec<SubjectKey> {
  arguments
    .get(name)
    .and_then(Value::as_array)
    .map(|items| items.iter().filter_map(|item| serde_json::from_value(item.clone()).ok()).collect())
    .unwrap_or_default()
}

/// The nodes an argument names; refused where one does not read, so no tie is dropped unsaid.
fn nodes(arguments: &Value, name: &str) -> Result<Vec<NodeWant>, String> {
  match arguments.get(name) {
    None | Some(Value::Null) => Ok(vec![]),
    Some(wants) => serde_json::from_value(wants.clone()).map_err(|why| {
      format!("{name} did not read: {why}; each node is its `id`, or its `text` with `phrasings` and `new`")
    }),
  }
}

/// A row of the agent's own brain, with the nodes it is tied to: a node's id means nothing in another brain.
fn own_memory(m: &Memory) -> Value {
  let mut row = listed_memory(m);
  if !m.nodes.is_empty() {
    row["nodes"] = json!(m.nodes);
  }
  row
}

/// The room a write links: the argument where given (empty, or two quote marks, for none), else the run's room.
fn room_subject(arguments: &Value, session: &Session) -> Option<SubjectKey> {
  match arguments.get("room") {
    Some(Value::String(room)) if room.is_empty() || room == "\"\"" => None,
    Some(Value::String(room)) => Some(subject("room", room)),
    Some(Value::Number(room)) => Some(subject("room", &room.to_string())),
    _ => room_of(session).map(|room| subject("room", &room)),
  }
}

/// One entry called with its arguments under the session, answered.
pub async fn answer(handed: Handed) -> Result<Answer, String> {
  let name = handed.entry_among(&ENTRIES)?.to_owned();
  let step = handed.arguments.get("step").and_then(Value::as_bool);
  if name == "brain_recall" && step == Some(true) && !recalls_steps(&handed.session) {
    let mut answered = json!({ "block": "", "chosen": [] });
    if asks_people(&handed.arguments)
      && let Some(people) = people_unrecalled(&handed).await
    {
      answered["people"] = json!(people);
    }
    return Ok(Answer::structured(answered));
  }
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
  let arguments = &handed.arguments;
  let session = &handed.session;
  let answered: Result<Value, ClientFailure> = match name.as_str() {
    "brain_episode" => {
      let Some(text) = string(arguments, "text") else {
        return Ok(Answer::refusal("text is required"));
      };
      let Some(speaker) = string(arguments, "speaker") else {
        return Ok(Answer::refusal("speaker is required"));
      };
      let mut about = vec![subject("person", &speaker)];
      about.extend(room_subject(arguments, session));
      client
        .memory_add(
          brain,
          &NewMemory {
            key: None,
            kind: "episode".to_owned(),
            text,
            layer_id: None,
            position: None,
            subject_ids: vec![],
            subjects: about,
            importance: integer(arguments, "importance").or(Some(3)),
            valid_from: None,
            schedule: None,
            status: None,
            actor_name: ACTOR.to_owned(),
            labels: Default::default(),
            internal_only: None,
            shared: None,
            locked: None,
            standing: None,
            fixed: None,
          },
        )
        .await
        .map(|memory| json!({ "memoryId": memory.id, "importance": memory.importance }))
    }
    "brain_similar" => {
      let Some(text) = string(arguments, "text") else {
        return Ok(Answer::refusal("text is required"));
      };
      let ask = SimilarAsk {
        text,
        subjects: subjects(arguments, "subjects"),
        limit: integer(arguments, "limit"),
        as_of: None,
      };
      match client.similar(brain, &ask).await {
        Ok(likes) => {
          let base = if reads_base(session) { base_liked(&client, brain, &ask).await } else { vec![] };
          let partners = shared_brains(&client, session, &agent).await;
          Ok(json!({
            "memories": likes.memories.iter().map(liked_memory).collect::<Vec<_>>(),
            "nodes": likes.nodes,
            "base": base,
            "shared": shared_liked(&client, &partners, &ask, room_of(session)).await,
          }))
        }
        Err(why) => Err(why),
      }
    }
    "brain_learn" => {
      let (Some(kind), Some(text), Some(source)) =
        (string(arguments, "type"), string(arguments, "text"), string(arguments, "source"))
      else {
        return Ok(Answer::refusal("type, text and source are required"));
      };
      let source = match source.as_str() {
        "own" => Source::Own,
        "owner" => Source::Owner,
        "told" => Source::Told,
        "inferred" => Source::Inferred,
        other => {
          return Ok(Answer::refusal(format!("source is {other:?}; it is own, owner, told or inferred")));
        }
      };
      let valid_from = match moment(arguments, "validFrom") {
        Ok(at) => at,
        Err(why) => return Ok(Answer::refusal(why)),
      };
      let (situations, matters, ends) =
        match (nodes(arguments, "situations"), nodes(arguments, "matters"), nodes(arguments, "ends")) {
          (Ok(situations), Ok(matters), Ok(ends)) => (situations, matters, ends),
          (Err(why), ..) | (_, Err(why), _) | (.., Err(why)) => return Ok(Answer::refusal(why)),
        };
      let schedule = match promises::written(arguments, session) {
        Ok(schedule) => schedule,
        Err(why) => return Ok(Answer::refusal(why)),
      };
      let mut about = subjects(arguments, "subjects");
      if let Some(room) = room_subject(arguments, session)
        && !about.contains(&room)
      {
        about.push(room);
      }
      client
        .learn(
          brain,
          &Learning {
            kind,
            text,
            subjects: about,
            importance: integer(arguments, "importance"),
            source,
            confirms: integers(arguments, "confirms"),
            strengthens: integer(arguments, "strengthens"),
            replaces: integers(arguments, "replaces"),
            grounds: integers(arguments, "grounds"),
            concepts: strings(arguments, "concepts"),
            situations,
            matters,
            ends,
            valid_from,
            schedule,
            session_key: session_key_of(session),
            probe: string(arguments, "probe"),
            key: string(arguments, "key"),
            layer_id: None,
            actor_name: ACTOR.to_owned(),
            labels: Default::default(),
            internal_only: None,
            shared: None,
            locked: None,
            standing: None,
            fixed: arguments.get("fixed").and_then(Value::as_bool),
          },
        )
        .await
        .map(|learned| {
          let mut answered = json!({
            "confirmedCount": learned.confirmed_count,
            "invalidatedIds": learned.invalidated_ids,
            "versioned": learned.versioned,
            "written": learned.written.as_ref().map(|m| json!({
              "id": m.id, "type": m.kind, "status": m.status, "lineageId": m.lineage_id, "nodes": m.nodes,
              "reading": m.reading,
            })),
            "probe": learned.probe,
          });
          if !learned.related_orders.is_empty() {
            answered["relatedOrders"] = learned.related_orders.iter().map(listed_order).collect();
          }
          answered
        })
    }
    "brain_schedule" => match promises::changed(&client, brain, arguments, session).await {
      Ok(value) => Ok(value),
      Err(why) => return Ok(Answer::refusal(why)),
    },
    "brain_move" => {
      let (Some(id), Some(status)) = (integer(arguments, "memory_id"), string(arguments, "status")) else {
        return Ok(Answer::refusal("memory_id and status are required"));
      };
      let Some(status) = MemoryStatus::named(&status) else {
        return Ok(Answer::refusal(format!(
          "status is {status:?}; it is active, pending, done or invalidated"
        )));
      };
      client
        .memory_move(
          brain,
          id,
          &MemoryMove {
            status,
            at: integer(arguments, "at"),
            actor_name: ACTOR.to_owned(),
            reason: string(arguments, "reason"),
            text: None,
            standing: None,
          },
        )
        .await
        .map(|m| {
          let mut moved = json!({ "id": m.id, "status": m.status, "validTo": m.valid_to });
          // What the owner is told of an order held back.
          if m.status == MemoryStatus::Pending {
            moved["text"] = json!(m.text);
            moved["reason"] = json!(m.reason);
            moved["pendingBy"] = json!(m.pending_by);
          }
          moved
        })
    }
    "brain_confirm" => {
      let memory_ids = integers(arguments, "memory_ids");
      if memory_ids.is_empty() {
        return Ok(Answer::refusal("memory_ids is required"));
      }
      client
        .confirmations_record(
          brain,
          &Confirmations {
            memory_ids,
            actor_name: ACTOR.to_owned(),
            at: None,
          },
        )
        .await
        .map(|recorded| json!({ "recordedCount": recorded.recorded_count }))
    }
    "brain_fix" => {
      let Some(id) = integer(arguments, "memory_id") else {
        return Ok(Answer::refusal("memory_id is required"));
      };
      client
        .memory_fix(
          brain,
          id,
          &MemoryFix {
            actor_name: ACTOR.to_owned(),
            standing: None,
          },
        )
        .await
        .map(|m| json!({ "id": m.id, "status": m.status, "fixed": m.fixed }))
    }
    "brain_list" => {
      let named = arguments
        .get("subject")
        .and_then(|s| serde_json::from_value::<SubjectKey>(s.clone()).ok());
      let order = string(arguments, "order");
      // A walk by confirmation is a check of the rows, not a use of them.
      let checking = order.as_deref().is_some_and(|order| order.ends_with("lastConfirmedAt"));
      let query = MemoriesQuery {
        node: arguments.get("node").and_then(Value::as_bool),
        node_id: integer(arguments, "nodeId"),
        ends: arguments.get("ends").and_then(Value::as_bool),
        order,
        after: integer(arguments, "after"),
        record: checking.then_some(false),
        kind: string(arguments, "type"),
        // Nodes and the rows of one are read to be named again, so only the live ones unless asked.
        status: string(arguments, "status").filter(|s| MemoryStatus::named(s).is_some()).or_else(|| {
          let by_node =
            arguments.get("node") == Some(&json!(true)) || integer(arguments, "nodeId").is_some();
          by_node.then(|| "active,pending".to_owned())
        }),
        key: string(arguments, "key"),
        q: string(arguments, "words"),
        situation: string(arguments, "situation"),
        limit: integer(arguments, "limit"),
        ..Default::default()
      };
      // Nodes, their ids and a walk's cursor are this brain's alone.
      let own_alone = query.node == Some(true)
        || query.node_id.is_some()
        || query.ends == Some(true)
        || query.after.is_some();
      let base = if reads_base(session) && !own_alone {
        base_listed(&client, brain, named.as_ref(), &query).await
      } else {
        vec![]
      };
      let partners = if own_alone { vec![] } else { shared_brains(&client, session, &agent).await };
      let shared = shared_listed(&client, &partners, named.as_ref(), &query, room_of(session)).await;
      let subject_id = match &named {
        Some(named) => match subject_in(&client, brain, named).await {
          Ok(Some(id)) => Some(id),
          Ok(None) => {
            return Ok(Answer::structured(
              json!({ "memories": [], "more": false, "base": base, "shared": shared }),
            ));
          }
          Err(why) => return Ok(Answer::refusal(failed(why))),
        },
        None => None,
      };
      let asked = MemoriesQuery {
        subject_id,
        ..query
      };
      match client.memories(brain, &asked).await {
        Ok(page) => promises::listed(&client, brain, &page.items).await.map(|listed| {
          let memories = page.items.iter().map(|memory| {
            let mut row = own_memory(memory);
            promises::beside(&mut row, memory, &listed);
            row
          });
          json!({
            "memories": memories.collect::<Vec<_>>(),
            "more": page.more,
            "base": base,
            "shared": shared,
          })
        }),
        Err(why) => Err(why),
      }
    }
    "brain_recall" => {
      let only = match string(arguments, "only").as_deref() {
        None => None,
        Some("instructions") => Some(Only::Instructions),
        Some("memories") => Some(Only::Memories),
        Some(other) => {
          return Ok(Answer::refusal(format!("only is {other:?}; it is instructions or memories")));
        }
      };
      let explain = arguments.get("explain").and_then(Value::as_bool).unwrap_or(false);
      let ask = RecallAsk {
        only,
        explain: explain.then_some(true),
        record: explain.then_some(false),
        room: room_of(session).map(|room| subject("room", &room)),
        words: string(arguments, "words").unwrap_or_default(),
        subjects: subjects(arguments, "subjects"),
        concepts: strings(arguments, "concepts"),
        session_key: session_key_of(session),
        step,
        moment: match string(arguments, "moment").as_deref() {
          None => None,
          Some("message") => Some(Moment::Message),
          Some("step") => Some(Moment::Step),
          Some(other) => {
            return Ok(Answer::refusal(format!("moment is {other:?}; it is message or step")));
          }
        },
        ..Default::default()
      };
      // A partner's brain hands no instructions and explains nothing.
      let alone = explain || only == Some(Only::Instructions);
      let (own, partners, people) = tokio::join!(
        client.recall(brain, &ask),
        async { if alone { vec![] } else { shared_brains(&client, session, &agent).await } },
        async {
          if asks_people(arguments) {
            people_of(&client, brain, arguments, session).await
          } else {
            None
          }
        },
      );
      match own {
        Ok(own) => {
          let block = with_shared(&client, brain, &partners, &ask, &own).await;
          let mut answered = json!({ "block": block, "chosen": own.chosen });
          if !own.ending.is_empty() {
            answered["ending"] = json!(own.ending);
          }
          if let Some(explained) = own.explain {
            answered["explain"] = json!(explained);
          }
          if let Some(people) = people {
            answered["people"] = json!(people);
          }
          Ok(answered)
        }
        Err(why) => Err(why),
      }
    }
    "brain_unconsolidated" => client
      .unconsolidated(
        brain,
        &UnconsolidatedQuery {
          limit: integer(arguments, "limit"),
        },
      )
      .await
      .map(|episodes| {
        json!({
          "episodes": episodes.iter().map(|e| json!({
            "id": e.memory.id, "text": e.memory.text, "importance": e.memory.importance,
            "subjects": e.memory.subjects, "validFrom": e.memory.valid_from,
            "priority": e.priority, "gain": e.gain, "need": e.need, "taggedBy": e.tagged_by,
          })).collect::<Vec<_>>()
        })
      }),
    "brain_consolidated" => client
      .consolidated(
        brain,
        &Consolidated {
          episode_ids: integers(arguments, "episode_ids"),
        },
      )
      .await
      .map(|recorded| json!({ "recordedCount": recorded.recorded_count })),
    "brain_fold" => {
      let Some(session_key) = session_key_of(session) else {
        return Ok(Answer::refusal(format!(
          "the call names neither {RUN_VARIABLE} nor {SESSION_KEY_VARIABLE}: the fold has no marks to clear"
        )));
      };
      client
        .fold(brain, &Fold { session_key })
        .await
        .map(|folded| json!({ "clearedCount": folded.cleared_count }))
    }
    "brain_conflicts" => {
      let verdict = match string(arguments, "verdict") {
        None => None,
        Some(named) => match OrderVerdict::named(&named) {
          None => return Ok(Answer::refusal("verdict is together or told")),
          known => known,
        },
      };
      client
        .conflicts(
          brain,
          &ConflictsQuery {
            limit: integer(arguments, "limit"),
            verdict,
          },
        )
        .await
        .map(|pairs| conflict_pairs(&pairs))
    }
    "brain_duplicates" => client
      .duplicates(
        brain,
        &DuplicatesQuery {
          limit: integer(arguments, "limit"),
        },
      )
      .await
      .map(|pairs| candidate_pairs(&pairs)),
    "brain_settled" => {
      let pairs = id_pairs(arguments);
      if pairs.is_empty() {
        return Ok(Answer::refusal("pairs is required, each two memory ids"));
      }
      let Some(verdict) = string(arguments, "verdict").as_deref().and_then(OrderVerdict::named) else {
        return Ok(Answer::refusal("verdict is required; it is together or told"));
      };
      client
        .conflicts_settled(brain, &ConflictsSettled { pairs, verdict })
        .await
        .map(|recorded| json!({ "recordedCount": recorded.recorded_count }))
    }
    "brain_apart" => {
      let pairs = id_pairs(arguments);
      if pairs.is_empty() {
        return Ok(Answer::refusal("pairs is required, each two memory ids"));
      }
      client
        .duplicates_apart(brain, &PairsApart { pairs })
        .await
        .map(|recorded| json!({ "recordedCount": recorded.recorded_count }))
    }
    "brain_merge" => {
      let (Some(kind), Some(text)) = (string(arguments, "type"), string(arguments, "text")) else {
        return Ok(Answer::refusal("memory_ids, type and text are required"));
      };
      let memory_ids = integers(arguments, "memory_ids");
      if memory_ids.len() < 2 {
        return Ok(Answer::refusal("memory_ids names fewer than two memories"));
      }
      client
        .memory_merge(
          brain,
          &MemoryMerge {
            memory_ids,
            kind,
            text,
            key: None,
            layer_id: None,
            position: None,
            subject_ids: None,
            subjects: None,
            importance: integer(arguments, "importance"),
            valid_from: None,
            actor_name: ACTOR.to_owned(),
            labels: None,
            ..Default::default()
          },
        )
        .await
        .map(|m| json!({ "id": m.id, "type": m.kind, "status": m.status, "supersedes": m.supersedes }))
    }
    _ => unreachable!("the entry was checked against the list"),
  };
  Ok(match answered {
    Ok(value) => Answer::structured(value),
    Err(why) => Answer::refusal(failed(why)),
  })
}

/// The pairs of memory ids a call names; none where it names none that reads.
fn id_pairs(arguments: &Value) -> Vec<[i64; 2]> {
  arguments
    .get("pairs")
    .and_then(|pairs| serde_json::from_value(pairs.clone()).ok())
    .unwrap_or_default()
}

/// The pairs of orders that may contradict each other as an entry answers them.
fn conflict_pairs(pairs: &[ConflictCandidate]) -> Value {
  json!({
    "pairs": pairs.iter().map(|pair| json!({
      "first": listed_order(&pair.first), "second": listed_order(&pair.second),
      "subjectIds": pair.subject_ids, "vectorSimilarity": pair.vector_similarity,
      "wordShare": pair.word_share, "reopened": pair.reopened,
    })).collect::<Vec<_>>()
  })
}

/// The candidate pairs as an entry answers them.
fn candidate_pairs(pairs: &[DuplicateCandidate]) -> Value {
  json!({
    "pairs": pairs.iter().map(|pair| json!({
      "first": listed_memory(&pair.first), "second": listed_memory(&pair.second),
      "subjectIds": pair.subject_ids, "vectorSimilarity": pair.vector_similarity,
      "wordShare": pair.word_share, "open": pair.open,
    })).collect::<Vec<_>>()
  })
}

/// The one request on standard input answered on standard output; the exit code.
pub async fn answer_standard_io() -> std::process::ExitCode {
  brain_tool_session::answer_standard_io("brain-tool", answer).await
}
