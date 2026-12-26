//! Replays each history of HISTORIES through the real store under a set clock; one line of what happened out each.
use std::io::Write;

use crate::support::{Served, brain_of};
use bmo_brain::store::{CLOCK, RUNG};
use bmo_brain_client::{MemoryVersion, NewMemory, Occurrence, Schedule, ScheduleAction, ScheduleChange, WallTime};
use chrono::DateTime;
use serde_json::{Value, json};

fn wall(at: i64) -> WallTime {
  let shown = DateTime::from_timestamp_millis(at + 9 * 3_600_000).unwrap();
  WallTime(shown.format("%Y-%m-%dT%H:%M:%S").to_string().parse().unwrap())
}

/// False where a turn stays due however often it is rung.
async fn ring_to(world: &Served, until: i64, inclusive: bool, owes: bool) -> bool {
  if !owes { let at = CLOCK.with(|clock| clock.get()); for owed in world.store.owed_tellings(at).await.unwrap() { world.store.delivered(&owed, at).await.unwrap(); } }
  let mut same = (0, 0);
  for _ in 0..600 {
    let due: Option<i64> = sqlx::query_scalar("SELECT MIN(next_at) FROM schedules WHERE standing <> 'stopped'")
      .fetch_one(&world.store.pool).await.unwrap();
    let Some(due) = due.filter(|due| if inclusive { *due <= until } else { *due < until }) else { return true };
    same = if same.0 == due { (due, same.1 + 1) } else { (due, 0) };
    if same.1 > 3 { return owes; }
    let at = due.max(CLOCK.with(|clock| clock.get()));
    CLOCK.with(|clock| clock.set(at));
    world.store.ring(at).await.unwrap();
    if owes { continue; }
    for owed in world.store.owed_tellings(at).await.unwrap() {
      world.store.delivered(&owed, at).await.unwrap();
    }
  }
  false
}

/// Sets, inserts into a list, or with null removes, what stands at `path`.
fn put(value: &mut Value, path: &[Value], new: &Value) {
  let (first, rest) = path.split_first().unwrap();
  if rest.is_empty() {
    match first {
      Value::String(key) if new.is_null() => { value.as_object_mut().unwrap().remove(key); }
      Value::String(key) => { value[key.as_str()] = new.clone(); }
      Value::Number(n) if new.is_null() => { value.as_array_mut().unwrap().remove(n.as_u64().unwrap() as usize); }
      Value::Number(n) => { value.as_array_mut().unwrap().insert(n.as_u64().unwrap() as usize, new.clone()); }
      _ => unreachable!(),
    }
    return;
  }
  match first {
    Value::String(key) => put(&mut value[key.as_str()], rest, new),
    Value::Number(n) => put(&mut value[n.as_u64().unwrap() as usize], rest, new),
    _ => unreachable!(),
  }
}

/// The lineage that now stands for one, after a merge.
async fn now_at(world: &Served, line: i64) -> i64 {
  sqlx::query_scalar("WITH RECURSIVE c AS (SELECT id, superseded_by, lineage_id FROM memories WHERE lineage_id = $1 UNION SELECT m.id, m.superseded_by, m.lineage_id FROM memories m JOIN c ON m.id = c.superseded_by) SELECT lineage_id FROM c WHERE superseded_by IS NULL ORDER BY id DESC LIMIT 1")
    .bind(line).fetch_optional(&world.store.pool).await.unwrap().unwrap_or(line)
}

async fn lineage(world: &Served, id: i64) -> i64 {
  sqlx::query_scalar("SELECT lineage_id FROM memories WHERE id = $1").bind(id).fetch_one(&world.store.pool).await.unwrap()
}

