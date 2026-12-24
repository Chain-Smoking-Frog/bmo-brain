//! The entries of a promise (docs/design.md, 「Schedules」): a schedule read from a call's arguments, the changes
//! `brain_schedule` makes, and the next turns beside a list's rows.

use std::collections::BTreeMap;

use bmo_brain_client::{
  BrainClient, ClientFailure, Cursor, Memory, MemoryVersion, Schedule, ScheduleAction, ScheduleChange,
  SchedulePreview, ScheduledMemory,
};
use brain_tool_session::{Session, room_of};
use chrono_tz::Tz;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{ACTOR, failed, integer, string};

/// The most rows a page of the schedules holds.
const PAGE: i64 = 500;

fn read<T: DeserializeOwned>(arguments: &Value, name: &str) -> Result<Option<T>, String> {
  match arguments.get(name) {
    None | Some(Value::Null) => Ok(None),
    Some(value) => serde_json::from_value(value.clone())
      .map(Some)
      .map_err(|why| format!("{name} did not read: {why}")),
  }
}

/// The schedule a write stores, refused where it does not say where it wakes.
pub(crate) fn written(arguments: &Value, session: &Session) -> Result<Option<Schedule>, String> {
  let schedule: Option<Schedule> = read(arguments, "schedule")?;
  if schedule.as_ref().is_some_and(|schedule| schedule.room.is_none()) {
    let here = room_of(session)
      .map(|room| format!(" (this turn's room is {room})"))
      .unwrap_or_default();
    return Err(format!(
      "the schedule names no room: set schedule.room to the chat room's number it wakes in{here}, or to \
       \"private\" for a personal chat, with schedule.person their id"
    ));
  }
  Ok(schedule)
}

/// One `brain_schedule` call.
pub(crate) async fn changed(
  client: &BrainClient,
  brain: i64,
  arguments: &Value,
  session: &Session,
) -> Result<Value, String> {
  let action = string(arguments, "action").ok_or("action is required")?;
  if action == "preview" {
    let schedule = read(arguments, "schedule")?.ok_or("schedule is required")?;
    let preview = SchedulePreview {
      schedule,
      brain_id: Some(brain),
    };
    let reading = client.schedule_preview(&preview).await.map_err(failed)?;
    return Ok(json!({ "reading": reading }));
  }

  let id = integer(arguments, "memory_id").ok_or("memory_id is required")?;
  let change = match action.as_str() {
    "set" => {
      let schedule = written(arguments, session)?.ok_or("schedule is required")?;
      return rewritten(client, brain, id, Some(schedule)).await;
    }
    "remove" => return rewritten(client, brain, id, None).await,
    "skip" => ScheduleAction::Skip,
    "move" => ScheduleAction::Move,
    "pause" => ScheduleAction::Pause,
    "resume" => ScheduleAction::Resume,
    "done" => ScheduleAction::Done,
    other => {
      return Err(format!(
        "action is {other:?}; it is set, skip, move, pause, resume, done, remove or preview"
      ));
    }
  };
  let change = ScheduleChange {
    action: change,
    actor_name: ACTOR.to_owned(),
    turn: integer(arguments, "turn"),
    to: read(arguments, "to")?,
    until: read(arguments, "until")?,
  };
  let status = client.schedule_change(brain, id, &change).await.map_err(failed)?;
  Ok(json!({
    "memoryId": status.memory_id, "standing": status.standing, "nextAt": status.next_at,
    "reading": status.reading,
  }))
}

/// A new version of the memory with the schedule given, or with none.
async fn rewritten(
  client: &BrainClient,
  brain: i64,
  id: i64,
  schedule: Option<Schedule>,
) -> Result<Value, String> {
  let version = MemoryVersion {
    schedule: Some(schedule),
    actor_name: ACTOR.to_owned(),
    ..MemoryVersion::default()
  };
  let memory = client.memory_version(brain, id, &version).await.map_err(failed)?;
  Ok(json!({ "memoryId": memory.id, "reading": memory.reading }))
}

/// A listed row's schedule, with when it next wakes as its zone's clocks show it.
pub(crate) fn beside(row: &mut Value, memory: &Memory, listed: &BTreeMap<i64, ScheduledMemory>) {
  let Some(schedule) = &memory.schedule else { return };
  row["schedule"] = json!(schedule);
  if let Some(promise) = listed.get(&memory.id) {
    let zone: Option<Tz> = schedule.zone.as_deref().and_then(|zone| zone.parse().ok());
    let next = promise.next_at.zip(zone).and_then(|(at, zone)| {
      let at = chrono::DateTime::from_timestamp_millis(at)?.with_timezone(&zone);
      Some(at.format("%a %Y-%m-%d %H:%M %:z").to_string())
    });
    row["standing"] = json!(promise.standing);
    row["nextAt"] = json!(next);
  }
}

/// The promises of those memories among the ones named, by memory.
pub(crate) async fn listed(
  client: &BrainClient,
  brain: i64,
  memories: &[Memory],
) -> Result<BTreeMap<i64, ScheduledMemory>, ClientFailure> {
  let mut wanted: Vec<i64> = memories
    .iter()
    .filter(|memory| memory.schedule.is_some())
    .map(|memory| memory.id)
    .collect();
  let mut found = BTreeMap::new();
  let mut cursor = Cursor {
    after: None,
    limit: Some(PAGE),
  };
  while !wanted.is_empty() {
    let page = client.schedules(brain, &cursor).await?;
    cursor.after = page.items.last().map(|promise| promise.memory_id);
    for promise in page.items {
      if let Some(at) = wanted.iter().position(|id| *id == promise.memory_id) {
        wanted.swap_remove(at);
        found.insert(promise.memory_id, promise);
      }
    }
    if !page.more {
      break;
    }
  }
  Ok(found)
}