async fn replay(world: &Served, brain: i64, history: &Value) -> Value {
  for table in ["schedule_tellings", "schedules", "schedule_signals"] {
    sqlx::query(&format!("DELETE FROM {table}")).execute(&world.store.pool).await.unwrap();
  }
  CLOCK.with(|clock| clock.set(history["start"].as_i64().unwrap()));
  RUNG.with(|rung| rung.borrow_mut().clear());
  let mut rows: Vec<i64> = Vec::new();
  let mut errors = Vec::new();
  for (place, given) in history["promises"].as_array().unwrap().iter().enumerate() {
    let mut written = given.clone();
    for rule in written["rules"].as_array_mut().unwrap() {
      if let Some(of) = rule["near"]["of"]["memory"].as_u64() { rule["near"]["of"]["memory"] = json!(rows[of as usize]); }
      if rule["near"].is_null() { rule.as_object_mut().unwrap().remove("near"); }
    }
    let schedule: Schedule = serde_json::from_value(written).unwrap();
    let body = NewMemory {
      kind: "rule".to_owned(),
      text: format!("Look at {place} {}", history["id"]),
      actor_name: "writer-a".to_owned(),
      schedule: Some(schedule),
      ..NewMemory::default()
    };
    match world.client.memory_add(brain, &body).await {
      Ok(row) => rows.push(row.id),
      Err(why) => return json!({ "id": history["id"], "bad": format!("{why:?}") }),
    }
  }
  let mut lines = Vec::new();
  for row in &rows { lines.push(lineage(world, *row).await); }
  let mut seen = Vec::new();
  let begun = std::time::Instant::now();
  let mut stuck = false;
  for op in history["ops"].as_array().unwrap() {
    let at = op["t"].as_i64().unwrap();
    if op["away"] != json!(true) {
      stuck |= !ring_to(world, at, op["op"] == "ring", op["owes"] == json!(true)).await;
    }
    if stuck { break; }
    CLOCK.with(|clock| clock.set(at));
    let line = now_at(world, lines[op["on"].as_u64().map_or(lines.len() - 1, |on| on as usize)]).await;
    let memory: i64 = sqlx::query_scalar("SELECT MAX(id) FROM memories WHERE lineage_id = $1").bind(line).fetch_one(&world.store.pool).await.unwrap();
    let kind = op["op"].as_str().unwrap();
    let change = |action| ScheduleChange {
      action,
      actor_name: "writer-a".to_owned(),
      turn: op["turn"].as_i64(),
      to: op["to"].as_i64().map(wall),
      until: op["until"].as_i64().map(wall),
    };
    let act = match kind {
      "ring" => None,
      "signal" => {
        let body = Occurrence {
          id: op["id"].as_str().unwrap().to_owned(),
          event: op["event"].as_str().unwrap().to_owned(),
          subjects: vec![],
          at: op["happened"].as_i64().unwrap(),
          agent: None,
        };
        world.client.signal(&body).await.unwrap();
        None
      }
      "sql" => {
        let _ = sqlx::query(op["sql"].as_str().unwrap()).execute(&world.store.pool).await;
        None
      }
      "merge" => {
        let body = NewMemory { kind: "rule".to_owned(), text: format!("Plain {at}"), actor_name: "writer-a".to_owned(), ..NewMemory::default() };
        let plain = world.client.memory_add(brain, &body).await.unwrap().id;
        let body = serde_json::from_value(json!({ "memoryIds": [memory, plain], "type": "rule", "text": format!("Merged {at}"), "actorName": "writer-a" })).unwrap();
        if let Err(why) = world.client.memory_merge(brain, &body).await { errors.push(format!("{kind}: {why:?}")); }
        None
      }
      "restore" => {
        let body = serde_json::from_value(json!({ "actorName": "writer-a" })).unwrap();
        if let Err(why) = world.client.memory_restore(brain, memory, &body).await { errors.push(format!("{kind}: {why:?}")); }
        None
      }
      "prune" => { world.store.prune_signals(at - 7 * 86_400_000).await.unwrap(); None }
      "status" => {
        let body = serde_json::from_value(json!({ "status": op["to"], "actorName": "writer-a", "reason": "r" })).unwrap();
        if let Err(why) = world.client.memory_move(brain, memory, &body).await { errors.push(format!("{kind}: {why:?}")); }
        None
      }
      "skip" => Some(change(ScheduleAction::Skip)),
      "move" => Some(change(ScheduleAction::Move)),
      "pause" => Some(change(ScheduleAction::Pause)),
      "resume" => Some(change(ScheduleAction::Resume)),
      "done" => Some(change(ScheduleAction::Done)),
      "word" | "edit" => {
        let now = world.client.memory(brain, memory).await.unwrap();
        let mut version = MemoryVersion { actor_name: "writer-a".to_owned(), ..MemoryVersion::default() };
        if kind == "word" {
          version.text = Some(format!("Look at {} as of {at}", history["id"]));
        } else {
          let mut schedule = serde_json::to_value(&now.schedule).unwrap();
          for patch in op["patch"].as_array().unwrap() {
            put(&mut schedule, patch[0].as_array().unwrap(), &patch[1]);
          }
          version.schedule = Some(Some(serde_json::from_value(schedule).unwrap()));
        }
        if let Err(why) = world.client.memory_version(brain, memory, &version).await {
          errors.push(format!("{kind}: {why:?}"));
        }
        None
      }
      other => unreachable!("{other}"),
    };
    if let Some(act) = act
      && let Err(why) = world.client.schedule_change(brain, memory, &act).await
    {
      errors.push(format!("{kind}: {why:?}"));
    }
    let state: Value = sqlx::query_scalar(
      "SELECT jsonb_object_agg(lineage_id, jsonb_build_object('late', to_jsonb(s) -> 'late', 'next', next_at, 'standing', standing, 'cursor', cursor, 'told', told)) FROM schedules s")
      .fetch_one(&world.store.pool).await.unwrap();
    seen.push(json!(lines.iter().map(|line| state[line.to_string()].clone()).collect::<Vec<_>>()));
  }
  let rung: Vec<Value> = RUNG.with(|rung| rung.borrow().iter()
    .map(|(at, clock, line, ids, rules, after)| json!([at, clock, ids, rules, lines.iter().position(|one| one == line), after])).collect());
  sqlx::query("DELETE FROM schedules").execute(&world.store.pool).await.unwrap();
  json!({ "id": history["id"], "rung": rung, "seen": seen, "errors": errors, "stuck": stuck, "ms": begun.elapsed().as_millis() as u64 })
}

#[test]
fn replays() {
  let shards: usize = std::env::var("SHARDS").map_or(1, |shards| shards.parse().unwrap());
  let threads: Vec<_> = (0..shards)
    .map(|shard| std::thread::spawn(move || {
      let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
      runtime.block_on(shard_of(shard, shards));
    }))
    .collect();
  for thread in threads { thread.join().unwrap(); }
}

async fn shard_of(shard: usize, shards: usize) {
  let read = std::fs::read_to_string(std::env::var("HISTORIES").unwrap()).unwrap();
  let mut out = std::fs::File::create(format!("{}.{shard}", std::env::var("OUT").unwrap())).unwrap();
  let world = Served::new().await;
  let brain = brain_of(&world.client).await;
  for line in read.lines().skip(shard).step_by(shards) {
    let history: Value = serde_json::from_str(line).unwrap();
    eprintln!("AT {shard} {}", history["id"]);
    let told = replay(&world, brain, &history).await;
    writeln!(out, "{told}").unwrap();
  }
}
