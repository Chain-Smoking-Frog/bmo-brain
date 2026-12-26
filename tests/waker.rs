//! The clock that wakes (docs/design.md, 「Schedules」): each turn told once and late ones as one, repeats,
//! closing, and what signals and anchors move.

use crate::support;

use bmo_brain::waker;
use bmo_brain_client::{
  AnchorBody, MemoryMerge, MemoryMove, MemoryStatus, MemoryVersion, NewMemory, Occurrence, PersonJoin,
  Restoration, RunStanding, Schedule, ScheduleAction, ScheduleChange, ScheduleStatus, WallTime,
};
use chrono::DateTime;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use support::receiver::{PRIVATE_ROOM, SILENT, StandIn};
use support::{Served, brain_for, brain_of, console, locked_out, refused, subject, until};

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// A moment of January 2090 in Seoul, far enough ahead that only the test's own clock reaches it.
fn moment(day: u32, clock: &str) -> i64 {
  DateTime::parse_from_rfc3339(&format!("2090-01-{day:02}T{clock}:00+09:00"))
    .unwrap()
    .timestamp_millis()
}

/// The minute that begins `hours` from now or just before.
fn hours_on(hours: i64) -> i64 {
  (bmo_brain::store::now() + hours * HOUR).div_euclid(MINUTE) * MINUTE
}

/// What Seoul's clocks show at `at`.
fn wall(at: i64) -> String {
  let shown = DateTime::from_timestamp_millis(at + 9 * HOUR).unwrap();
  shown.format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn deployed(each: bool) -> Value {
  json!({ "on": { "event": "deployed", "each": each }, "start": "2020-01-01T00:00" })
}

/// A rule that rings an hour after each deployment, up to `count` times.
fn hourly(count: Option<u32>) -> Value {
  let mut on = json!({ "on": { "event": "deployed", "each": true, "offset": { "hours": 1 } },
    "start": "2020-01-01T00:00" });
  if let Some(count) = count {
    on["count"] = json!(count);
  }
  on
}

fn schedule(mut value: Value) -> Schedule {
  value["zone"] = json!("Asia/Seoul");
  serde_json::from_value(value).expect("the grammar")
}

fn daily() -> Value {
  json!({ "rules": [{ "every": { "unit": "day", "times": [{ "at": "09:00" }] }, "start": "2090-01-01T00:00" }] })
}

fn once(at: &str) -> Value {
  json!({ "rules": [{ "at": [at] }] })
}

struct World {
  served: Served,
  receiver: StandIn,
  brain: i64,
}

impl World {
  async fn new() -> World {
    let served = Served::new().await;
    let brain = brain_of(&served.client).await;
    World {
      served,
      receiver: StandIn::new().await,
      brain,
    }
  }

  async fn promise(&self, text: &str, value: Value) -> i64 {
    self.written("fact", text, value).await
  }

  async fn written(&self, kind: &str, text: &str, value: Value) -> i64 {
    let body = NewMemory {
      kind: kind.to_owned(),
      text: text.to_owned(),
      actor_name: "writer-a".to_owned(),
      schedule: Some(schedule(value)),
      ..NewMemory::default()
    };
    self.served.client.memory_add(self.brain, &body).await.unwrap().id
  }

  /// The waker's two passes at `at`.
  async fn pass(&self, at: i64) {
    self.served.store.ring(at).await.unwrap();
    waker::deliver(&self.served.store, &self.receiver.receiver(), at).await.unwrap();
    self.served.store.ring(at).await.unwrap();
  }

  async fn status(&self, memory: i64) -> ScheduleStatus {
    self.served.client.schedule_status(self.brain, memory).await.unwrap()
  }

  async fn stands(&self, memory: i64) -> (MemoryStatus, Option<String>) {
    let row = self.served.client.memory(self.brain, memory).await.unwrap();
    (row.status, row.reason)
  }

  async fn done(&self, memory: i64) {
    self.changed(memory, ScheduleAction::Done).await;
  }

  async fn changed(&self, memory: i64, action: ScheduleAction) {
    self.changed_so(memory, action, None, None).await;
  }

  async fn paused(&self, memory: i64, until: i64) {
    self.changed_so(memory, ScheduleAction::Pause, None, Some(until)).await;
  }

  async fn changed_so(&self, memory: i64, action: ScheduleAction, turn: Option<i64>, until: Option<i64>) {
    let change = ScheduleChange {
      action,
      actor_name: "writer-a".to_owned(),
      turn,
      to: None,
      until: until.map(|until| WallTime(wall(until).parse().unwrap())),
    };
    self.served.client.schedule_change(self.brain, memory, &change).await.unwrap();
  }

  /// The turn of `memory` that stands at `turn` moved to `to`.
  async fn turn_moved(&self, memory: i64, turn: i64, to: i64) {
    let change = ScheduleChange {
      action: ScheduleAction::Move,
      actor_name: "writer-a".to_owned(),
      turn: Some(turn),
      to: Some(WallTime(wall(to).parse().unwrap())),
      until: None,
    };
    self.served.client.schedule_change(self.brain, memory, &change).await.unwrap();
  }

  /// An edit that touches none of its next turns: its last, on the thirtieth, is skipped.
  async fn edited(&self, memory: i64) {
    self.changed_so(memory, ScheduleAction::Skip, Some(moment(30, "09:00")), None).await;
  }

  /// Every promise as if its rules were set at `settled` and it was last read at `read`.
  async fn read_back_to(&self, settled: i64, read: i64) {
    sqlx::query("UPDATE schedules SET settled_at = $1, cursor = $2, read_at = $2")
      .bind(settled)
      .bind(read)
      .execute(&self.served.store.pool)
      .await
      .unwrap();
  }

  /// The first rule of every promise as the version before wrote it, which kept how many turns it told and not which.
  async fn forget_what_rang(&self) {
    sqlx::query("UPDATE schedules SET told = told #- '{0,rang}'")
      .execute(&self.served.store.pool)
      .await
      .unwrap();
  }

  /// The second rule of every promise as the version before wrote it, which kept nothing of the promise it stands near.
  async fn forget_what_it_rang_beside(&self) {
    let forgotten = sqlx::query(
      "UPDATE schedules SET told = told #- '{1,beside}' WHERE told #> '{1,beside}' IS NOT NULL",
    )
    .execute(&self.served.store.pool)
    .await
    .unwrap();
    assert_eq!(forgotten.rows_affected(), 1);
  }

  /// What a promise's first rule is kept as having rung for, and when; its turn by the signals that gave it.
  async fn rang(&self, promise: i64) -> Value {
    sqlx::query_scalar("SELECT told #> '{0,rang}' FROM schedules WHERE lineage_id = (SELECT lineage_id FROM memories WHERE id = $1)")
      .bind(promise)
      .fetch_one(&self.served.store.pool)
      .await
      .unwrap()
  }

  /// A promise `rules` give, paused until `ends`, and the signal `late` told in the pause of a moment four hours
  /// ago that was read past already.
  async fn told_late(&self, rules: Value, ends: i64) -> i64 {
    let paused = json!({ "rules": rules, "paused": { "until": wall(ends) } });
    let promise = self.promise("Look at the deployment", paused).await;
    self.tell_late().await;
    promise
  }

  async fn tell_late(&self) {
    let now = bmo_brain::store::now();
    self.read_back_to(now - 5 * HOUR, now - HOUR).await;
    self.signal("late", "deployed", vec![], now - 4 * HOUR, None).await;
  }

  /// A promise that rings an hour after each deployment, up to `count` times, and never on a Saturday, with `more` in
  /// its schedule. The deployment `first`, told late, rang on Friday the sixth at 23:11, and `second`, whose turn is that
  /// day at 23:31, was told at `told`.
  async fn followed(&self, count: Option<u32>, more: &Value, told: i64) -> (i64, Value) {
    self.followed_by(hourly(count), more, told).await
  }

  /// `followed` by the rule `on`.
  async fn followed_by(&self, on: Value, more: &Value, told: i64) -> (i64, Value) {
    let mut value = json!({ "rules": [on, { "at": ["2090-01-06T20:11"] }, once("2090-01-30T09:00")["rules"][0]],
      "except": [{ "weekdays": ["saturday"] }], "country": "KR" });
    let promise = self.promise("Look at the deployment", value.clone()).await;
    self.pass(moment(6, "20:11")).await;
    self.told_at("first", moment(6, "20:01"), moment(6, "23:11")).await;
    assert_eq!(self.told_by(&[moment(6, "23:11")]).await, [2]);

    for (key, more) in more.as_object().unwrap() {
      value[key] = more.clone();
    }
    let promise = self.scheduled(promise, value.clone()).await;
    self.told_at("second", moment(6, "22:31"), told).await;
    (promise, value)
  }

  /// `followed` where the second was told at midnight, its turn read past, last read at noon of that Saturday.
  async fn overtaken(&self, count: Option<u32>, more: &Value) -> (i64, Value) {
    let followed = self.followed(count, more, moment(7, "00:01")).await;
    self.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
    followed
  }

  /// The promise's schedule written anew, in the version it answers.
  async fn scheduled(&self, promise: i64, value: Value) -> i64 {
    let version = MemoryVersion {
      actor_name: "writer-a".to_owned(),
      schedule: Some(Some(schedule(value))),
      ..MemoryVersion::default()
    };
    self.served.client.memory_version(self.brain, promise, &version).await.unwrap().id
  }

  /// A deployment of the moment `happened` told at `told`, every promise read again just before and no turn since.
  async fn told_at(&self, id: &str, happened: i64, told: i64) {
    self.told_of("deployed", id, happened, told).await;
  }

  async fn told_of(&self, event: &str, id: &str, happened: i64, told: i64) {
    sqlx::query("UPDATE schedules SET read_at = $1")
      .bind(told - 1)
      .execute(&self.served.store.pool)
      .await
      .unwrap();
    self.signal(id, event, vec![], happened, None).await;
  }

  /// How many instructions were posted once the waker passed at each of these moments.
  async fn told_by(&self, moments: &[i64]) -> Vec<usize> {
    let mut told = Vec::new();
    for at in moments {
      self.pass(*at).await;
      told.push(self.said().len());
    }

    told
  }

  /// Every signal let go of, as seven days after it was told.
  async fn let_go_of_signals(&self) {
    sqlx::query("DELETE FROM schedule_signals")
      .execute(&self.served.store.pool)
      .await
      .unwrap();
  }

  async fn signals_kept(&self) -> Vec<String> {
    sqlx::query_scalar("SELECT id FROM schedule_signals ORDER BY id")
      .fetch_all(&self.served.store.pool)
      .await
      .unwrap()
  }

  /// An order held back, or approved again by a person at the console.
  async fn moved(&self, order: i64, status: MemoryStatus) {
    let change = MemoryMove {
      status,
      at: None,
      actor_name: "writer-a".to_owned(),
      reason: Some("contradicts a later rule".to_owned()),
      text: None,
      standing: None,
    };
    console(&self.served).memory_move(self.brain, order, &change).await.unwrap();
  }

  /// The words of each instruction posted.
  fn said(&self) -> Vec<String> {
    self
      .receiver
      .asked()
      .iter()
      .map(|body| body["said"]["order"].as_str().unwrap().to_owned())
      .collect()
  }

  async fn signal(
    &self,
    id: &str,
    event: &str,
    subjects: Vec<(&str, &str)>,
    at: i64,
    agent: Option<&str>,
  ) -> bool {
    let body = Occurrence {
      id: id.to_owned(),
      event: event.to_owned(),
      subjects: subjects.into_iter().map(|(kind, key)| subject(kind, key)).collect(),
      at,
      agent: agent.map(str::to_owned),
    };
    self.served.client.signal(&body).await.unwrap().new
  }

  async fn next_at(&self, memory: i64) -> Option<i64> {
    self.status(memory).await.next_at
  }
}

#[tokio::test]
async fn turns_passed_while_off_are_told_once_and_the_last_closes_the_promise() {
  let world = World::new().await;
  let mut counted = daily();
  counted["rules"][0]["count"] = json!(5);
  let memory = world.promise("Water the plants", counted).await;

  world.pass(moment(3, "12:00")).await;
  world.pass(moment(3, "12:00")).await;
  let asked = world.receiver.asked();
  assert_eq!(asked.len(), 1, "{asked:?}");
  assert_eq!(asked[0]["agentName"], "agent-a");
  assert_eq!(
    (&asked[0]["sort"], &asked[0]["once"], &asked[0]["publisher"]),
    (&json!("reminder"), &json!(true), &json!("brain"))
  );
  assert_eq!(asked[0].get("room"), None);
  let words = &world.said()[0];
  for line in [
    "PROMISE DUE.",
    "promise: Water the plants",
    "late: 3h",
    "missed before it: 2",
    "next: Wed 2090-01-04 09:00 +09:00",
  ] {
    assert!(words.contains(line), "{line} in {words}");
  }
  assert_eq!(world.stands(memory).await.0, MemoryStatus::Active);

  world.pass(moment(6, "09:00")).await;
  assert!(world.said()[1].contains("next: none, this is the last"), "{:?}", world.said());
  assert_eq!(world.stands(memory).await, (MemoryStatus::Done, Some("schedule-ended".to_owned())));
}

#[tokio::test]
async fn a_receiver_long_away_is_told_once_under_one_kind_and_then_of_the_rest_together() {
  let world = World::new().await;
  let memory = world.promise("Water the plants", daily()).await;
  let waiting = world.receiver.impatient();
  let store = &world.served.store;

  world.receiver.answers(503);
  store.ring(moment(1, "09:00")).await.unwrap();
  waker::deliver(store, &waiting, moment(1, "09:00")).await.unwrap();
  // Not yet due to be tried again.
  waker::deliver(store, &waiting, moment(1, "09:00") + 1).await.unwrap();
  assert_eq!(world.receiver.asked().len(), 1);
  world.receiver.answers(SILENT);
  store.ring(moment(2, "09:00")).await.unwrap();
  waker::deliver(store, &waiting, moment(2, "09:00")).await.unwrap();
  let telling = world.status(memory).await.tellings[0].clone();
  assert!(telling.told_at.is_none() && telling.failure.unwrap().contains("did not answer"));

  world.receiver.answers(200);
  world.pass(moment(3, "09:00")).await;
  world.pass(moment(3, "09:05")).await;
  let kinds: Vec<Value> = world.receiver.asked().iter().map(|body| body["kind"].clone()).collect();
  assert_eq!(kinds.len(), 4, "{kinds:?}");
  assert!(kinds[..3].iter().all(|kind| kind == &kinds[0]) && kinds[3] != kinds[0], "{kinds:?}");
  assert!(world.said()[3].contains("missed before it: 1"));
}

#[tokio::test]
async fn a_turn_is_told_again_until_it_is_done() {
  let world = World::new().await;
  let value = json!({ "rules": [], "also": ["2090-01-01T09:00"], "again": { "every": { "minutes": 10 }, "times": 5 } });
  let memory = world.promise("Take the pill", value).await;

  world.pass(moment(1, "09:00")).await;
  world.pass(moment(1, "09:09")).await;
  assert_eq!(world.receiver.asked().len(), 1);
  world.pass(moment(1, "09:10")).await;
  assert!(world.said()[1].contains("repeat: 1 of 5"), "{:?}", world.said());
  assert_eq!(world.stands(memory).await.0, MemoryStatus::Active);
  world.done(memory).await;
  world.pass(moment(1, "09:30")).await;
  assert_eq!(world.receiver.asked().len(), 2);
  assert_eq!(world.stands(memory).await.0, MemoryStatus::Done);
}

#[tokio::test]
async fn a_chain_told_late_spends_one_count_and_counts_on_from_then() {
  let world = World::new().await;
  let value = json!({ "rules": [{ "every": { "unit": "day", "from": "done", "times": [{ "at": "09:00" }] }, "start": "2090-01-01T00:00", "count": 3 }] });
  let memory = world.promise("Change the filter", value).await;

  world.pass(moment(10, "12:00")).await;
  assert!(!world.said()[0].contains("missed before it"), "{:?}", world.said());
  assert_eq!(world.next_at(memory).await, Some(moment(11, "09:00")));
}

#[tokio::test]
async fn a_promise_after_a_finished_one_still_rings_and_one_after_its_doing_holds_it_open() {
  let world = World::new().await;
  let class = world.promise("The class", once("2090-01-01T09:00")).await;
  let later = json!({ "rules": [{ "near": { "of": { "memory": class }, "offset": { "hours": 1 } } }] });
  let after = world.promise("Collect the bag", later).await;

  world.pass(moment(1, "09:00")).await;
  assert_eq!(world.stands(class).await.0, MemoryStatus::Done);
  assert_eq!(world.next_at(after).await, Some(moment(1, "10:00")));
  world.pass(moment(1, "10:00")).await;
  assert_eq!(world.stands(after).await.0, MemoryStatus::Done);

  let laundry = world.promise("Start the laundry", once("2090-01-02T09:00")).await;
  let dry = json!({ "rules": [{ "near": { "of": { "memory": laundry }, "edge": "done", "offset": { "hours": 1 } } }] });
  let dry = world.promise("Hang it up", dry).await;
  world.pass(moment(2, "09:00")).await;
  assert_eq!(world.stands(laundry).await.0, MemoryStatus::Active);
  world.done(laundry).await;
  assert_eq!(world.stands(laundry).await.0, MemoryStatus::Done);
  assert_eq!(world.status(dry).await.standing, RunStanding::Due);
}

#[tokio::test]
async fn a_change_rings_what_had_fallen_due_and_the_stood_waker_tells_it() {
  let world = World::new().await;
  let mut old = daily();
  old["rules"][0]["start"] = json!("2020-01-01T00:00");
  let memory = world.promise("Water the plants", old).await;
  sqlx::query("UPDATE schedules SET cursor = cursor - $1, next_at = 1")
    .bind(2 * DAY)
    .execute(&world.served.store.pool)
    .await
    .unwrap();
  let pause = ScheduleChange {
    action: ScheduleAction::Pause,
    actor_name: "writer-a".to_owned(),
    turn: None,
    to: None,
    until: None,
  };
  world.served.client.schedule_change(world.brain, memory, &pause).await.unwrap();

  let running = waker::stand(world.served.store.clone(), Some(world.receiver.receiver()));
  until(|| !world.receiver.asked().is_empty()).await;
  running.abort();
  assert_eq!(world.receiver.asked().len(), 1);
}

#[tokio::test]
async fn a_private_promise_goes_to_its_persons_room_and_waits_where_there_is_none() {
  let world = World::new().await;
  let mut mine = once("2090-01-01T09:00");
  (mine["room"], mine["person"]) = (json!("private"), json!("77"));
  world.promise("Call home", mine.clone()).await;
  mine["person"] = json!("78");
  let lost = world.promise("Call the bank", mine).await;
  let mut room = once("2090-01-01T09:00");
  room["room"] = json!(5);
  world.promise("Tell the room", room).await;

  world.pass(moment(1, "09:00")).await;
  let mut rooms: Vec<i64> =
    world.receiver.asked().iter().map(|body| body["room"].as_i64().unwrap()).collect();
  rooms.sort_unstable();
  assert_eq!(rooms, [5, PRIVATE_ROOM]);
  let failure = world.status(lost).await.tellings[0].failure.clone();
  assert!(failure.is_some_and(|why| why.contains("404")));
}

#[tokio::test]
async fn a_signal_rings_what_waits_for_it_once_and_the_agents_own_speech_is_not_somebody() {
  let world = World::new().await;
  let heard =
    json!({ "rules": [{ "on": { "event": "spoken", "subjects": [{ "type": "room", "key": "5" }] } }] });
  let memory = world.promise("Ask about the trip", heard).await;
  let now = bmo_brain::store::now();

  assert!(
    world
      .signal("own", "spoken", vec![("room", "5"), ("person", "1")], now + 1, Some("agent-a"))
      .await
  );
  assert!(world.signal("elsewhere", "spoken", vec![("room", "6")], now + 1, None).await);
  assert_eq!(world.status(memory).await.standing, RunStanding::Waiting);
  assert!(
    world
      .signal("said", "spoken", vec![("room", "5"), ("person", "1")], now + 2, None)
      .await
  );
  assert!(!world.signal("said", "spoken", vec![("room", "5")], now + 9, None).await);
  assert_eq!(world.next_at(memory).await, Some(now + 2));
  world.pass(bmo_brain::store::now()).await;
  assert_eq!(world.receiver.asked().len(), 1);
  assert_eq!(world.stands(memory).await.0, MemoryStatus::Done);
}

#[tokio::test]
async fn a_signal_told_late_still_rings_and_a_person_is_heard_under_any_key() {
  let world = World::new().await;
  let each = json!({ "rules": [{ "on": { "event": "job-ended", "each": true } }] });
  let memory = world.promise("Report each job", each).await;
  let now = bmo_brain::store::now();
  world.signal("second", "job-ended", vec![], now + 2, None).await;
  world.pass(bmo_brain::store::now()).await;
  // One that happened before the last told, and reaches the brain after it.
  world.signal("first", "job-ended", vec![], now + 1, None).await;
  assert_eq!(world.status(memory).await.standing, RunStanding::Due);
  world.pass(bmo_brain::store::now()).await;
  assert_eq!(world.receiver.asked().len(), 2);

  let named = NewMemory {
    kind: "fact".to_owned(),
    text: "Somebody".to_owned(),
    actor_name: "writer-a".to_owned(),
    subjects: vec![subject("person", "10")],
    ..NewMemory::default()
  };
  world.served.client.memory_add(world.brain, &named).await.unwrap();
  let join = PersonJoin {
    keys: vec!["10".to_owned(), "20".to_owned()],
  };
  world.served.client.person_join(&join).await.unwrap();
  let from =
    json!({ "rules": [{ "on": { "event": "spoken", "subjects": [{ "type": "person", "key": "10" }] } }] });
  let asked = world.promise("Give the book back", from).await;
  world
    .signal("by-the-other", "spoken", vec![("person", "20")], bmo_brain::store::now() + 1, None)
    .await;
  assert_eq!(world.status(asked).await.standing, RunStanding::Due);
}

#[tokio::test]
async fn a_deadline_and_an_unless_are_judged_by_what_was_heard() {
  let world = World::new().await;
  let by = json!({ "rules": [{ "on": { "event": "job-ended", "by": "2090-01-01T09:00" } }] });
  let waited = world.promise("Check the build", by).await;
  assert_eq!(world.next_at(waited).await, Some(moment(1, "09:00")));
  let now = bmo_brain::store::now();
  world.signal("ended", "job-ended", vec![], now + 1, None).await;
  assert_eq!(world.next_at(waited).await, Some(now + 1));

  let mut unless = daily();
  unless["unless"] = json!([{ "event": "deployed" }]);
  let reminder = world.promise("Deploy today", unless).await;
  let now = bmo_brain::store::now();
  world.signal("deployed", "deployed", vec![], now + 1, None).await;
  assert_eq!(world.next_at(reminder).await, Some(moment(2, "09:00")));

  // Signals a running promise still reads outlive the window; the others go.
  world.signal("nobody", "use-ended", vec![], now, None).await;
  world.served.store.prune_signals(bmo_brain::store::now() + 1).await.unwrap();
  assert_eq!(world.signals_kept().await, ["deployed", "ended"]);
}

#[tokio::test]
async fn a_promise_near_an_anchor_follows_it() {
  let world = World::new().await;
  let client = &world.served.client;
  let body = |at: &str| AnchorBody {
    schedule: schedule(once(at)),
    lasts: serde_json::from_value(json!({ "hours": 2 })).unwrap(),
  };
  let near = |key: &str| json!({ "rules": [{ "near": { "of": { "anchor": { "unit": "unit-a", "key": key } }, "edge": "end", "offset": { "minutes": -30 } } }] });
  let missing = NewMemory {
    kind: "fact".to_owned(),
    text: "Leave".to_owned(),
    actor_name: "writer-a".to_owned(),
    schedule: Some(schedule(near("none"))),
    ..NewMemory::default()
  };
  assert_eq!(refused(client.memory_add(world.brain, &missing).await).0, 400);

  client.anchor_put("unit-a", "class", &body("2090-01-01T09:00")).await.unwrap();
  let memory = world.promise("Leave", near("class")).await;
  assert_eq!(world.next_at(memory).await, Some(moment(1, "10:30")));
  client.anchor_put("unit-a", "class", &body("2090-01-02T09:00")).await.unwrap();
  assert_eq!(world.next_at(memory).await, Some(moment(2, "10:30")));
  assert!(client.anchor_delete("unit-a", "class").await.unwrap().removed);
  assert_eq!(world.status(memory).await.standing, RunStanding::Ended);
  assert_eq!(world.stands(memory).await.0, MemoryStatus::Active);
}

#[tokio::test]
async fn a_brain_file_goes_in_before_its_anchor_and_rings_once_that_stands() {
  let world = World::new().await;
  let client = &world.served.client;
  let body = AnchorBody {
    schedule: schedule(once("2090-01-01T09:00")),
    lasts: None,
  };
  client.anchor_put("unit-a", "class", &body).await.unwrap();
  let near = json!({ "rules": [{ "near": { "of": { "anchor": { "unit": "unit-a", "key": "class" } } } }] });
  world.promise("Leave", near).await;
  let file = client.export(world.brain, &Default::default()).await.unwrap();
  client.anchor_delete("unit-a", "class").await.unwrap();

  let copy = brain_for(client, "agent-b").await;
  client.inject(copy, file).await.unwrap();
  client.anchor_put("unit-a", "class", &body).await.unwrap();
  let listed = client.schedules(copy, &Default::default()).await.unwrap();
  assert_eq!(listed.items[0].next_at, Some(moment(1, "09:00")));
}

#[tokio::test]
async fn a_turn_told_again_stops_at_the_signal_it_waits_for() {
  let world = World::new().await;
  let value = json!({ "rules": [], "also": ["2090-01-01T09:00"],
    "again": { "every": { "minutes": 10 }, "times": 5, "until": { "event": "read" } } });
  world.promise("Take the pill", value).await;

  world.pass(moment(1, "09:00")).await;
  world.signal("seen", "read", vec![], moment(1, "09:05"), None).await;
  world.pass(moment(1, "09:10")).await;
  world.pass(moment(1, "09:20")).await;
  assert_eq!(world.receiver.asked().len(), 1);
}

#[tokio::test]
async fn a_signal_before_the_deadline_is_told_once_and_one_since_the_start_counts() {
  let world = World::new().await;
  let by = json!({ "rules": [{ "on": { "event": "job-ended", "by": "2090-01-01T09:00" } }] });
  world.promise("Check the build", by).await;
  let now = bmo_brain::store::now();
  world.signal("ended", "job-ended", vec![], now + 1, None).await;
  world.pass(bmo_brain::store::now() + 1).await;
  world.pass(moment(1, "09:00")).await;
  assert_eq!(world.receiver.asked().len(), 1);

  world.signal("earlier", "deployed", vec![], now - HOUR, None).await;
  let since = json!({ "rules": [{ "on": { "event": "deployed" }, "start": "2020-01-01T00:00" }] });
  let memory = world.promise("Look at the deployment", since).await;
  assert_eq!(world.status(memory).await.standing, RunStanding::Due);
}

#[tokio::test]
async fn a_told_turn_that_is_moved_is_told_again_under_another_kind() {
  let world = World::new().await;
  let memory = world.promise("Water the plants", daily()).await;
  world.pass(moment(1, "09:00")).await;
  let change = ScheduleChange {
    action: ScheduleAction::Move,
    actor_name: "writer-a".to_owned(),
    turn: Some(moment(1, "09:00")),
    to: serde_json::from_value(json!("2090-01-01T15:00")).unwrap(),
    until: None,
  };
  world.served.client.schedule_change(world.brain, memory, &change).await.unwrap();
  world.pass(moment(1, "15:00")).await;

  let kinds: Vec<Value> = world.receiver.asked().iter().map(|body| body["kind"].clone()).collect();
  assert_eq!(kinds.len(), 2, "{kinds:?}");
  assert_ne!(kinds[0], kinds[1]);
}

#[tokio::test]
async fn an_order_held_back_owes_no_telling_then_nor_once_approved() {
  let world = World::new().await;
  let order = world.written("rule", "Water the plants", daily()).await;
  let store = &world.served.store;
  let nine = moment(1, "09:00");
  store.ring(nine).await.unwrap();
  assert_eq!(store.owed_tellings(nine).await.unwrap().len(), 1);

  world.moved(order, MemoryStatus::Pending).await;
  waker::deliver(store, &world.receiver.receiver(), nine).await.unwrap();
  assert_eq!(world.said(), Vec::<String>::new());

  world.moved(order, MemoryStatus::Active).await;
  let owed = store.owed_tellings(nine).await.unwrap();
  assert!(owed.is_empty(), "{owed:?}");
  assert_eq!(world.status(order).await.standing, RunStanding::Due);
}

#[tokio::test]
async fn an_order_held_back_or_closed_while_another_is_told_is_not_told_itself() {
  let world = World::new().await;
  world.written("rule", "Water the plants", daily()).await;
  let held = world.written("rule", "Open the shop", daily()).await;
  let closed = world.written("rule", "Sweep the yard", daily()).await;
  let store = &world.served.store;
  let nine = moment(1, "09:00");
  store.ring(nine).await.unwrap();
  assert_eq!(store.owed_tellings(nine).await.unwrap().len(), 3);

  world.receiver.hold();
  let receiver = world.receiver.receiver();
  let moved = async {
    until(|| world.receiver.asked().len() == 1).await;
    world.moved(held, MemoryStatus::Pending).await;
    world.moved(closed, MemoryStatus::Invalidated).await;
    world.receiver.release();
  };
  let (delivered, ()) = tokio::join!(waker::deliver(store, &receiver, nine), moved);

  delivered.unwrap();
  let said = world.said();
  assert_eq!(said.len(), 1, "{said:?}");
  assert!(said[0].contains("Water the plants"), "{said:?}");
}

#[tokio::test]
async fn a_promise_near_an_order_held_back_waits_for_its_approval_and_is_not_closed() {
  let world = World::new().await;
  let order = world.written("rule", "Open the shop", daily()).await;
  let before = json!({ "rules": [{ "near": { "of": { "memory": order }, "offset": { "hours": -1 } } }] });
  let promise = world.promise("Take the keys", before).await;
  let eight = moment(1, "08:00");
  world.pass(eight).await;
  assert_eq!(world.said().len(), 1);

  world.moved(order, MemoryStatus::Pending).await;
  world.pass(eight).await;
  assert_eq!(world.stands(promise).await.0, MemoryStatus::Active);
  assert_eq!(world.status(promise).await.standing, RunStanding::Waiting);

  world.moved(order, MemoryStatus::Active).await;
  let status = world.status(promise).await;
  assert_eq!((status.standing, status.next_at), (RunStanding::Due, Some(moment(2, "08:00"))));
}

#[tokio::test]
async fn a_promise_worded_anew_as_it_rings_is_told_and_takes_its_new_words() {
  let world = World::new().await;
  let promise = world.promise("Water the plants", daily()).await;
  let store = &world.served.store;
  let nine = moment(1, "09:00");
  let mut holding = PgConnection::connect(&world.served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; LOCK TABLE schedule_tellings IN SHARE MODE")
    .execute(&mut holding)
    .await
    .unwrap();

  let anew = MemoryVersion {
    text: Some("Water the ferns".to_owned()),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  // The ring is stopped at its telling before the new version comes.
  let versioned = async {
    locked_out(&mut watching, 1).await;
    tokio::join!(world.served.client.memory_version(world.brain, promise, &anew), async {
      locked_out(&mut watching, 2).await;
      sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
    })
  };
  let (rung, (versioned, ())) = tokio::join!(store.ring(nine), versioned);

  rung.unwrap();
  versioned.unwrap();
  let owed = store.owed_tellings(nine).await.unwrap();
  assert_eq!(owed.iter().map(|owed| owed.text.as_str()).collect::<Vec<_>>(), ["Water the ferns"]);
}

#[tokio::test]
async fn a_signal_reaches_a_promise_resumed_or_rung_while_it_waits_for_a_brain() {
  let world = World::new().await;
  let deployed = || json!({ "rules": [{ "on": { "event": "deployed" } }] });
  world.promise("Look at the deployment", deployed()).await;
  let first = world.brain;
  let world = World {
    brain: brain_for(&world.served.client, "agent-b").await,
    ..world
  };
  let resumed = world.promise("Tell the team", deployed()).await;
  world.changed(resumed, ScheduleAction::Pause).await;
  let mut either = deployed();
  either["rules"].as_array_mut().unwrap().push(json!({ "at": ["2090-01-01T09:00"] }));
  let rung = world.promise("Write the notes", either).await;
  let mut holding = PgConnection::connect(&world.served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
  sqlx::raw_sql(&format!("BEGIN; SELECT id FROM brains WHERE id = {first} FOR UPDATE"))
    .execute(&mut holding)
    .await
    .unwrap();

  // The signal waits for the first brain, and both promises of the second are read past its moment meanwhile.
  let nine = moment(1, "09:00");
  let read_past = async {
    locked_out(&mut watching, 1).await;
    world.changed(resumed, ScheduleAction::Resume).await;
    world.served.store.ring(nine).await.unwrap();
    sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
  };
  tokio::join!(world.signal("seen", "deployed", vec![], bmo_brain::store::now(), None), read_past);

  for promise in [resumed, rung] {
    let status = world.status(promise).await;
    assert_eq!(status.standing, RunStanding::Due, "{}", status.memory_id);
  }
}

#[tokio::test]
async fn a_signal_reaches_a_promise_written_as_it_is_taken() {
  let world = World::new().await;
  let deployed = || json!({ "rules": [{ "on": { "event": "deployed" } }] });
  let standing = world.promise("Look at the deployment", deployed()).await;
  let mut holding = PgConnection::connect(&world.served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
  sqlx::raw_sql("BEGIN; LOCK TABLE schedules IN SHARE MODE")
    .execute(&mut holding)
    .await
    .unwrap();

  // The promise has read the signals and is not yet kept as the signal lists who listens.
  let signalled = async {
    locked_out(&mut watching, 1).await;
    tokio::join!(
      world.signal("seen", "deployed", vec![], bmo_brain::store::now() + MINUTE, None),
      async {
        locked_out(&mut watching, 2).await;
        sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
      }
    )
  };
  let (written, _) = tokio::join!(world.promise("Tell the team", deployed()), signalled);

  for promise in [standing, written] {
    assert_eq!(world.status(promise).await.standing, RunStanding::Due);
  }
}

#[tokio::test]
async fn a_ring_that_waited_behind_a_signal_tells_of_it_once_and_loses_none_told_late() {
  let world = World::new().await;
  let deployed = json!({ "rules": [{ "on": { "event": "deployed", "each": true } }] });
  world.promise("Look at the deployment", deployed).await;
  let now = bmo_brain::store::now;
  let early = now();
  world.signal("first", "deployed", vec![], early + 1, None).await;
  world.pass(now() + 1).await;
  assert_eq!(world.said().len(), 1);

  world.signal("second", "deployed", vec![], now() + 1, None).await;
  let mut holding = PgConnection::connect(&world.served.address()).await.unwrap();
  let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
  sqlx::raw_sql(&format!("BEGIN; SELECT id FROM brains WHERE id = {} FOR UPDATE", world.brain))
    .execute(&mut holding)
    .await
    .unwrap();

  // One told late, its moment read past already, one new, and the ring, each waiting behind the one before.
  let asked = now() + 1;
  let rung = async {
    locked_out(&mut watching, 2).await;
    tokio::join!(world.served.store.ring(asked), async {
      locked_out(&mut watching, 3).await;
      sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
    })
  };
  let new = async {
    let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
    locked_out(&mut watching, 1).await;
    world.signal("new", "deployed", vec![], asked, None).await
  };
  let (_, _, (rung, ())) = tokio::join!(world.signal("late", "deployed", vec![], early, None), new, rung);
  rung.unwrap();

  world.pass(now() + MINUTE).await;
  world.pass(now() + MINUTE).await;
  let said = world.said();
  assert_eq!(said.len(), 2, "{said:?}");
  assert!(said[1].contains("missed before it: 2"), "{said:?}");
}

#[tokio::test]
async fn an_edit_that_waited_behind_a_signal_or_its_ring_leaves_it_told_once() {
  for (ringing, ahead) in [(false, 1), (false, MINUTE), (true, 1), (true, MINUTE)] {
    let case = format!("ringing: {ringing}, {ahead} ms ahead");
    let world = World::new().await;
    let mut either = daily();
    let deployed = json!({ "on": { "event": "deployed", "each": true } });
    either["rules"].as_array_mut().unwrap().push(deployed);
    let promise = world.promise("Look at the deployment", either).await;
    let now = bmo_brain::store::now;
    world.signal("first", "deployed", vec![], now() + 1, None).await;
    let mut holding = PgConnection::connect(&world.served.address()).await.unwrap();
    let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
    sqlx::raw_sql(&format!("BEGIN; SELECT id FROM brains WHERE id = {} FOR UPDATE", world.brain))
      .execute(&mut holding)
      .await
      .unwrap();

    // The second signal's moment, and the ring's: gone by as the edit is made, or later than the edit's own.
    let asked = now() + ahead;
    let ring = async {
      if ringing {
        world.served.store.ring(asked).await.unwrap();
      }
    };
    let skipped = async {
      let mut watching = PgConnection::connect(&world.served.address()).await.unwrap();
      let before = if ringing { 2 } else { 1 };
      locked_out(&mut watching, before).await;
      tokio::join!(world.changed_so(promise, ScheduleAction::Skip, Some(moment(1, "09:00")), None), async {
        locked_out(&mut watching, before + 1).await;
        sqlx::raw_sql("COMMIT").execute(&mut holding).await.unwrap();
      })
    };
    let waiting = async {
      locked_out(&mut watching, 1).await;
      tokio::join!(ring, skipped)
    };
    tokio::join!(world.signal("second", "deployed", vec![], asked, None), waiting);

    // The ring, or an edit both were due by, tells of the two as one; else the edit rings the first, and the
    // second comes in its time.
    let told = world.told_by(&[2, 3, 4].map(|minutes| now() + minutes * MINUTE)).await;
    let said = world.said();
    let together = ringing || ahead == 1;
    assert_eq!(told[1..], if together { [1, 1] } else { [2, 2] }, "{case}: {said:?}");
    let as_one = said.iter().filter(|said| said.contains("missed before it: 1")).count();
    assert_eq!(as_one, usize::from(together), "{case}: {said:?}");
    assert_eq!(world.next_at(promise).await, Some(moment(2, "09:00")), "{case}");
  }
}

/// A promise with turns of its own that tells of each merge half an hour after it, until it is confirmed.
fn merged(at: Value) -> Value {
  json!({
    "rules": [{ "at": at }, { "on": { "event": "merged", "each": true, "offset": { "minutes": 30 } }, "start": "2020-01-01T00:00" }],
    "again": { "every": { "hours": 9 }, "times": 1, "until": { "event": "confirmed" } }
  })
}

#[tokio::test]
async fn a_signal_told_after_its_offset_has_passed_rings_once_whatever_ring_comes_between() {
  // An ordinary ring inside the offset, and one that waited behind the signal and another.
  for (clock, waited) in [("09:10", false), ("10:00", true)] {
    let world = World::new().await;
    let own = json!(["2090-01-01T09:00", format!("2090-01-01T{clock}")]);
    let promise = world.promise("Read the merge", merged(own)).await;
    world.pass(moment(1, "09:00")).await;
    assert_eq!(world.said().len(), 1);

    world.signal("late", "merged", vec![], moment(1, "08:00"), None).await;
    let asked = moment(1, clock);
    if waited {
      world.signal("other", "confirmed", vec![], asked - 10, None).await;
      let mut held = PgConnection::connect(&world.served.address()).await.unwrap();
      for (id, heard) in [("late", asked + 10), ("other", asked + 20)] {
        sqlx::query("UPDATE schedule_signals SET heard_at = $2 WHERE id = $1")
          .bind(id)
          .bind(heard)
          .execute(&mut held)
          .await
          .unwrap();
      }
    }
    world.served.store.ring(asked).await.unwrap();

    for later in [asked + MINUTE, asked + 31 * MINUTE, moment(1, "12:00")] {
      world.pass(later).await;
    }
    let said = world.said();
    assert_eq!(said.len(), 2, "{waited}: {said:?}");
    assert!(said[1].contains("missed before it: 1"), "{waited}: {said:?}");

    // One overdue already rings as it is told.
    let read = if waited { asked + 20 } else { asked };
    world.signal("overdue", "merged", vec![], moment(1, "08:10"), None).await;
    assert_eq!(world.next_at(promise).await, Some(read + 1), "{waited}");
  }
}

#[tokio::test]
async fn an_edit_loses_no_signal_told_after_its_offset_has_passed() {
  let world = World::new().await;
  let promise = world.promise("Read the merge", merged(json!(["2090-01-01T09:00"]))).await;
  let now = bmo_brain::store::now();
  // A promise written three hours ago and read last one hour ago.
  let mut held = PgConnection::connect(&world.served.address()).await.unwrap();
  sqlx::query("UPDATE schedules SET settled_at = $1, cursor = $2, read_at = $2")
    .bind(now - 3 * HOUR)
    .bind(now - HOUR)
    .execute(&mut held)
    .await
    .unwrap();
  world.signal("late", "merged", vec![], now - 2 * HOUR, None).await;
  world.changed(promise, ScheduleAction::Skip).await;

  world.pass(bmo_brain::store::now()).await;
  world.pass(bmo_brain::store::now() + HOUR).await;
  let said = world.said();
  assert_eq!(said.len(), 1, "{said:?}");
}

#[tokio::test]
async fn a_signal_told_late_beside_another_of_its_event_loses_no_turn() {
  let once = json!({ "event": "deployed", "offset": { "minutes": 45 } });
  let all =
    json!({ "all": [{ "event": "deployed" }, { "event": "job-ended" }], "offset": { "minutes": 45 } });
  for on in [once, all] {
    let world = World::new().await;
    let own = json!({ "at": ["2090-01-01T08:00", "2090-01-01T10:30"] });
    world.promise("Look at the deployment", json!({ "rules": [own, { "on": on }] })).await;
    world.pass(moment(1, "10:00")).await;
    world.signal("ended", "job-ended", vec![], moment(1, "09:00"), None).await;
    world.signal("in time", "deployed", vec![], moment(1, "09:50"), None).await;
    world.signal("late", "deployed", vec![], moment(1, "07:00"), None).await;

    for clock in ["10:30", "10:35", "11:00"] {
      world.pass(moment(1, clock)).await;
    }
    let said = world.said();
    assert_eq!(said.len(), 2, "{on}: {said:?}");
    assert!(said[1].contains("missed before it: 1"), "{on}: {said:?}");
  }
}

#[tokio::test]
async fn signals_told_late_in_a_pause_ring_once_as_it_ends() {
  for (told, minutes) in [("11:50", 30), ("10:00", 180)] {
    for each in [true, false] {
      let case = format!("told {told}, each: {each}");
      let world = World::new().await;
      let on = json!({ "event": "deployed", "each": each, "offset": { "minutes": minutes } });
      let paused = json!({ "rules": [{ "on": on }], "paused": { "until": "2090-01-01T12:00" } });
      let promise = world.promise("Look at the deployment", paused).await;
      world.read_back_to(bmo_brain::store::now(), moment(1, told)).await;

      // Each telling reads the promise again, the first signal then a second time.
      for (id, happened) in [("first", "08:00"), ("second", "08:30")] {
        world.signal(id, "deployed", vec![], moment(1, happened), None).await;
        assert_eq!(world.next_at(promise).await, Some(moment(1, "12:00")), "{case}, {id}");
      }

      let clocks = ["11:59", "12:00", "12:01", "15:00"].map(|clock| moment(1, clock));
      assert_eq!(world.told_by(&clocks).await, [0, 1, 1, 1], "{case}");
      let expected = if each { MemoryStatus::Active } else { MemoryStatus::Done };
      assert_eq!(world.stands(promise).await.0, expected, "{case}");
    }
  }
}

#[tokio::test]
async fn an_edit_in_a_pause_keeps_the_signal_it_holds_back() {
  let far = json!({ "at": ["2090-01-01T09:00"] });
  for each in [true, false] {
    let edits = [
      "read again",
      "skipped",
      "worded",
      "ruled anew",
      "merged",
      "merged and undone",
      "from the version before",
      "skipped before another",
    ];
    for edit in edits {
      let case = format!("{edit}, each: {each}");
      let world = World::new().await;
      let ends = hours_on(6);
      let promise = world.told_late(json!([deployed(each), far]), ends).await;
      let mut version = MemoryVersion {
        actor_name: "writer-a".to_owned(),
        ..MemoryVersion::default()
      };
      let skip = ScheduleAction::Skip;
      match edit {
        "skipped" => world.changed_so(promise, skip, Some(moment(2, "09:00")), None).await,
        "skipped before another" => {
          world.changed_so(promise, skip, Some(moment(2, "09:00")), None).await;
          let now = bmo_brain::store::now();
          world.signal("late too", "deployed", vec![], now - 3 * HOUR, None).await;
        }
        "worded" => version.text = Some("Look at the last deployment".to_owned()),
        "ruled anew" => {
          // Its rules carry no `start`, so they start now, after the signal happened.
          let on = json!({ "on": { "event": "deployed", "each": each } });
          let rules = json!([on, far, { "at": ["2090-01-03T09:00"] }]);
          let anew = json!({ "rules": rules, "paused": { "until": wall(ends) } });
          version.schedule = Some(Some(schedule(anew)));
        }
        "merged" | "merged and undone" => {
          let other = NewMemory {
            kind: "fact".to_owned(),
            text: "The deployment is watched".to_owned(),
            actor_name: "writer-a".to_owned(),
            ..NewMemory::default()
          };
          let other = world.served.client.memory_add(world.brain, &other).await.unwrap().id;
          let merge = MemoryMerge {
            memory_ids: vec![promise, other],
            kind: "fact".to_owned(),
            text: "Look at the watched deployment".to_owned(),
            actor_name: "writer-a".to_owned(),
            ..MemoryMerge::default()
          };
          let merged = world.served.client.memory_merge(world.brain, &merge).await.unwrap().id;
          if edit == "merged and undone" {
            // As a run that merged them records it.
            sqlx::query("INSERT INTO node_moves (run_id, memory_id, before, at) SELECT 'run', id, $2, 1 FROM UNNEST($1::bigint[]) AS id")
              .bind(vec![promise, other])
              .bind(json!({ "step": "merge", "merged": merged, "status": "active" }))
              .execute(&world.served.store.pool)
              .await
              .unwrap();
            assert_eq!(world.served.store.undo_moves("run").await.unwrap().unmerged, 2);
          }
        }
        "from the version before" => {
          // The column as the migration that adds it leaves it.
          let mut db = PgConnection::connect(&world.served.address()).await.unwrap();
          sqlx::query("UPDATE schedules SET late = '[]'").execute(&mut db).await.unwrap();
          world.changed_so(promise, skip, Some(moment(2, "09:00")), None).await;
        }
        _ => {
          world.status(promise).await;
          let now = bmo_brain::store::now();
          world.served.store.ring(now).await.unwrap();
          world.signal("elsewhere", "job-ended", vec![], now, None).await;
        }
      }
      if version.text.is_some() || version.schedule.is_some() {
        world.served.client.memory_version(world.brain, promise, &version).await.unwrap();
      }

      let moments = [ends - MINUTE, ends, ends + MINUTE, ends + HOUR];
      assert_eq!(world.told_by(&moments).await, [0, 1, 1, 1], "{case}");

      // A rule that rings once has rung, whatever it hears after; one that rings each time goes on.
      world.signal("next", "deployed", vec![], ends + 2 * HOUR, None).await;
      let expected = if each { 2 } else { 1 };
      assert_eq!(world.told_by(&[ends + 3 * HOUR]).await, [expected], "{case}");
    }
  }
}

#[tokio::test]
async fn a_signal_held_back_rings_once_wherever_its_pause_comes_to_end() {
  for each in [true, false] {
    let world = World::new().await;
    let promise = world.told_late(json!([deployed(each)]), hours_on(6)).await;
    world.changed(promise, ScheduleAction::Resume).await;
    let now = bmo_brain::store::now();
    assert_eq!(world.told_by(&[now + 1, now + MINUTE, now + 7 * HOUR]).await, [1, 1, 1], "each: {each}");

    let world = World::new().await;
    let (first, last) = (hours_on(6), hours_on(9));
    let promise = world.told_late(json!([deployed(each)]), first).await;
    world.paused(promise, last).await;
    let moments = [first, last - MINUTE, last, last + MINUTE];
    assert_eq!(world.told_by(&moments).await, [0, 0, 1, 1], "each: {each}");

    let world = World::new().await;
    let promise = world.told_late(json!([deployed(each)]), first).await;
    world.changed(promise, ScheduleAction::Pause).await;
    assert_eq!(world.told_by(&[last]).await, [0], "each: {each}");
    world.changed(promise, ScheduleAction::Resume).await;
    assert_eq!(world.told_by(&[last + 1, last + MINUTE]).await, [1, 1], "each: {each}");
  }
}

#[tokio::test]
async fn a_signal_held_back_rings_though_the_turn_as_the_pause_ends_is_changed() {
  for (action, told) in [(ScheduleAction::Skip, [0, 1, 1, 1]), (ScheduleAction::Move, [0, 1, 1, 2])] {
    let world = World::new().await;
    let ends = hours_on(6);
    let own = json!({ "at": [wall(ends), "2090-01-01T09:00"] });
    let promise = world.told_late(json!([own, deployed(true)]), ends).await;
    let change = ScheduleChange {
      action,
      actor_name: "writer-a".to_owned(),
      turn: Some(ends),
      to: (action == ScheduleAction::Move).then(|| WallTime(wall(ends + 3 * HOUR).parse().unwrap())),
      until: None,
    };
    world.served.client.schedule_change(world.brain, promise, &change).await.unwrap();

    let moments = [ends - MINUTE, ends, ends + HOUR, ends + 3 * HOUR];
    assert_eq!(world.told_by(&moments).await, told, "{action:?}");
  }
}

#[tokio::test]
async fn a_rule_that_rings_once_rings_once_though_written_anew_in_the_pause_and_told_of_late() {
  let far = json!({ "at": ["2090-01-01T09:00"] });
  for before in [true, false] {
    let world = World::new().await;
    let ends = hours_on(6);
    let promise = world.told_late(json!([deployed(false), far]), ends).await;
    let anew =
      json!({ "rules": [{ "on": { "event": "deployed" } }, far], "paused": { "until": wall(ends) } });
    let version = MemoryVersion {
      actor_name: "writer-a".to_owned(),
      schedule: Some(Some(schedule(anew))),
      ..MemoryVersion::default()
    };
    world.served.client.memory_version(world.brain, promise, &version).await.unwrap();

    // Another happens between the end of the pause and the late ring, heard before that ring or after it.
    let second = || world.signal("second", "deployed", vec![], ends + 2 * MINUTE, None);
    if before {
      second().await;
    }
    assert_eq!(world.told_by(&[ends + 5 * MINUTE]).await, [1], "before: {before}");
    if !before {
      second().await;
    }
    assert_eq!(world.told_by(&[ends + 6 * MINUTE, ends + HOUR]).await, [1, 1], "before: {before}");
    assert!(!world.said()[0].contains("missed before it"), "{before}: {:?}", world.said());
  }
}

#[tokio::test]
async fn a_promise_near_one_rung_early_for_a_day_off_still_rings() {
  for late in [0, 5 * MINUTE] {
    let world = World::new().await;
    // Two days after a Thursday, on a Saturday, so it rings on the Friday.
    let on = json!({ "event": "deployed", "offset": { "days": 2 } });
    let early = json!({ "rules": [{ "on": on }], "shift": "before", "country": "KR" });
    let early = world.promise("Look at the deployment", early).await;
    let near = json!({ "rules": [{ "near": { "of": { "memory": early }, "offset": { "days": 1 } } }] });
    let after = world.promise("Tell the team", near).await;
    world.signal("seen", "deployed", vec![], moment(5, "11:00"), None).await;
    assert_eq!(world.next_at(early).await, Some(moment(6, "11:00")));

    assert_eq!(world.told_by(&[moment(6, "11:00") + late]).await, [1]);
    assert_eq!(world.next_at(after).await, Some(moment(7, "11:00")), "{late} ms late");
    assert_eq!(world.told_by(&[moment(7, "11:00"), moment(9, "11:00")]).await, [2, 2], "{late} ms late");
  }
}

/// A promise told late of a signal, each of its moments a day and a time of January 2090. The 6th is a Friday.
struct Late {
  shift: &'static str,
  /// How many days after the signal it rings.
  days: i64,
  happened: (u32, &'static str),
  told: (u32, &'static str),
  paused: Option<(u32, &'static str)>,
  rung: (u32, &'static str),
}

const fn late(
  (shift, days): (&'static str, i64),
  happened: (u32, &'static str),
  told: (u32, &'static str),
  paused: Option<(u32, &'static str)>,
  rung: (u32, &'static str),
) -> Late {
  Late {
    shift,
    days,
    happened,
    told,
    paused,
    rung,
  }
}

const LATE: [Late; 10] = [
  late(("after", 0), (7, "08:00"), (7, "08:30"), Some((7, "12:00")), (9, "08:00")),
  late(("after", 0), (6, "08:00"), (6, "10:00"), Some((7, "12:00")), (9, "12:00")),
  late(("after", 0), (7, "14:00"), (7, "15:00"), Some((8, "10:00")), (9, "14:00")),
  late(("after", 2), (5, "14:00"), (8, "10:00"), None, (9, "14:00")),
  late(("after", 0), (7, "14:00"), (8, "10:00"), None, (9, "10:00")),
  late(("after", 0), (6, "08:00"), (7, "10:00"), None, (9, "10:00")),
  late(("before", 0), (6, "08:00"), (6, "10:00"), Some((7, "12:00")), (9, "12:00")),
  late(("before", 3), (5, "20:00"), (6, "10:00"), Some((7, "12:00")), (9, "10:00")),
  late(("before", 3), (5, "08:00"), (6, "10:00"), None, (6, "10:00")),
  late(("before", 0), (6, "08:00"), (7, "10:00"), None, (9, "10:00")),
];

impl Late {
  fn schedule(&self, each: bool, own: &Value) -> Value {
    let on = json!({ "event": "deployed", "each": each, "offset": { "days": self.days } });
    let on = json!({ "on": on, "start": "2020-01-01T00:00" });
    let mut value = json!({ "rules": [on, own], "shift": self.shift, "country": "KR" });
    if let Some((day, clock)) = self.paused {
      value["paused"] = json!({ "until": wall(moment(day, clock)) });
    }
    value
  }

  /// The signal told once every promise of `world` was read up to that moment.
  async fn tell(&self, world: &World) {
    let ((day, clock), (told_day, told)) = (self.happened, self.told);
    world.read_back_to(moment(1, "09:00"), moment(told_day, told) - 1).await;
    world.signal("late", "deployed", vec![], moment(day, clock), None).await;
  }

  fn rung(&self) -> i64 {
    moment(self.rung.0, self.rung.1)
  }
}

#[tokio::test]
async fn a_signal_told_late_rings_once_wherever_shift_puts_its_turn() {
  for case in LATE {
    for (each, between) in [(true, false), (true, true), (false, false), (false, true)] {
      let world = World::new().await;
      let rung = case.rung();
      // A turn of the promise's own right before the signal's, or one far off.
      let clocks = if between {
        [rung - 5 * MINUTE, moment(30, "09:00")]
      } else {
        [moment(30, "09:00"); 2]
      };
      let own = json!({ "at": clocks.map(wall) });
      world.promise("Look at the deployment", case.schedule(each, &own)).await;
      case.tell(&world).await;

      // A turn right as the signal is told goes by before it, and one in the pause is not told.
      let before = usize::from(between && rung > moment(case.told.0, case.told.1));
      let (tuesday, wednesday) = (moment(10, "23:00"), moment(11, "23:00"));
      let told = world.told_by(&[rung - 4 * MINUTE, rung, tuesday, wednesday]).await;
      let words =
        format!("{}, {} days after {:?}, told {:?}", case.shift, case.days, case.happened, case.told);
      let expected = [before, before + 1, before + 1, before + 1];
      assert_eq!(told, expected, "{words}, pause {:?}, each: {each}, between: {between}", case.paused);
    }
  }
}

#[tokio::test]
async fn two_rules_of_one_signal_told_late_each_ring_once() {
  let world = World::new().await;
  let on = |days: i64| {
    let on = json!({ "event": "deployed", "each": true, "offset": { "days": days } });
    json!({ "on": on, "start": "2020-01-01T00:00" })
  };
  let both = json!({ "rules": [on(0), on(1)], "shift": "after", "country": "KR" });
  world.promise("Look at the deployment", both).await;
  world.read_back_to(moment(1, "09:00"), moment(7, "10:00") - 1).await;
  world.signal("late", "deployed", vec![], moment(6, "08:00"), None).await;

  // Its Saturday turn moves to Monday; the Friday one, over as it is told on Saturday, waits for Monday too.
  let clocks = ["07:59", "08:00", "09:59", "10:00", "23:00"].map(|clock| moment(9, clock));
  assert_eq!(world.told_by(&clocks).await, [0, 1, 1, 2, 2]);
}

#[tokio::test]
async fn a_promise_near_one_told_late_of_its_signal_rings_after_it_did() {
  for case in LATE {
    for each in [true, false] {
      let world = World::new().await;
      let far = json!({ "at": ["2090-01-30T09:00"] });
      let source = world.promise("Look at the deployment", case.schedule(each, &far)).await;
      let near = json!({ "rules": [{ "near": { "of": { "memory": source }, "offset": { "hours": 1 } } }] });
      let near = world.promise("Tell the team", near).await;
      case.tell(&world).await;

      let words = format!("{}, {:?}, told {:?}, each: {each}", case.shift, case.happened, case.told);
      let due = case.rung() + HOUR;
      assert_eq!(world.next_at(near).await, Some(due), "{words}");
      assert_eq!(world.told_by(&[case.rung() + 5 * MINUTE]).await, [1], "{words}");
      assert_eq!(world.next_at(near).await, Some(due), "{words}, once the first rang");
      assert_eq!(world.told_by(&[due - MINUTE, due, moment(11, "23:00")]).await, [1, 2, 2], "{words}");
    }
  }
}

/// The Friday deployment of 20:01, told at 23:11 to a promise that rang by its clock at 20:11.
const FRIDAY: [(&str, &str); 1] = [("20:01", "23:11")];

/// A promise `hours` after another's turns, never on a Saturday.
fn weekdays_near(source: i64, hours: i64) -> Value {
  json!({ "rules": [{ "near": { "of": { "memory": source }, "offset": { "hours": hours } } }],
    "except": [{ "weekdays": ["saturday"] }], "country": "KR" })
}

impl World {
  /// A promise that rings an hour after each deployment, with turns of its own on Friday the sixth at 20:11 and on the
  /// thirtieth at 09:00.
  async fn deploying(&self) -> i64 {
    let own = json!({ "at": ["2090-01-06T20:11", "2090-01-30T09:00"] });
    self.promise("Look at the deployment", json!({ "rules": [hourly(None), own] })).await
  }

  /// Friday the sixth passed, each deployment rung as it is told: when it happened and when it was told.
  async fn friday(&self, deployments: &[(&str, &str)]) {
    self.told_by(&[moment(6, "20:11"), moment(6, "21:11"), moment(6, "21:12")]).await;
    for (happened, told) in deployments {
      let told = moment(6, told);
      self.told_at(told.to_string().as_str(), moment(6, happened), told).await;
      self.told_by(&[told, told + MINUTE]).await;
    }
  }

  /// How often `text` was posted.
  fn times(&self, text: &str) -> usize {
    self.said().iter().filter(|said| said.contains(text)).count()
  }

  /// The version of `promise` that stands after its edits.
  async fn standing(&self, promise: i64) -> i64 {
    sqlx::query_scalar(
      "SELECT id FROM memories WHERE status = 'active' \
       AND lineage_id = (SELECT lineage_id FROM memories WHERE id = $1)",
    )
    .bind(promise)
    .fetch_one(&self.served.store.pool)
    .await
    .unwrap()
  }

  /// The promise's row as the version before left it where it dropped the turn beside a late ring: its next turn, by its
  /// clock, on the thirtieth.
  async fn passed_over_by_the_version_before(&self, promise: i64) {
    let next = moment(30, "10:00");
    let left = sqlx::query(
      "UPDATE schedules SET next_at = $2, next_turn = 'at:' || $2::text \
       WHERE lineage_id = (SELECT lineage_id FROM memories WHERE id = $1) AND next_at < $2",
    )
    .bind(promise)
    .bind(next)
    .execute(&self.served.store.pool)
    .await
    .unwrap();
    assert_eq!(left.rows_affected(), 1);
  }
}

#[tokio::test]
async fn a_promise_near_one_told_late_rings_once_though_except_drops_the_day_after_its_ring() {
  for shift in [None, Some("after")] {
    let world = World::new().await;
    let source = world.deploying().await;
    let mut value = weekdays_near(source, 1);
    if let Some(shift) = shift {
      value["shift"] = json!(shift);
    }
    let near = world.promise("Tell the team", value.clone()).await;
    let half = json!({ "rules": [{ "near": { "of": { "memory": near }, "offset": { "minutes": 30 } } }],
      "except": [{ "weekdays": ["saturday"] }], "country": "KR" });
    world.promise("Write it down", half).await;
    world
      .told_by(&[moment(6, "20:11"), moment(6, "21:11"), moment(6, "21:41"), moment(6, "21:42")])
      .await;
    assert_eq!([world.times("Tell the team"), world.times("Write it down")], [1, 1], "{shift:?}");

    // An hour after 23:11 is Saturday; an hour after the 21:01 the deployment gave is not.
    world.told_at("late", moment(6, "20:01"), moment(6, "23:11")).await;
    world.told_by(&["23:11", "23:12", "23:13"].map(|clock| moment(6, clock))).await;
    assert_eq!([world.times("Tell the team"), world.times("Write it down")], [2, 2], "{shift:?}");

    world.edited(near).await;
    world.told_by(&[moment(6, "23:20")]).await;
    world.paused(near, moment(6, "23:40")).await;
    world.told_by(&[moment(6, "23:40"), moment(6, "23:41")]).await;
    value["except"] = json!([]);
    world.scheduled(world.standing(near).await, value).await;
    let after = [
      moment(6, "23:50"),
      moment(7, "00:11"),
      moment(7, "00:12"),
      moment(9, "12:00"),
      moment(9, "12:01"),
    ];
    world.told_by(&after).await;
    assert_eq!(
      [world.times("Tell the team"), world.times("Write it down")],
      [2, 2],
      "{shift:?}, edited"
    );
  }
}

#[tokio::test]
async fn a_promise_near_one_told_late_waits_for_the_turn_the_signal_gives_where_that_is_ahead() {
  let world = World::new().await;
  let source = world.deploying().await;
  let near = world.promise("Tell the team", weekdays_near(source, 3)).await;
  // The turn beside the clock's is 23:11, and the deployment's own 23:40.
  world.friday(&[("19:40", "23:12")]).await;

  assert_eq!(world.times("Tell the team"), 1);
  assert_eq!(world.next_at(near).await, Some(moment(6, "23:40")));
  world.told_by(&[moment(6, "23:39")]).await;
  assert_eq!(world.times("Tell the team"), 1);
  world.told_by(&[moment(6, "23:40"), moment(6, "23:41"), moment(9, "12:00")]).await;
  assert_eq!(world.times("Tell the team"), 2);
}

#[tokio::test]
async fn a_promise_near_one_told_late_is_silent_where_it_rang_past_the_turn_the_signal_gives() {
  let world = World::new().await;
  let source = world.deploying().await;
  world.promise("Tell the team", weekdays_near(source, 1)).await;
  // The first has it ring at 23:30, past the 21:50 of the second.
  world.friday(&[("20:15", "22:30")]).await;
  world.told_by(&[moment(6, "23:30"), moment(6, "23:31")]).await;
  assert_eq!(world.times("Tell the team"), 2);
  world.told_at("second", moment(6, "19:50"), moment(6, "23:40")).await;
  world
    .told_by(&[moment(6, "23:40"), moment(6, "23:41"), moment(9, "12:00"), moment(9, "12:01")])
    .await;

  assert_eq!([world.times("Look at the deployment"), world.times("Tell the team")], [3, 2]);
}

#[tokio::test]
async fn a_promise_near_one_told_late_keeps_to_the_bounds_of_its_rule() {
  // Whether the turn beside the late ring is past the rule's end, or the signal's own is before its start.
  for (bound, at, rings) in [("until", "2090-01-06T23:30", 2), ("start", "2090-01-06T22:30", 0)] {
    let world = World::new().await;
    let source = world.deploying().await;
    let mut value = weekdays_near(source, 1);
    value["rules"][0][bound] = json!(at);
    value["rules"].as_array_mut().unwrap().push(json!({ "at": ["2090-01-30T10:00"] }));
    if bound == "until" {
      value["except"] = json!([]);
    }
    world.promise("Tell the team", value).await;
    world.friday(&FRIDAY).await;
    world
      .told_by(&[moment(7, "00:11"), moment(7, "00:12"), moment(9, "12:00"), moment(9, "12:01")])
      .await;

    assert_eq!(world.times("Tell the team"), rings, "{bound}");
  }
}

impl World {
  /// A promise that rings an hour after each deployment, on Friday the sixth at 09:00, which rang, and on the
  /// thirtieth; and "Tell the team" a day after its turns, never on a Saturday, with `count` of those and `own` turns.
  async fn beside_thursday(&self, count: Option<u32>, own: &[&str]) -> (i64, i64) {
    let clock = json!({ "at": ["2090-01-06T09:00", "2090-01-30T09:00"] });
    let source = self.promise("Look at the deployment", json!({ "rules": [hourly(None), clock] })).await;
    let mut value = weekdays_near(source, 24);
    if let Some(count) = count {
      value["rules"][0]["count"] = json!(count);
    }
    if !own.is_empty() {
      value["rules"].as_array_mut().unwrap().push(json!({ "at": own }));
    }
    let near = self.promise("Tell the team", value).await;
    self.told_by(&[moment(6, "09:00")]).await;
    (source, near)
  }

  /// The deployment of Thursday at ten, told and rung on Friday at 09:30: a day after that ring is Saturday, a day
  /// after the turn it gave is Friday at eleven.
  async fn thursday(&self) {
    self.told_at("thursday", moment(5, "10:00"), moment(6, "09:30")).await;
    self.told_by(&[moment(6, "09:30")]).await;
  }

  /// `except` taken out of the schedule of `promise`, its changes left.
  async fn freed(&self, promise: i64) {
    let promise = self.standing(promise).await;
    let mut value = serde_json::to_value(self.status(promise).await.schedule).unwrap();
    value["except"] = json!([]);
    self.scheduled(promise, value).await;
  }

  /// How often `text` had been posted once the waker passed at each of these moments.
  async fn times_by(&self, text: &str, moments: &[i64]) -> Vec<usize> {
    let mut times = Vec::new();
    for at in moments {
      self.pass(*at).await;
      times.push(self.times(text));
    }
    times
  }
}

#[tokio::test]
async fn a_promise_near_one_told_late_rings_beside_each_signal_that_rang_at_once() {
  for paused in [false, true] {
    let world = World::new().await;
    let (source, _) = world.beside_thursday(None, &[]).await;
    if paused {
      world.paused(source, moment(6, "12:00")).await;
    }
    world.told_at("ten", moment(5, "10:00"), moment(6, "09:30")).await;
    world.told_at("noon", moment(5, "12:00"), moment(6, "09:30")).await;
    if paused {
      world.changed(world.standing(source).await, ScheduleAction::Resume).await;
    }
    world.told_by(&[moment(6, "09:30")]).await;
    assert_eq!(world.times("Look at the deployment"), 2, "paused: {paused}");

    let clocks = ["10:59", "11:00", "12:59", "13:00"].map(|clock| moment(6, clock));
    assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 1, 1, 2], "paused: {paused}");
    assert_eq!(world.times_by("Tell the team", &[moment(10, "12:00")]).await, [2], "paused: {paused}");
  }
}

#[tokio::test]
async fn a_turn_except_drops_beside_a_late_ring_spends_no_count() {
  let world = World::new().await;
  world.beside_thursday(Some(1), &[]).await;
  world.thursday().await;
  let clocks = [moment(6, "10:59"), moment(6, "11:00"), moment(10, "12:00"), moment(31, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 1, 1, 1]);

  // A day after the turn of Friday at eleven is Saturday, and the one place is Tuesday's.
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &["2090-01-09T09:00"]).await;
  let mut last = weekdays_near(near, 24);
  last["rules"][0]["count"] = json!(1);
  world.promise("Write it down", last).await;
  world.thursday().await;
  let clocks = [moment(6, "11:00"), moment(9, "09:00"), moment(10, "08:59"), moment(10, "09:00")];
  assert_eq!(world.times_by("Write it down", &clocks).await, [0, 0, 0, 1]);
  assert_eq!(world.times_by("Write it down", &[moment(31, "12:00")]).await, [1]);
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_moved_by_hand_rings_once_though_except_is_lifted_after() {
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &[]).await;
  world.thursday().await;
  assert_eq!(world.next_at(near).await, Some(moment(6, "11:00")));
  world.turn_moved(near, moment(6, "11:00"), moment(6, "15:00")).await;
  let clocks = [moment(6, "11:00"), moment(6, "14:59"), moment(6, "15:00"), moment(6, "16:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 0, 1, 1]);

  // The turn beside the clock's own ring is Saturday's at nine, and the late one's, at half past, rang.
  world.freed(near).await;
  let clocks = [moment(7, "08:59"), moment(7, "09:00"), moment(7, "09:30"), moment(10, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [1, 2, 2, 2]);
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_moved_by_hand_rings_whatever_comes_between() {
  for between in ["another turn", "a pause", "no except"] {
    let world = World::new().await;
    let own: &[&str] = if between == "another turn" { &["2090-01-06T14:00"] } else { &[] };
    let (_, near) = world.beside_thursday(None, own).await;
    world.thursday().await;
    world.turn_moved(near, moment(6, "11:00"), moment(9, "10:00")).await;
    world.told_by(&[moment(6, "10:30")]).await;
    match between {
      "a pause" => world.paused(world.standing(near).await, moment(6, "12:00")).await,
      "no except" => world.freed(near).await,
      _ => {}
    }

    // The other turn between: its own on Friday, or Saturday's beside the clock's ring.
    let other = usize::from(between != "a pause");
    let clocks = [moment(6, "11:00"), moment(6, "12:01"), moment(6, "14:00"), moment(7, "09:00")];
    world.told_by(&clocks).await;
    let clocks = [moment(7, "09:30"), moment(9, "09:59"), moment(9, "10:00"), moment(12, "12:00")];
    assert_eq!(
      world.times_by("Tell the team", &clocks).await,
      [other, other, other + 1, other + 1],
      "{between}"
    );
  }
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_moved_once_it_rang_rings_again() {
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &[]).await;
  world.thursday().await;
  assert_eq!(world.times_by("Tell the team", &[moment(6, "11:00")]).await, [1]);
  world.turn_moved(near, moment(6, "11:00"), moment(9, "10:00")).await;
  let clocks = [moment(6, "12:00"), moment(9, "09:59"), moment(9, "10:00"), moment(12, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [1, 1, 2, 2]);
}

impl World {
  /// The schedule of `promise`, read as far as `at`, as `change` makes it.
  async fn rewritten(&self, promise: i64, at: i64, change: impl FnOnce(&mut Value)) {
    let promise = self.standing(promise).await;
    sqlx::query(
      "UPDATE schedules SET cursor = GREATEST(cursor, $1), read_at = GREATEST(read_at, $1) \
       WHERE lineage_id = (SELECT lineage_id FROM memories WHERE id = $2)",
    )
    .bind(at)
    .bind(promise)
    .execute(&self.served.store.pool)
    .await
    .unwrap();
    let mut value = serde_json::to_value(self.status(promise).await.schedule).unwrap();
    change(&mut value);
    self.scheduled(promise, value).await;
  }

  /// One more rule for `promise`, written at `at`, whose turn is on the twenty-first.
  async fn ruled(&self, promise: i64, at: i64) {
    let more = json!({ "at": ["2090-01-21T09:00"] });
    self
      .rewritten(promise, at, |value| value["rules"].as_array_mut().unwrap().push(more))
      .await;
  }
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_outlives_a_rule_added_to_its_promise() {
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &[]).await;
  world.thursday().await;
  world.turn_moved(near, moment(6, "11:00"), moment(9, "10:00")).await;
  world.pass(moment(6, "12:00")).await;
  world.ruled(near, moment(6, "12:00")).await;
  let clocks = [moment(9, "09:59"), moment(9, "10:00"), moment(12, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 1, 1]);

  // One that rang is not made up for by the turn counted from the ring, on Saturday at half past nine.
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &[]).await;
  world.thursday().await;
  world.pass(moment(6, "11:00")).await;
  world.ruled(near, moment(6, "12:00")).await;
  world.freed(near).await;
  let clocks = [moment(7, "08:59"), moment(7, "09:00"), moment(7, "09:30"), moment(10, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [1, 2, 2, 2]);
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_outlives_a_rule_added_to_the_other_promise() {
  for moved in [None, Some(moment(9, "10:00"))] {
    let world = World::new().await;
    let (source, near) = world.beside_thursday(None, &[]).await;
    world.thursday().await;
    if let Some(to) = moved {
      world.turn_moved(near, moment(6, "11:00"), to).await;
    }
    world.pass(moment(6, "10:30")).await;
    world.ruled(source, moment(6, "10:30")).await;

    let rings = moved.unwrap_or(moment(6, "11:00"));
    let clocks = [rings - MINUTE, rings, moment(12, "12:00")];
    assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 1, 1], "{moved:?}");
  }

  // One still to come takes no place of a `count`, as the other counts its rings anew: that of nine takes the first and
  // the one an hour after its new rule the second, their turns on Saturday, and that of Sunday's deployment the last.
  let world = World::new().await;
  let (source, near) = world.beside_thursday(Some(3), &[]).await;
  world.thursday().await;
  world.turn_moved(near, moment(6, "11:00"), moment(10, "10:00")).await;
  world.pass(moment(6, "10:30")).await;
  world.ruled(source, moment(6, "10:30")).await;
  world.pass(moment(6, "12:00")).await;
  world.told_at("sunday", moment(8, "09:00"), moment(8, "09:00")).await;
  let clocks = [moment(8, "10:00"), moment(9, "10:00"), moment(10, "10:00"), moment(12, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 1, 2, 2]);

  // One its `count` left out is not made up for.
  let world = World::new().await;
  let (source, _) = world.beside_thursday(Some(1), &["2090-01-20T09:00"]).await;
  world.thursday().await;
  world.told_at("noon", moment(5, "12:00"), moment(6, "09:40")).await;
  world.told_by(&[moment(6, "09:40"), moment(6, "11:00"), moment(6, "13:00")]).await;
  world.ruled(source, moment(7, "12:00")).await;
  let clocks = [moment(7, "12:00"), moment(7, "13:00"), moment(12, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [1, 1, 1]);
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_moved_past_the_days_its_signal_is_kept_rings() {
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &[]).await;
  world.thursday().await;
  world.turn_moved(near, moment(6, "11:00"), moment(17, "10:00")).await;
  world.pass(moment(13, "12:00")).await;
  world.let_go_of_signals().await;
  let clocks = [moment(17, "09:59"), moment(17, "10:00"), moment(20, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [0, 1, 1]);
}

#[tokio::test]
async fn a_late_ring_takes_one_place_of_a_count_whatever_turns_stand_beside_it() {
  // The clock's ring takes the first, its turn on Saturday, and the turn of Sunday's deployment the last.
  let at_once = [("ten", "10:00", "09:30"), ("noon", "12:00", "09:30"), ("two", "14:00", "09:30")];
  let of_one_moment = [("ten", "10:00", "09:30"), ("again", "10:00", "09:40"), ("last", "10:00", "09:50")];
  for (deployments, rings) in [(at_once, 3), (of_one_moment, 1)] {
    let world = World::new().await;
    world.beside_thursday(Some(3), &[]).await;
    for (id, happened, told) in deployments {
      world.told_at(id, moment(5, happened), moment(6, told)).await;
    }
    let clocks = ["09:30", "09:40", "09:50", "11:00", "13:00", "15:00"].map(|clock| moment(6, clock));
    world.told_by(&clocks).await;
    assert_eq!(world.times("Tell the team"), rings);

    world.told_at("sunday", moment(8, "09:00"), moment(8, "09:00")).await;
    let clocks = [moment(8, "10:00"), moment(9, "09:59"), moment(9, "10:00"), moment(12, "12:00")];
    let told = world.times_by("Tell the team", &clocks).await;
    assert_eq!(told, [rings, rings, rings + 1, rings + 1]);
  }
}

#[tokio::test]
async fn a_promise_near_a_counted_one_beside_a_late_ring_rings_only_when_that_one_did() {
  let world = World::new().await;
  let mut on = hourly(None);
  on["on"]["offset"] = json!({ "hours": 2 });
  let clock = json!({ "at": ["2090-01-06T09:00", "2090-01-30T09:00"] });
  let source = world.promise("Look at the deployment", json!({ "rules": [on, clock] })).await;
  let near = json!({ "near": { "of": { "memory": source }, "offset": { "hours": -1 } }, "count": 2 });
  let own = json!({ "at": ["2090-01-12T10:00"] });
  let near = world.promise("Tell the team", json!({ "rules": [near, own] })).await;
  let last = json!({ "near": { "of": { "memory": near }, "offset": { "minutes": 10 } } });
  world.promise("Write it down", json!({ "rules": [last] })).await;

  world.told_by(&[moment(6, "08:00"), moment(6, "08:10"), moment(6, "09:00")]).await;
  world.told_at("friday", moment(6, "08:00"), moment(6, "12:00")).await;
  world.told_by(&[moment(6, "12:00"), moment(6, "12:01")]).await;
  for day in [8, 10] {
    world.told_at(&day.to_string(), moment(day, "09:00"), moment(day, "09:00")).await;
    world.told_by(&[moment(day, "09:00"), moment(day, "11:00"), moment(day, "12:00")]).await;
  }
  assert_eq!([world.times("Tell the team"), world.times("Write it down")], [2, 2]);
  world.told_by(&[moment(12, "10:00"), moment(12, "10:10"), moment(12, "12:00")]).await;
  assert_eq!([world.times("Tell the team"), world.times("Write it down")], [3, 3]);
}

#[tokio::test]
async fn a_turn_beside_a_late_ring_moved_onto_a_turn_of_its_own_or_moved_twice_rings_once_each_time() {
  // Moved onto the promise's own turn, it rang there and the one counted from the ring stays silent.
  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &["2090-01-06T18:00"]).await;
  world.thursday().await;
  world.turn_moved(near, moment(6, "11:00"), moment(6, "18:00")).await;
  world.pass(moment(6, "18:00")).await;
  world.freed(near).await;
  let clocks = [moment(7, "08:59"), moment(7, "09:00"), moment(7, "09:30"), moment(10, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [1, 2, 2, 2]);

  let world = World::new().await;
  let (_, near) = world.beside_thursday(None, &[]).await;
  world.thursday().await;
  world.turn_moved(near, moment(6, "11:00"), moment(8, "15:00")).await;
  assert_eq!(world.times_by("Tell the team", &[moment(8, "14:59"), moment(8, "15:00")]).await, [0, 1]);
  world.turn_moved(near, moment(6, "11:00"), moment(9, "10:00")).await;
  let clocks = [moment(9, "09:59"), moment(9, "10:00"), moment(12, "12:00")];
  assert_eq!(world.times_by("Tell the team", &clocks).await, [1, 2, 2]);
}

#[tokio::test]
async fn a_turn_the_version_before_passed_over_beside_a_late_ring_rings_once_when_next_read() {
  let world = World::new().await;
  let source = world.deploying().await;
  let near = world.promise("Tell the team", weekdays_near(source, 1)).await;
  world.friday(&[]).await;
  let told = moment(6, "23:11");
  world.told_at("late", moment(6, "20:01"), told).await;
  world.served.store.ring(told).await.unwrap();
  world.passed_over_by_the_version_before(near).await;

  world.told_by(&[told, moment(6, "23:20")]).await;
  assert_eq!(world.times("Tell the team"), 1, "until something has it read");
  world.told_at("later", moment(6, "23:21"), moment(6, "23:21")).await;
  world
    .told_by(&[moment(6, "23:21"), moment(6, "23:22"), moment(9, "12:00"), moment(9, "12:01")])
    .await;
  assert_eq!(world.times("Tell the team"), 2);
}

#[tokio::test]
async fn a_turn_a_row_that_keeps_no_rings_told_beside_a_late_ring_is_told_no_more() {
  let world = World::new().await;
  let source = world.deploying().await;
  let near = world.promise("Tell the team", weekdays_near(source, 1)).await;
  world.friday(&FRIDAY).await;
  assert_eq!(world.times("Tell the team"), 2);
  sqlx::query("UPDATE schedules SET told = told #- '{0,rang}' #- '{0,beside}'")
    .execute(&world.served.store.pool)
    .await
    .unwrap();

  world.edited(source).await;
  world.edited(near).await;
  world
    .told_by(&[moment(6, "23:20"), moment(7, "00:12"), moment(9, "12:00"), moment(9, "12:01")])
    .await;
  assert_eq!(world.times("Tell the team"), 2);
}

#[tokio::test]
async fn a_rule_that_rings_once_rings_for_the_signal_whose_moved_turn_comes_first() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "offset": { "hours": 2 } });
  let on = json!({ "on": on, "start": "2020-01-01T00:00" });
  let own = json!({ "at": [wall(moment(9, "06:00")), wall(moment(30, "09:00"))] });
  let shifted = json!({ "rules": [on, own], "shift": "after", "country": "KR" });
  world.promise("Look at the deployment", shifted).await;
  world.read_back_to(moment(1, "09:00"), moment(7, "07:00")).await;
  world.signal("in time", "deployed", vec![], moment(7, "08:00"), None).await;
  world.read_back_to(moment(1, "09:00"), moment(8, "03:00") - 1).await;
  world.signal("late", "deployed", vec![], moment(6, "01:00"), None).await;

  // The late one waits for Monday at three, the other for ten; the promise's own turn comes in between.
  let clocks = ["02:59", "03:00", "06:00", "10:00"].map(|clock| moment(9, clock));
  assert_eq!(world.told_by(&clocks).await, [0, 1, 2, 2]);
}

#[tokio::test]
async fn a_pause_set_before_the_turn_of_a_signal_told_late_holds_it_back() {
  // The shift, the days after it, when it happened, the last reading before the telling and the one before the
  // pause, the pause's end and when it rings.
  let cases = [
    (
      "after",
      0,
      moment(7, "14:00"),
      moment(8, "10:00"),
      moment(9, "09:00"),
      (9, "18:00"),
      (9, "18:00"),
    ),
    (
      "before",
      2,
      moment(5, "08:00"),
      moment(5, "20:00"),
      moment(6, "07:00"),
      (6, "18:00"),
      (6, "18:00"),
    ),
    (
      "before",
      2,
      moment(5, "08:00"),
      moment(5, "20:00"),
      moment(6, "07:00"),
      (7, "12:00"),
      (9, "12:00"),
    ),
  ];
  for (shift, days, happened, read, set, ends, rung) in cases {
    for (each, late) in [(true, true), (false, true), (true, false), (false, false)] {
      let case = format!("{shift}, until {ends:?}, each: {each}, late: {late}");
      let world = World::new().await;
      let on = json!({ "event": "deployed", "each": each, "offset": { "days": days } });
      let on = json!({ "on": on, "start": "2020-01-01T00:00" });
      let own = json!({ "at": [wall(set), wall(moment(30, "09:00"))] });
      let shifted = json!({ "rules": [on, own], "shift": shift, "country": "KR" });
      let promise = world.promise("Look at the deployment", shifted).await;
      world.read_back_to(moment(1, "09:00"), if late { read } else { happened - 1 }).await;
      world.signal("seen", "deployed", vec![], happened, None).await;

      // A turn of its own is told, and the pause set right after it.
      assert_eq!(world.told_by(&[set]).await, [1], "{case}");
      world.paused(promise, moment(ends.0, ends.1)).await;
      let rung = moment(rung.0, rung.1);
      let told = 1 + usize::from(late);
      assert_eq!(
        world.told_by(&[rung - MINUTE, rung, moment(12, "23:00")]).await,
        [1, told, told],
        "{case}"
      );
    }
  }
}

#[tokio::test]
async fn a_signal_told_late_outlives_the_edits_made_before_its_turn() {
  for each in [true, false] {
    for endless in [false, true] {
      let case = format!("endless: {endless}, each: {each}");
      let world = World::new().await;
      let on = json!({ "event": "deployed", "each": each, "offset": { "hours": 8 } });
      let rules = json!([{ "on": on, "start": "2020-01-01T00:00" }, { "at": ["2090-01-01T09:00"] }]);
      let promise = world.promise("Look at the deployment", json!({ "rules": rules })).await;
      world.tell_late().await;
      let turn = world.next_at(promise).await.expect("a turn");
      world.changed_so(promise, ScheduleAction::Skip, Some(moment(2, "09:00")), None).await;

      let ends = hours_on(6);
      if endless {
        world.changed(promise, ScheduleAction::Pause).await;
        world.read_back_to(turn - 9 * HOUR, ends - 1).await;
        world.changed(promise, ScheduleAction::Resume).await;
      } else {
        world.paused(promise, ends).await;
        assert_eq!(world.told_by(&[turn, ends - 1]).await, [0, 0], "{case}");
      }
      assert_eq!(world.told_by(&[ends, ends + MINUTE, ends + DAY]).await, [1, 1, 1], "{case}");
    }
  }
}

#[tokio::test]
async fn a_pause_without_an_end_loses_no_signal_whose_offset_ends_after_the_resume() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "offset": { "hours": 8 } });
  let endless = json!({ "rules": [{ "on": on, "start": "2020-01-01T00:00" }], "paused": {} });
  let promise = world.promise("Look at the deployment", endless).await;
  world.tell_late().await;
  world.changed(promise, ScheduleAction::Resume).await;

  // Four hours ago, so four hours from now.
  let due = world.next_at(promise).await.expect("a turn");
  assert!((due - bmo_brain::store::now() - 4 * HOUR).abs() < MINUTE);
  assert_eq!(world.told_by(&[due - MINUTE, due, due + HOUR]).await, [0, 1, 1]);
}

#[tokio::test]
async fn a_signal_held_back_waits_out_a_telling_still_owed() {
  let world = World::new().await;
  let far = json!({ "at": ["2090-01-01T09:00"] });
  let promise = world.promise("Look at the deployment", json!({ "rules": [deployed(true), far] })).await;
  let now = bmo_brain::store::now();
  world.signal("first", "deployed", vec![], now + 1, None).await;
  world.served.store.ring(now + 1).await.unwrap();

  // The first is not told of yet as the pause is lifted, and as an edit comes after.
  world.paused(promise, hours_on(6)).await;
  world.signal("late", "deployed", vec![], now, None).await;
  world.changed(promise, ScheduleAction::Resume).await;
  world.changed_so(promise, ScheduleAction::Skip, Some(moment(2, "09:00")), None).await;

  let later = [2, 3, 4, 5].map(|minutes| now + minutes * MINUTE);
  world.pass(later[0]).await;
  assert_eq!(world.told_by(&later[1..]).await, [2, 2, 2]);
}

#[tokio::test]
async fn a_ring_as_the_pause_ends_leaves_the_signals_whose_turn_is_still_ahead() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "offset": { "hours": 8 } });
  let ends = hours_on(6);
  let rules = json!([{ "on": on, "start": "2020-01-01T00:00" }]);
  let promise = world.told_late(rules, ends).await;
  let now = bmo_brain::store::now();
  world.signal("ahead", "deployed", vec![], now - HOUR - MINUTE, None).await;
  assert_eq!(world.told_by(&[ends, ends + MINUTE]).await, [1, 1]);

  // Its turn, seven hours from now, then falls in a longer pause.
  let last = hours_on(9);
  world.paused(promise, last).await;
  assert_eq!(world.told_by(&[last - MINUTE, last, last + MINUTE]).await, [1, 2, 2]);
}

#[tokio::test]
async fn a_pause_owes_nothing_for_a_signal_told_in_time_or_a_rule_that_rang() {
  let ends = hours_on(6);
  let after = [ends, ends + MINUTE];
  for each in [true, false] {
    let world = World::new().await;
    let paused = json!({ "rules": [deployed(each)], "paused": { "until": wall(ends) } });
    let promise = world.promise("Look at the deployment", paused).await;
    let now = bmo_brain::store::now();
    world.read_back_to(now - 5 * HOUR, now - HOUR).await;
    world.signal("in time", "deployed", vec![], now - HOUR / 2, None).await;
    world.changed_so(promise, ScheduleAction::Skip, Some(moment(2, "09:00")), None).await;
    assert_eq!(world.told_by(&after).await, [0, 0], "each: {each}");

    // One told late in a pause with no end is let go of as the promise is resumed.
    let world = World::new().await;
    let endless = json!({ "rules": [deployed(each)], "paused": {} });
    let promise = world.promise("Look at the deployment", endless).await;
    world.tell_late().await;
    world.changed(promise, ScheduleAction::Resume).await;
    assert_eq!(world.told_by(&after).await, [0, 0], "endless, each: {each}");
  }

  let world = World::new().await;
  let far = json!({ "at": ["2090-01-01T09:00"] });
  let promise = world
    .promise("Look at the deployment", json!({ "rules": [deployed(false), far] }))
    .await;
  let now = bmo_brain::store::now();
  world.signal("first", "deployed", vec![], now + 1, None).await;
  world.pass(now + 1).await;
  world.paused(promise, ends).await;
  world.signal("late", "deployed", vec![], now, None).await;
  world.changed(promise, ScheduleAction::Resume).await;
  assert_eq!(world.told_by(&after).await, [1, 1]);
}

#[tokio::test]
async fn a_rule_that_rings_once_spent_in_a_pause_owes_nothing_for_a_signal_told_late_after_it() {
  for by in [None, Some("2090-01-01T11:00")] {
    let world = World::new().await;
    let on = json!({ "on": { "event": "deployed", "by": by }, "start": "2020-01-01T00:00" });
    let paused = json!({ "rules": [on], "paused": { "until": "2090-01-01T12:00" } });
    world.promise("Look at the deployment", paused).await;
    world.read_back_to(moment(1, "07:00"), moment(1, "08:00")).await;
    if by.is_none() {
      world.signal("in time", "deployed", vec![], moment(1, "09:00"), None).await;
    }

    world.read_back_to(moment(1, "07:00"), moment(1, "14:00")).await;
    world.signal("late", "deployed", vec![], moment(1, "13:00"), None).await;
    let after = [moment(1, "14:01"), moment(2, "14:00")];
    assert_eq!(world.told_by(&after).await, [0, 0], "by {by:?}");
  }
}

#[tokio::test]
async fn a_signal_one_rule_holds_back_is_owed_by_no_other_that_was_spent() {
  let world = World::new().await;
  let on = |each: bool, hours: i64| {
    let on = json!({ "event": "deployed", "each": each, "offset": { "hours": hours } });
    json!({ "on": on, "start": "2020-01-01T00:00" })
  };
  let paused = json!({ "rules": [on(true, 72), on(false, 0)], "paused": { "until": "2090-01-02T12:00" } });
  world.promise("Look at the deployment", paused).await;
  world.read_back_to(moment(1, "07:00"), moment(1, "08:00")).await;
  world.signal("in time", "deployed", vec![], moment(1, "09:00"), None).await;
  world.read_back_to(moment(1, "07:00"), moment(3, "14:00")).await;
  world.signal("late", "deployed", vec![], moment(3, "13:00"), None).await;

  // The first rule tells of each three days on; the second let its one turn go by in the pause.
  let moments = [moment(3, "14:01"), moment(4, "09:00"), moment(6, "13:00"), moment(9, "13:00")];
  assert_eq!(world.told_by(&moments).await, [0, 1, 2, 2]);
}

#[tokio::test]
async fn a_turn_an_unless_passed_over_is_not_owed_after_an_edit() {
  let world = World::new().await;
  let ended = hours_on(0) - 30 * MINUTE;
  let watched = json!({ "rules": [deployed(true)], "unless": [{ "event": "called" }], "paused": { "until": wall(ended) } });
  let promise = world.promise("Look at the deployment", watched).await;
  let now = bmo_brain::store::now();
  world.read_back_to(now - 5 * HOUR, now - 2 * HOUR).await;
  world.signal("late", "deployed", vec![], now - 3 * HOUR, None).await;
  sqlx::query("UPDATE schedule_signals SET heard_at = $1")
    .bind(now - HOUR)
    .execute(&world.served.store.pool)
    .await
    .unwrap();
  world.signal("call", "called", vec![], ended, None).await;
  assert_eq!(world.status(promise).await.standing, RunStanding::Waiting);

  world.changed(promise, ScheduleAction::Resume).await;
  assert_eq!(world.told_by(&[bmo_brain::store::now() + MINUTE]).await, [0]);
}

#[tokio::test]
async fn a_signal_held_back_is_kept_until_it_rings() {
  let world = World::new().await;
  let ends = hours_on(6);
  world.told_late(json!([deployed(true)]), ends).await;
  let cut = ends + 30 * DAY;

  world.served.store.prune_signals(cut).await.unwrap();
  assert_eq!(world.signals_kept().await, ["late"]);
  assert_eq!(world.told_by(&[ends]).await, [1]);
  world.served.store.prune_signals(cut).await.unwrap();
  assert!(world.signals_kept().await.is_empty());
}

#[tokio::test]
async fn a_brain_file_carries_no_signal_held_back() {
  let world = World::new().await;
  let client = &world.served.client;
  let ends = hours_on(6);
  world.told_late(json!([deployed(true)]), ends).await;
  let file = client.export(world.brain, &Default::default()).await.unwrap();

  // The file read back into its own brain changes nothing of the promise there; another brain owes nothing.
  client.inject(world.brain, file.clone()).await.unwrap();
  let copy = brain_for(client, "agent-b").await;
  client.inject(copy, file).await.unwrap();
  assert_eq!(client.schedules(copy, &Default::default()).await.unwrap().items.len(), 1);
  assert_eq!(world.told_by(&[ends, ends + MINUTE]).await, [1, 1]);
  assert_eq!(world.receiver.asked()[0]["agentName"], "agent-a");
}

#[tokio::test]
async fn a_promise_approved_or_restored_in_its_pause_owes_no_signal_from_before() {
  for stopped in [MemoryStatus::Pending, MemoryStatus::Invalidated] {
    let world = World::new().await;
    let ends = hours_on(6);
    let paused = json!({ "rules": [deployed(true)], "paused": { "until": wall(ends) } });
    let promise = world.written("rule", "Look at the deployment", paused).await;
    world.tell_late().await;

    world.moved(promise, stopped).await;
    world.served.store.prune_signals(ends).await.unwrap();
    assert!(world.signals_kept().await.is_empty());
    let now = bmo_brain::store::now();
    world.signal("meanwhile", "deployed", vec![], now - 4 * HOUR, None).await;
    if stopped == MemoryStatus::Pending {
      world.moved(promise, MemoryStatus::Active).await;
    } else {
      let restoration = Restoration {
        actor_name: "writer-a".to_owned(),
        ..Restoration::default()
      };
      console(&world.served).memory_restore(world.brain, promise, &restoration).await.unwrap();
    }
    assert_eq!(world.told_by(&[ends, ends + MINUTE]).await, [0, 0], "{stopped:?}");
  }
}

/// A turn `except` drops never rings, so a rule that rings once goes on to the next signal.
#[tokio::test]
async fn a_turn_except_drops_costs_no_other_signal_its_ring() {
  // What the schedule holds, the days and hours after a signal, the signal told in time, the last reading before the
  // late one and its telling, the moment that one happened, and when the one whose turn stands rings.
  let monday = json!({ "except": [{ "weekdays": ["monday"] }], "shift": "after", "country": "KR" });
  let mut paused = monday.clone();
  paused["paused"] = json!({ "until": "2090-01-09T09:00" });
  let saturday = json!({ "except": [{ "weekdays": ["saturday"] }] });
  let cases = [
    (
      monday,
      (3, 2),
      moment(6, "07:00"),
      moment(6, "18:00"),
      moment(4, "16:00"),
      moment(9, "18:00"),
    ),
    (
      paused,
      (1, 5),
      moment(7, "06:00"),
      moment(8, "23:00"),
      moment(6, "03:00"),
      moment(9, "11:00"),
    ),
    (
      saturday,
      (2, 0),
      moment(6, "11:00"),
      moment(7, "10:00"),
      moment(4, "08:00"),
      moment(8, "11:00"),
    ),
  ];
  for (mut value, (days, hours), in_time, told, happened, rung) in cases {
    let world = World::new().await;
    let on = json!({ "event": "deployed", "offset": { "days": days, "hours": hours } });
    value["rules"] =
      json!([{ "on": on, "start": "2020-01-01T00:00" }, once("2090-01-30T09:00")["rules"][0]]);
    world.promise("Look at the deployment", value).await;
    world.read_back_to(moment(1, "09:00"), in_time - 1).await;
    world.signal("in time", "deployed", vec![], in_time, None).await;
    world.read_back_to(moment(1, "09:00"), told - 1).await;
    world.signal("late", "deployed", vec![], happened, None).await;

    let moments = [rung - MINUTE, rung, rung + 3 * DAY];
    assert_eq!(world.told_by(&moments).await, [0, 1, 1], "{days} days");
  }
}

/// Nor does one told late on a day of `except`, where only the ring of another told late took the reading past its turn
/// of the day before. The fifth is a Thursday.
#[tokio::test]
async fn a_signal_told_late_on_a_day_of_except_rings_where_another_told_late_overtook_it() {
  for count in [None, Some(3)] {
    let world = World::new().await;
    let mut on = json!({ "on": { "event": "deployed", "each": true, "offset": { "hours": 1 } },
      "start": "2020-01-01T00:00" });
    if let Some(count) = count {
      on["count"] = json!(count);
    }
    let schedule = json!({ "rules": [on, { "at": ["2090-01-05T20:11"] }, once("2090-01-30T09:00")["rules"][0]],
        "except": [{ "weekdays": ["friday"] }] });
    world.promise("Look at the deployment", schedule).await;
    world.pass(moment(5, "20:11")).await;
    world.told_at("first", moment(5, "20:01"), moment(5, "23:11")).await;
    assert_eq!(world.told_by(&[moment(5, "23:11")]).await, [2], "count: {count:?}");
    world.told_at("second", moment(5, "22:31"), moment(6, "00:01")).await;

    let moments = [moment(6, "00:01"), moment(8, "09:00")];
    assert_eq!(world.told_by(&moments).await, [3, 3], "count: {count:?}");
  }
}

/// A promise that rings 26 hours after each deployment and never on a Saturday, with a clock's turn on Wednesday the
/// fourth at 19:11 and `more` in its schedule; that turn rang.
async fn a_day_and_two_hours_after(world: &World, count: Option<u32>, more: &Value) -> i64 {
  let mut on = json!({ "on": { "event": "deployed", "each": true, "offset": { "hours": 26 } },
    "start": "2020-01-01T00:00" });
  if let Some(count) = count {
    on["count"] = json!(count);
  }
  let mut value = json!({ "rules": [on, { "at": ["2090-01-04T19:11"] }, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "weekdays": ["saturday"] }], "country": "KR" });
  for (key, more) in more.as_object().unwrap() {
    value[key] = more.clone();
  }
  let promise = world.promise("Look at the deployment", value).await;
  assert_eq!(world.told_by(&[moment(4, "19:11")]).await, [1]);
  promise
}

/// The deployment of Wednesday told on Thursday, which rings that day at 17:30.
async fn wednesday(world: &World) {
  world.told_at("wednesday", moment(4, "15:30"), moment(5, "11:30")).await;
  assert_eq!(world.told_by(&[moment(5, "17:29"), moment(5, "17:30")]).await, [1, 2]);
}

#[tokio::test]
async fn a_signal_whose_own_turn_is_on_a_day_of_except_rings_after_its_telling_where_a_late_ring_came_sooner()
 {
  // What the schedule holds more, whether it is edited or paused until Tuesday noon, and when the deployment of Friday
  // rings, whose own turn is on Saturday at 14:30.
  let cases = [
    (json!({}), None, moment(8, "10:30")),
    (json!({ "shift": "after" }), None, moment(9, "10:30")),
    (json!({}), Some(false), moment(8, "10:30")),
    (json!({}), Some(true), moment(10, "12:00")),
    (json!({ "shift": "after" }), Some(true), moment(10, "12:00")),
  ];
  for (more, change, rings) in cases {
    let case = format!("{more}, {change:?}");
    let world = World::new().await;
    let promise = a_day_and_two_hours_after(&world, None, &more).await;
    wednesday(&world).await;
    world.told_at("friday", moment(6, "12:30"), moment(7, "08:30")).await;
    match change {
      None => {}
      Some(false) => world.edited(promise).await,
      Some(true) => world.paused(promise, moment(10, "12:00")).await,
    }

    let clocks = [moment(7, "14:30"), rings - MINUTE, rings, moment(13, "09:00")];
    assert_eq!(world.told_by(&clocks).await, [2, 2, 3, 3], "{case}");
    world.edited(world.standing(promise).await).await;
    assert_eq!(world.told_by(&[moment(16, "09:00")]).await, [3], "{case}, edited");
  }
}

#[tokio::test]
async fn a_signal_whose_own_turn_is_on_a_day_of_except_is_silent_alone_and_rings_where_all_wait_their_whole_offset()
 {
  let world = World::new().await;
  a_day_and_two_hours_after(&world, None, &json!({})).await;
  world.told_at("friday", moment(6, "12:30"), moment(7, "08:30")).await;
  let clocks = [moment(7, "14:30"), moment(8, "10:30"), moment(10, "12:00")];
  assert_eq!(world.told_by(&clocks).await, [1, 1, 1]);

  // With a count or an `unless` the deployment of Wednesday rings on Friday at 13:30, after the next one happened.
  for (count, more) in [(Some(9), json!({})), (None, json!({ "unless": [{ "event": "withdrawn" }] }))] {
    let world = World::new().await;
    a_day_and_two_hours_after(&world, count, &more).await;
    world.told_at("wednesday", moment(4, "15:30"), moment(5, "11:30")).await;
    assert_eq!(
      world.told_by(&[moment(6, "13:29"), moment(6, "13:30")]).await,
      [1, 2],
      "{count:?}, {more}"
    );
    world.told_at("friday", moment(6, "12:30"), moment(7, "08:30")).await;
    assert_eq!(world.told_by(&clocks).await, [2, 3, 3], "{count:?}, {more}");
  }
}

#[tokio::test]
async fn a_signal_whose_own_turn_is_on_a_day_of_except_is_silent_where_it_is_told_past_the_end_of_its_rule()
{
  // Told on Saturday at 08:30.
  for (until, rung) in [("2090-01-07T00:00", 2), ("2090-01-07T12:00", 3)] {
    let world = World::new().await;
    let on = json!({ "on": { "event": "deployed", "each": true, "offset": { "hours": 26 } },
      "start": "2020-01-01T00:00", "until": until });
    let rules = json!([on, { "at": ["2090-01-04T19:11", "2090-01-30T09:00"] }]);
    a_day_and_two_hours_after(&world, None, &json!({ "rules": rules })).await;
    wednesday(&world).await;
    world.told_at("friday", moment(6, "12:30"), moment(7, "08:30")).await;
    let clocks = [moment(7, "14:30"), moment(8, "10:29"), moment(8, "10:30"), moment(13, "09:00")];
    assert_eq!(world.told_by(&clocks).await, [2, 2, rung, rung], "{until}");
  }
}

/// Nor where one told in time rang between the two.
#[tokio::test]
async fn a_signal_told_late_on_a_day_of_except_rings_though_one_told_in_time_rang_since_the_other() {
  let world = World::new().await;
  let on = json!({ "on": { "event": "deployed", "each": true, "offset": { "hours": 5 } },
    "start": "2020-01-01T00:00" });
  let schedule = json!({ "rules": [on, { "at": ["2090-01-05T00:11"] }, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "weekdays": ["friday"] }] });
  world.promise("Look at the deployment", schedule).await;
  world.pass(moment(5, "00:11")).await;

  // When each happened, was told and rings: the first and the third in time, the others late.
  let signals = [
    (moment(5, "03:10"), moment(5, "06:10"), moment(5, "08:10")),
    (moment(5, "07:30"), moment(5, "12:30"), moment(5, "12:30")),
    (moment(5, "16:30"), moment(5, "19:30"), moment(5, "21:30")),
    (moment(5, "18:20"), moment(6, "03:20"), moment(6, "03:20")),
  ];
  for (place, (happened, told, rings)) in signals.into_iter().enumerate() {
    world.told_at(&format!("signal {place}"), happened, told).await;
    assert_eq!(world.told_by(&[rings]).await, [place + 2], "signal {place}");
  }
  assert_eq!(world.told_by(&[moment(8, "09:00")]).await, [5]);
}

/// Nor does a change of the promise lose the one overtaken while it is held back, though the reading has gone on past
/// the ring that overtook it and its rule counts.
#[tokio::test]
async fn a_signal_another_told_late_overtook_outlives_the_edits_made_before_its_turn() {
  let shifted = json!({ "shift": "after" });
  let paused = json!({ "paused": { "until": "2090-01-07T18:00" } });
  let evening = moment(7, "18:00");
  // Rules written anew count from the noon they were written after.
  let cases = [
    (&shifted, "skipped", moment(9, "00:01")),
    (&shifted, "worded", moment(9, "00:01")),
    (&shifted, "paused", moment(9, "18:00")),
    (&shifted, "paused and resumed", moment(9, "00:01")),
    (&shifted, "its own day excluded", moment(9, "00:01")),
    (&shifted, "ruled anew", moment(9, "13:30") + 1),
    (&shifted, "its rule moved", moment(9, "13:00") + 1),
    (&paused, "skipped", evening),
    (&paused, "worded", evening),
    (&paused, "its own day excluded", evening),
    (&paused, "ruled anew", evening),
    (&paused, "its rule moved", evening),
  ];
  for count in [None, Some(3)] {
    for (more, edit, rung) in &cases {
      let world = World::new().await;
      let (promise, mut value) = world.overtaken(count, more).await;
      match *edit {
        "skipped" => world.edited(promise).await,
        "worded" => {
          let version = MemoryVersion {
            actor_name: "writer-a".to_owned(),
            text: Some("Look at the last deployment".to_owned()),
            ..MemoryVersion::default()
          };
          world.served.client.memory_version(world.brain, promise, &version).await.unwrap();
        }
        "paused" => world.paused(promise, evening).await,
        "paused and resumed" => {
          world.paused(promise, evening).await;
          world.changed(promise, ScheduleAction::Resume).await;
        }
        "its own day excluded" => {
          value["except"] = json!([{ "weekdays": ["friday", "saturday"] }]);
          world.scheduled(promise, value).await;
        }
        "ruled anew" => {
          value["rules"][0]["on"]["offset"] = json!({ "minutes": 90 });
          world.scheduled(promise, value).await;
        }
        "its rule moved" => {
          value["rules"].as_array_mut().unwrap().rotate_left(1);
          world.scheduled(promise, value).await;
        }
        _ => unreachable!("{edit}"),
      }

      let moments = [rung - MINUTE, *rung, moment(20, "09:00")];
      assert_eq!(world.told_by(&moments).await, [2, 3, 3], "{edit}, {more}, count: {count:?}");
    }
  }
}

/// Nor where the `until` of its rule passed before the edit: one that happened within it rings, and one it is moved to
/// before is let go of.
#[tokio::test]
async fn a_signal_held_back_outlives_the_end_of_its_rule() {
  let shifted = json!({ "shift": "after" });
  let paused = json!({ "paused": { "until": "2090-01-07T18:00" } });
  // Rules written anew count from the noon they were written after.
  let anew = moment(9, "13:00") + 1;
  let evening = moment(7, "18:00");
  let cases = [
    (&shifted, "skipped", Some(moment(9, "00:01"))),
    (&shifted, "a rule added", Some(anew)),
    (&shifted, "the clock's turn moved", Some(anew)),
    (&shifted, "ended after it happened", Some(anew)),
    (&shifted, "ended before it happened", None),
    (&paused, "skipped", Some(evening)),
    (&paused, "a rule added", Some(evening)),
    (&paused, "the clock's turn moved", Some(evening)),
    (&paused, "ended before it happened", None),
  ];
  for count in [None, Some(3)] {
    for (more, edit, rung) in &cases {
      let world = World::new().await;
      let mut on = hourly(count);
      on["until"] = json!("2090-01-07T06:00");
      let (promise, mut value) = world.followed_by(on, more, moment(7, "00:01")).await;
      world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
      let rules = value["rules"].as_array_mut().unwrap();
      match *edit {
        "a rule added" => {
          rules.push(json!({ "on": { "event": "merged" }, "start": "2020-01-01T00:00" }));
        }
        "the clock's turn moved" => rules[2] = once("2090-01-30T10:00")["rules"][0].clone(),
        "ended after it happened" => rules[0]["until"] = json!("2090-01-06T22:45"),
        "ended before it happened" => rules[0]["until"] = json!("2090-01-06T22:30"),
        _ => {}
      }
      if *edit == "skipped" {
        world.edited(promise).await;
      } else {
        world.scheduled(promise, value).await;
      }

      let told = 2 + usize::from(rung.is_some());
      let rung = rung.unwrap_or(anew);
      let moments = [rung - MINUTE, rung, moment(20, "09:00")];
      assert_eq!(world.told_by(&moments).await, [2, told, told], "{edit}, {more}, count: {count:?}");
    }
  }
}

/// Nor does one it is waited for beside, whose moment is held against that end or deadline as its own is.
#[tokio::test]
async fn a_signal_held_back_outlives_the_end_of_its_rule_beside_the_one_waited_for_with_it() {
  let anew = moment(9, "12:00") + 1;
  for ends in ["until", "by", "neither"] {
    for partner in ["22:00", "22:50"] {
      let world = World::new().await;
      let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }] });
      let mut on = json!({ "on": both, "start": "2020-01-01T00:00" });
      match ends {
        "until" => on["until"] = json!("2090-01-07T06:00"),
        "by" => on["on"]["by"] = json!("2090-01-07T06:00"),
        _ => {}
      }
      let mut value = json!({ "rules": [on, { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
        { "at": ["2090-01-06T20:11"] }, once("2090-01-30T09:00")["rules"][0]], "except": [{ "weekdays": ["saturday"] }],
        "shift": "after", "country": "KR" });
      let promise = world.promise("Look at both", value.clone()).await;
      world.pass(moment(6, "20:11")).await;
      world.told_of("merged", "partner", moment(6, partner), moment(6, partner)).await;
      world.told_of("job-ended", "overtakes", moment(6, "18:00"), moment(6, "23:30")).await;
      assert_eq!(world.told_by(&[moment(6, "23:30")]).await, [2]);
      world.told_at("late", moment(6, "22:30"), moment(7, "00:01")).await;
      world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
      let other = json!({ "on": { "event": "approved" }, "start": "2020-01-01T00:00" });
      value["rules"].as_array_mut().unwrap().push(other);
      world.scheduled(promise, value).await;

      let moments = [anew - MINUTE, anew, moment(20, "09:00")];
      assert_eq!(world.told_by(&moments).await, [2, 3, 3], "{ends}, the partner's of {partner}");
    }
  }
}

/// But one told past that `until` completes those waited for with a signal held back only once a later reading is past
/// its telling, as an edit leaves it, and then where it happened by that end.
#[tokio::test]
async fn a_signal_told_past_the_end_of_its_rule_completes_one_held_back_once_read_past() {
  for (told, edited, rings) in [("05:00", false, 3), ("08:00", false, 2), ("08:00", true, 3)] {
    let world = World::new().await;
    let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }] });
    let value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00", "until": "2090-01-07T06:00" },
      { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
      { "at": ["2090-01-06T20:11"] }, once("2090-01-30T09:00")["rules"][0]], "except": [{ "weekdays": ["saturday"] }],
      "shift": "after", "country": "KR" });
    let promise = world.promise("Look at both", value).await;
    world.pass(moment(6, "20:11")).await;
    world.told_of("job-ended", "overtakes", moment(6, "18:00"), moment(6, "23:30")).await;
    assert_eq!(world.told_by(&[moment(6, "23:30")]).await, [2]);
    world.told_at("late", moment(6, "22:30"), moment(7, "00:01")).await;
    world.told_of("merged", "partner", moment(6, "22:00"), moment(7, told)).await;
    if edited {
      world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
      world.edited(promise).await;
    }

    assert_eq!(world.told_by(&[moment(20, "09:00")]).await, [rings], "told at {told}, edited: {edited}");
  }
}

/// Nor where the `by` of its rule passed before the edit: one that happened in time for it leaves no deadline to ring in
/// its place, on a day of `except` or moved to the Monday.
#[tokio::test]
async fn a_signal_held_back_outlives_the_deadline_of_its_rule() {
  for count in [None, Some(1)] {
    for day in [7, 8] {
      for edited in [false, true] {
        let world = World::new().await;
        let mut on = hourly(count);
        on["on"]["each"] = json!(count.is_some());
        on["on"]["by"] = json!(format!("2090-01-0{day}T06:00"));
        let mut value = json!({ "rules": [on, { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
          { "at": ["2090-01-06T20:11"] }, once("2090-01-30T09:00")["rules"][0]], "except": [{ "weekdays": ["saturday"] }], "shift": "after", "country": "KR" });
        let promise = world.promise("Look at the deployment", value.clone()).await;
        world.pass(moment(6, "20:11")).await;
        world.told_of("job-ended", "overtakes", moment(6, "18:00"), moment(6, "23:11")).await;
        assert_eq!(world.told_by(&[moment(6, "23:11")]).await, [2]);
        world.told_at("overtaken", moment(6, "22:31"), moment(7, "00:01")).await;
        world.read_back_to(moment(1, "00:00"), moment(day, "12:00")).await;
        if edited {
          let merged = json!({ "on": { "event": "merged" }, "start": "2020-01-01T00:00" });
          value["rules"].as_array_mut().unwrap().push(merged);
          world.scheduled(promise, value).await;
        }

        let rung = if edited { moment(9, "13:00") + 1 } else { moment(9, "00:01") };
        let told = world.told_by(&[rung - MINUTE, rung, moment(20, "09:00")]).await;
        // An edit made on a day `except` leaves may ring the signal that overtook it again.
        let before = if edited && day == 8 { 3 } else { 2 };
        let rings = [before, before + 1, before + 1];
        assert_eq!(told, rings, "by the {day}th, count: {count:?}, edited: {edited}");
      }
    }
  }
}

/// Nor, past that `by`, where the turn an edit gives it and the one waited for with it is on a day `except` drops.
#[tokio::test]
async fn a_signal_held_back_rings_with_its_partner_past_the_deadline_though_the_edit_is_on_a_day_of_except()
{
  let world = World::new().await;
  let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }], "offset": { "hours": 1 }, "by": "2090-01-08T09:46" });
  let mut value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00" },
    { "at": ["2090-01-04T22:40"] }, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "dates": ["2090-01-08"] }], "shift": "after", "country": "KR" });
  let promise = world.promise("Look at both", value.clone()).await;
  assert_eq!(world.told_by(&[moment(4, "22:40")]).await, [1]);
  world.told_at("late", moment(4, "21:13"), moment(7, "20:08")).await;
  world.signal("partner", "merged", vec![], moment(5, "05:28"), None).await;
  world.read_back_to(moment(1, "00:00"), moment(8, "21:00")).await;
  let other = json!({ "on": { "event": "approved" }, "start": "2020-01-01T00:00" });
  value["rules"].as_array_mut().unwrap().push(other);
  world.scheduled(promise, value).await;

  assert_eq!(world.told_by(&[moment(20, "09:00")]).await, [2]);
}

/// Nor one told before its own turn, which a pause or a telling still owed let go by unrung.
#[tokio::test]
async fn a_signal_told_before_its_own_turn_outlives_the_edits_made_once_that_went_by() {
  let noon = moment(7, "12:00");
  for count in [None, Some(3)] {
    for edit in ["skipped", "its own day excluded", "resumed"] {
      let world = World::new().await;
      let shifted = json!({ "shift": "after" });
      let (promise, mut value) = world.followed(count, &shifted, moment(6, "23:15")).await;
      if edit == "resumed" {
        world.changed(promise, ScheduleAction::Pause).await;
      }
      world.read_back_to(moment(1, "00:00"), noon).await;
      match edit {
        "skipped" => world.edited(promise).await,
        "resumed" => world.changed(promise, ScheduleAction::Resume).await,
        _ => {
          value["except"] = json!([{ "weekdays": ["friday", "saturday"] }]);
          world.scheduled(promise, value).await;
        }
      }

      let monday = moment(9, "12:00");
      let moments = [monday, monday + 1, moment(20, "09:00")];
      assert_eq!(world.told_by(&moments).await, [2, 3, 3], "{edit}, count: {count:?}");
    }
  }
}

/// Nor signals waited for together, where the last of their own turns stood on a day `except` leaves and that of the
/// one told late on a day it does not.
#[tokio::test]
async fn signals_waited_for_together_ring_though_the_turn_of_one_told_late_is_on_a_day_of_except() {
  for edit in [None, Some("skipped"), Some("the last's day excluded")] {
    let world = World::new().await;
    let start = "2020-01-01T00:00";
    let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }] });
    let mut value = json!({ "rules": [{ "on": both, "start": start },
        { "on": { "event": "job-ended", "each": true }, "start": start },
        { "at": ["2090-01-04T20:11"] }, once("2090-01-30T09:00")["rules"][0]],
      "except": [{ "weekdays": ["thursday", "saturday"] }], "shift": "after", "country": "KR" });
    let promise = world.promise("Look at the deployment", value.clone()).await;
    world.pass(moment(4, "20:11")).await;
    world.told_of("merged", "in time", moment(6, "22:00"), moment(6, "22:00")).await;
    world.told_of("job-ended", "overtakes", moment(4, "18:00"), moment(6, "23:30")).await;
    assert_eq!(world.told_by(&[moment(6, "23:30")]).await, [2]);
    world.told_at("late", moment(5, "10:00"), moment(7, "00:01")).await;

    if let Some(edit) = edit {
      world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
      if edit == "skipped" {
        world.edited(promise).await;
      } else {
        value["except"] = json!([{ "weekdays": ["thursday", "friday", "saturday"] }]);
        world.scheduled(promise, value).await;
      }
    }
    let moments = [moment(9, "00:00"), moment(9, "00:01"), moment(20, "09:00")];
    assert_eq!(world.told_by(&moments).await, [2, 3, 3], "{edit:?}");
  }
}

/// One held back beside another whose own turn, the last of the two, is on a day of `except` rings only where an edit
/// comes once that day is over: it stays held back until then.
#[tokio::test]
async fn a_signal_held_back_beside_one_whose_turn_is_on_a_day_of_except_rings_by_an_edit_after_that_day() {
  for edited in [false, true] {
    let world = World::new().await;
    let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }], "offset": { "hours": 1 } });
    let value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00", "count": 1 },
        { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
        { "at": ["2090-01-06T20:09"] }, once("2090-01-30T09:00")["rules"][0]],
      "except": [{ "dates": ["2090-01-07"] }], "shift": "after", "country": "KR" });
    let promise = world.promise("Look at the deployment", value).await;
    world.pass(moment(6, "20:09")).await;
    world.told_of("job-ended", "overtakes", moment(6, "19:14"), moment(6, "22:56")).await;
    assert_eq!(world.told_by(&[moment(6, "22:56")]).await, [2]);
    world.told_of("merged", "in time", moment(7, "05:27"), moment(7, "05:27")).await;
    world.told_at("late", moment(6, "20:05"), moment(7, "21:34")).await;
    if edited {
      world.read_back_to(moment(1, "00:00"), moment(8, "11:24")).await;
      world.edited(promise).await;
    }

    let told = 2 + usize::from(edited);
    let moments = [moment(8, "23:59"), moment(9, "21:34"), moment(20, "09:00")];
    assert_eq!(world.told_by(&moments).await, [2, told, told], "edited: {edited}");
  }
}

/// Nor does a partner whose own turn is on a day of `except` lose the one held back, whichever was told first: it rings
/// beside the next.
#[tokio::test]
async fn a_signal_held_back_outlives_a_partner_whose_turn_is_on_a_day_of_except() {
  for excluded in [None, Some("before"), Some("after")] {
    let world = World::new().await;
    let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }] });
    let value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00" },
        { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
        { "at": ["2090-01-06T20:11"] }, once("2090-01-30T09:00")["rules"][0]],
      "except": [{ "dates": ["2090-01-07", "2090-01-08"] }], "shift": "after", "country": "KR" });
    let promise = world.promise("Look at the deployment", value).await;
    world.pass(moment(6, "20:11")).await;
    world.told_of("job-ended", "overtakes", moment(6, "18:00"), moment(6, "23:30")).await;
    assert_eq!(world.told_by(&[moment(6, "23:30")]).await, [2]);
    if excluded == Some("before") {
      world.told_of("merged", "excluded", moment(7, "00:00"), moment(7, "00:00")).await;
    }
    world.told_at("late", moment(6, "22:00"), moment(7, "00:01")).await;
    world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
    world.edited(promise).await;
    if excluded == Some("after") {
      world.told_of("merged", "excluded", moment(7, "11:00"), moment(7, "15:00")).await;
      assert_eq!(world.told_by(&[moment(7, "23:59")]).await, [2]);
    }

    world.told_of("merged", "allowed", moment(6, "10:00"), moment(8, "00:01")).await;
    world.read_back_to(moment(1, "00:00"), moment(8, "12:00")).await;
    world.edited(promise).await;
    let moments = [moment(8, "23:59"), moment(9, "12:01"), moment(20, "09:00")];
    assert_eq!(world.told_by(&moments).await, [2, 3, 3], "excluded: {excluded:?}");
  }
}

/// Nor does an edit that takes out the day they were judged by once their last turn, which `shift` brought forward
/// from it, is over.
#[tokio::test]
async fn signals_waited_for_together_outlive_an_edit_of_the_day_their_last_turn_was_brought_forward_from() {
  for edited in [false, true] {
    let world = World::new().await;
    let both =
      json!({ "all": [{ "event": "deployed" }, { "event": "merged" }], "offset": { "hours": 27 } });
    let mut value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00" },
        { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
        { "at": ["2090-01-06T16:36"] }, once("2090-01-30T09:00")["rules"][0]],
      "except": [{ "weekdays": ["saturday"] }], "shift": "before", "country": "KR" });
    let promise = world.promise("Look at the deployment", value.clone()).await;
    world.pass(moment(6, "16:36")).await;
    world.told_of("job-ended", "overtakes", moment(6, "14:00"), moment(6, "18:42")).await;
    assert_eq!(world.told_by(&[moment(6, "18:42")]).await, [2]);
    world.told_of("merged", "in time", moment(7, "01:44"), moment(7, "01:44")).await;
    world.told_at("late", moment(5, "00:38"), moment(7, "07:20")).await;
    if edited {
      world.read_back_to(moment(1, "00:00"), moment(7, "10:38")).await;
      value["except"] = json!([{ "kinds": ["off"] }]);
      world.scheduled(promise, value).await;
    }

    // As it was told, or once the day of that turn is out, at the clock of the turn itself.
    let rung = moment(9, if edited { "04:44" } else { "07:20" });
    let moments = [rung - MINUTE, rung, moment(20, "09:00")];
    assert_eq!(world.told_by(&moments).await, [2, 3, 3], "edited: {edited}");
  }
}

/// Nor does another signal of its own event, which an ordinary reading passed: it rings beside what comes for both.
#[tokio::test]
async fn a_signal_held_back_rings_though_another_of_its_event_was_read_past() {
  let world = World::new().await;
  let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }] });
  let value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00" },
      { "on": { "event": "job-ended", "each": true }, "start": "2020-01-01T00:00" },
      { "at": ["2090-01-06T20:11", "2090-01-09T06:30"] }, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "weekdays": ["saturday"] }], "shift": "after", "country": "KR" });
  let promise = world.promise("Look at the deployment", value).await;
  world.pass(moment(6, "20:11")).await;
  world.told_at("read past", moment(6, "19:00"), moment(6, "20:30")).await;
  world.told_of("job-ended", "overtakes", moment(6, "18:00"), moment(6, "23:30")).await;
  assert_eq!(world.told_by(&[moment(6, "23:30")]).await, [2]);
  world.told_at("held back", moment(6, "22:00"), moment(7, "00:01")).await;
  world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
  world.edited(promise).await;
  world.told_of("merged", "last", moment(6, "10:00"), moment(7, "17:00")).await;

  let moments = [moment(9, "06:30"), moment(9, "17:00"), moment(20, "09:00")];
  assert_eq!(world.told_by(&moments).await, [3, 4, 4]);
}

/// Nor the telling of the last it waited for, where the turn of them all is due at that very moment.
#[tokio::test]
async fn a_signal_held_back_rings_as_the_last_it_waited_for_is_told_on_a_day_of_except() {
  let world = World::new().await;
  let now = bmo_brain::store::now();
  let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }] });
  let value = json!({ "rules": [{ "on": both, "start": "2020-01-01T00:00" }, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "dates": [wall(now)[..10]] }] });
  world.promise("Look at the deployment", value).await;
  world.read_back_to(now - 72 * HOUR, now - HOUR).await;
  world.signal("late", "deployed", vec![], now - 48 * HOUR, None).await;
  // As it stands where an earlier day held it back, judged by its own.
  for standing in [
    format!("UPDATE schedule_signals SET heard_at = {}", now - 2 * HOUR),
    r#"UPDATE schedules SET late = '[[0, "late", ["late"]]]'"#.to_owned(),
  ] {
    sqlx::query(&standing).execute(&world.served.store.pool).await.unwrap();
  }

  world.signal("last", "merged", vec![], now - 47 * HOUR, None).await;
  assert_eq!(world.told_by(&[bmo_brain::store::now() + MINUTE]).await, [1]);
}

/// A promise near another is read past its signals' turns by that one's late ring as by its own, and not by a ring of
/// one told in time, on a row an earlier version wrote as well.
#[tokio::test]
async fn a_signal_overtaken_by_the_late_ring_of_the_promise_near_which_it_stands_still_rings() {
  let start = "2020-01-01T00:00";
  let each = |count: Option<u32>| {
    let mut on = json!({ "on": { "event": "deployed", "each": true }, "start": start });
    if let Some(count) = count {
      on["count"] = json!(count);
    }
    on
  };
  let ways = [each(None), each(Some(3)), json!({ "on": { "event": "deployed" }, "start": start })];
  for on in &ways {
    for (happened, edited, earlier, rings) in [
      ("20:01", false, false, true),
      ("20:01", true, false, true),
      ("20:01", false, true, true),
      ("23:11", false, false, false),
      ("23:11", true, false, false),
      ("23:11", false, true, false),
    ] {
      let world = World::new().await;
      let clock = json!({ "at": ["2090-01-06T20:11"] });
      let far = &once("2090-01-30T09:00")["rules"][0];
      let source = json!({ "event": "merged", "each": true });
      let source = json!({ "rules": [{ "on": source, "start": start }, clock, far] });
      let source = world.promise("Look at the merge", source).await;
      let near = json!({ "near": { "of": { "memory": source } } });
      let near = json!({ "rules": [on, near, far], "except": [{ "weekdays": ["saturday"] }], "shift": "after",
        "country": "KR" });
      let near = world.promise("Look at the deployment", near).await;
      assert_eq!(world.told_by(&[moment(6, "20:11")]).await, [2]);
      world.told_of("merged", "source's", moment(6, happened), moment(6, "23:11")).await;
      assert_eq!(world.told_by(&[moment(6, "23:11")]).await, [4]);
      if earlier {
        world.forget_what_it_rang_beside().await;
      }
      world.told_at("overtaken", moment(6, "22:31"), moment(7, "00:01")).await;
      if edited {
        world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
        world.edited(near).await;
      }

      let told = 4 + usize::from(rings);
      let moments = [moment(9, "00:00"), moment(9, "00:01"), moment(20, "09:00")];
      let words = format!("{on}, the source's of {happened}, edited: {edited}, earlier: {earlier}");
      assert_eq!(world.told_by(&moments).await, [4, told, told], "{words}");
    }
  }
}

/// Nor does it matter that the reading moved on before the signal was told, or that the other promise was written after
/// this one and so rings after it; a turn of that other for a signal told in time is an ordinary reading, whatever
/// becomes of it.
#[tokio::test]
async fn a_signal_told_once_the_reading_moved_on_from_a_ring_beside_another_promise_rings() {
  let start = "2020-01-01T00:00";
  let far = &once("2090-01-30T09:00")["rules"][0];
  for (way, rings) in [
    ("as it stands", true),
    ("an earlier version's row", true),
    ("the other younger and closed", true),
    ("an ordinary turn after", false),
    ("an ordinary turn after, then excluded", false),
  ] {
    let world = World::new().await;
    let merged = json!({ "event": "merged", "each": true, "offset": { "hours": 1 } });
    let mut source =
      json!({ "rules": [{ "on": merged, "start": start }, { "at": ["2090-01-06T20:11"] }, far] });
    let near = |of: i64| {
      json!({ "rules": [hourly(None), { "near": { "of": { "memory": of } } }, far],
        "except": [{ "weekdays": ["saturday"] }], "shift": "after", "country": "KR" })
    };
    let (other, promise) = if way == "the other younger and closed" {
      let promise = world.promise("Look at the deployment", once("2090-01-30T09:00")).await;
      let other = world.promise("Look at the merge", source.clone()).await;
      world.scheduled(promise, near(other)).await;
      (other, promise)
    } else {
      let other = world.promise("Look at the merge", source.clone()).await;
      (other, world.promise("Look at the deployment", near(other)).await)
    };
    assert_eq!(world.told_by(&[moment(6, "20:11")]).await, [2]);
    if way.starts_with("an ordinary turn after") {
      world.told_of("merged", "in time", moment(6, "22:45"), moment(6, "22:45")).await;
    }
    world.told_of("merged", "late", moment(6, "20:01"), moment(6, "23:11")).await;
    assert_eq!(world.told_by(&[moment(6, "23:11")]).await, [4]);
    if way == "an earlier version's row" {
      world.forget_what_it_rang_beside().await;
    }
    if way == "the other younger and closed" {
      world.moved(other, MemoryStatus::Invalidated).await;
    }
    let told = world.told_by(&[moment(6, "23:50")]).await[0];
    if way.ends_with("then excluded") {
      source["except"] = json!([{ "weekdays": ["friday", "saturday"] }]);
      world.scheduled(other, source).await;
    }
    world.read_back_to(moment(1, "00:00"), moment(7, "12:00")).await;
    world.edited(promise).await;
    world.told_at("overtaken", moment(6, "22:31"), moment(7, "13:00")).await;

    let after = told + usize::from(rings);
    let moments = [moment(9, "12:59"), moment(9, "13:00"), moment(20, "09:00")];
    assert_eq!(world.told_by(&moments).await, [told, after, after], "{way}");
  }
}

/// Nor that it was told before that ring, which keeps it held back as it rings.
#[tokio::test]
async fn a_signal_told_before_a_ring_beside_another_promise_rings_after_it() {
  let world = World::new().await;
  let excluded = json!([{ "weekdays": ["saturday"] }]);
  let far = &once("2090-01-30T09:00")["rules"][0];
  let on = |hours: u32| {
    json!({ "on": { "event": "deployed", "each": true, "offset": { "hours": hours } },
      "start": "2020-01-01T00:00" })
  };
  let source =
    json!({ "rules": [on(9), { "at": ["2090-01-16T16:01"] }, far], "except": excluded, "country": "KR" });
  let other = world.promise("Look at the merge", source).await;
  let near = json!({ "near": { "of": { "memory": other }, "offset": { "hours": 2 } } });
  let value = json!({ "rules": [on(0), near, far], "except": excluded, "shift": "after", "country": "KR",
    "paused": { "until": "2090-01-21T13:00" } });
  let promise = world.promise("Look at the deployment", value).await;
  assert_eq!(world.told_by(&[moment(16, "16:01")]).await, [1]);
  world.told_at("first", moment(16, "05:22"), moment(20, "20:07")).await;
  assert_eq!(world.told_by(&[moment(20, "20:07")]).await, [2]);
  world.read_back_to(moment(1, "00:00"), moment(21, "11:50")).await;
  world.edited(promise).await;
  world.told_at("second", moment(17, "15:35"), moment(21, "15:07")).await;

  let moments = [moment(22, "00:07"), moment(23, "02:07"), moment(23, "15:07")];
  assert_eq!(world.told_by(&moments).await, [3, 4, 5]);
}

/// Whatever becomes of that other promise once this one rang beside it, and of any before it in a chain.
#[tokio::test]
async fn a_signal_overtaken_by_a_ring_beside_another_promise_rings_whatever_becomes_of_that_one() {
  let start = "2020-01-01T00:00";
  let once_after = json!({ "on": { "event": "deployed", "offset": { "hours": 1 } }, "start": start });
  let far = &once("2090-01-30T09:00")["rules"][0];
  let near = |of: i64| json!({ "near": { "of": { "memory": of } } });
  let excluded = json!([{ "weekdays": ["saturday"] }]);
  let changes = [
    (2, 0, "closed"),
    (2, 0, "held back"),
    (2, 0, "its offset edited"),
    (2, 0, "a rule added"),
    (3, 0, "closed"),
    (3, 0, "its offset edited"),
    (3, 1, "closed"),
    (3, 1, "friday excluded"),
  ];
  for on in [&hourly(None), &hourly(Some(3)), &once_after] {
    for shift in [Some("after"), None] {
      for (length, changed, change) in changes {
        let world = World::new().await;
        let merged = json!({ "event": "merged", "each": true, "offset": { "hours": 1 } });
        let mut values =
          vec![json!({ "rules": [{ "on": merged, "start": start }, { "at": ["2090-01-06T20:11"] }, far] })];
        let mut chain = vec![world.written("rule", "Look at the merge", values[0].clone()).await];
        for place in 1..length {
          let beside = near(chain[place - 1]);
          let last = place + 1 == length;
          let rules = if last { json!([on, beside, far]) } else { json!([beside, far]) };
          let mut value = json!({ "rules": rules, "except": excluded, "country": "KR" });
          if let Some(shift) = shift {
            value["shift"] = json!(shift);
          }
          chain.push(world.written("rule", &format!("Look at {place}"), value.clone()).await);
          values.push(value);
        }
        world.pass(moment(6, "20:11")).await;
        world.told_of("merged", "source's", moment(6, "20:01"), moment(6, "23:11")).await;
        let last = format!("promise: Look at {}", length - 1);
        let rung = |said: Vec<String>| said.iter().filter(|words| words.contains(&last)).count();
        world.pass(moment(6, "23:11")).await;
        assert_eq!(rung(world.said()), 2);

        let mut value = values.swap_remove(changed);
        let source = chain[changed];
        match change {
          "closed" => world.moved(source, MemoryStatus::Invalidated).await,
          "held back" => world.moved(source, MemoryStatus::Pending).await,
          _ => {
            match change {
              "its offset edited" => value["rules"][0]["on"]["offset"] = json!({ "minutes": 90 }),
              "a rule added" => value["rules"]
                .as_array_mut()
                .unwrap()
                .push(once("2090-01-29T09:00")["rules"][0].clone()),
              _ => value["except"] = json!([{ "weekdays": ["friday", "saturday"] }]),
            }
            world.scheduled(source, value).await;
          }
        }
        world.told_at("overtaken", moment(6, "22:31"), moment(7, "00:01")).await;

        let rings = if shift.is_some() { moment(9, "00:01") } else { moment(7, "00:01") };
        let words = format!("{on}, shift: {shift:?}, {changed} of {length} {change}");
        for (at, told) in [(rings - MINUTE, 2), (rings, 3), (moment(20, "09:00"), 3)] {
          world.pass(at).await;
          assert_eq!(rung(world.said()), told, "{words}");
        }
      }
    }
  }
}

/// And it spends the last of a `count`.
#[tokio::test]
async fn a_signal_another_told_late_overtook_spends_the_last_of_a_count_after_an_edit() {
  let world = World::new().await;
  let (promise, _) = world.overtaken(Some(2), &json!({ "shift": "after" })).await;
  world.edited(promise).await;
  assert_eq!(world.told_by(&[moment(9, "00:00"), moment(9, "00:01")]).await, [2, 3]);

  world.told_at("third", moment(10, "09:00"), moment(10, "09:05")).await;
  assert_eq!(world.told_by(&[moment(10, "10:00"), moment(20, "09:00")]).await, [3, 3]);
}

/// Nor does a signal held back whose turn `except` drops, once the turn of the one told in time went by in a pause.
#[tokio::test]
async fn a_turn_except_drops_costs_no_other_signal_held_back_its_ring() {
  let world = World::new().await;
  let on = json!({ "on": { "event": "deployed" }, "start": "2020-01-01T00:00" });
  let value = json!({
    "rules": [on, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "weekdays": ["monday"] }],
    "shift": "after",
    "country": "KR",
  });
  let promise = world.promise("Look at the deployment", value).await;
  let settled = moment(1, "09:00");
  world.read_back_to(settled, moment(8, "09:30")).await;
  world.signal("in time", "deployed", vec![], moment(8, "10:00"), None).await;
  world.read_back_to(settled, moment(8, "11:00")).await;
  world.signal("dropped", "deployed", vec![], moment(8, "09:00"), None).await;
  world.signal("late", "deployed", vec![], moment(7, "14:00"), None).await;
  world.paused(promise, moment(9, "12:00")).await;

  let clocks = ["12:00", "13:59", "14:00", "23:00"].map(|clock| moment(9, clock));
  assert_eq!(world.told_by(&clocks).await, [0, 0, 1, 1]);
}

/// A signal told of past the deadline is no reason to have missed it where another was told in time, nor does it ring
/// before that one once the promise is read again.
#[tokio::test]
async fn a_signal_told_past_the_deadline_costs_no_other_signal_its_ring() {
  for read_again in [false, true] {
    let world = World::new().await;
    let offset = json!({ "days": 1, "hours": 5 });
    let on = json!({ "event": "deployed", "by": "2090-01-05T12:00", "offset": offset });
    let rules = json!([{ "on": on, "start": "2020-01-01T00:00" }, once("2090-01-30T09:00")["rules"][0]]);
    let promise = world.promise("Look at the deployment", json!({ "rules": rules })).await;
    let settled = moment(1, "09:00");
    world.read_back_to(settled, moment(5, "01:00")).await;
    world.signal("in time", "deployed", vec![], moment(5, "02:00"), None).await;
    world.read_back_to(settled, moment(6, "03:00")).await;
    world.signal("late", "deployed", vec![], moment(4, "21:00"), None).await;
    if read_again {
      world.read_back_to(settled, moment(6, "04:00")).await;
      world.edited(promise).await;
    }

    let clocks = ["06:59", "07:00", "23:00"].map(|clock| moment(6, clock));
    assert_eq!(world.told_by(&clocks).await, [0, 1, 1], "read again: {read_again}");
  }
}

/// One told past the deadline rings where `except` drops the turn those told in time give, whether or not the deadline
/// was read past, and there alone: a turn they give together stands though one's own falls on a day off.
#[tokio::test]
async fn a_signal_told_past_the_deadline_rings_where_except_drops_the_turn_told_in_time() {
  let told_in_time = |event, clock| (event, moment(5, clock));
  let one = json!({ "event": "deployed", "by": "2090-01-05T12:00", "offset": { "days": 2 } });
  let both = json!({ "all": [{ "event": "deployed" }, { "event": "merged" }], "by": "2090-01-05T12:00",
    "offset": { "days": 1 } });
  let dropped_on_saturday = |read_again| {
    let in_time = vec![told_in_time("deployed", "10:00")];
    (
      one.clone(),
      "saturday",
      in_time,
      moment(4, "20:00"),
      Some(read_again),
      ("signal:late", moment(6, "20:00")),
    )
  };
  let cases = [
    dropped_on_saturday("15:00"),
    dropped_on_saturday("11:00"),
    (
      both,
      "thursday",
      vec![("deployed", moment(4, "10:00")), told_in_time("merged", "10:00")],
      moment(3, "20:00"),
      None,
      ("signal:deployed+merged", moment(6, "10:00")),
    ),
  ];
  for (on, dropped, in_time, late, read_again, (signals, rings)) in cases {
    let world = World::new().await;
    let rules = json!([{ "on": on, "start": "2020-01-01T00:00" }, once("2090-01-30T09:00")["rules"][0]]);
    let schedule = json!({ "rules": rules, "except": [{ "weekdays": [dropped] }] });
    let promise = world.promise("Look at the deployment", schedule).await;
    let settled = moment(1, "09:00");
    world.read_back_to(settled, moment(4, "09:00")).await;
    for (event, at) in in_time {
      world.signal(event, event, vec![], at, None).await;
    }
    world.read_back_to(settled, moment(5, "14:00")).await;
    world.signal("late", "deployed", vec![], late, None).await;
    if let Some(clock) = read_again {
      world.read_back_to(settled, moment(5, clock)).await;
      world.edited(promise).await;
    }

    let clocks = [rings - MINUTE, rings, moment(9, "23:00")];
    assert_eq!(world.told_by(&clocks).await, [0, 1, 1], "except {dropped}, read again: {read_again:?}");
    let rang = world.rang(promise).await;
    assert_eq!(rang[signals], rings, "except {dropped}, read again: {read_again:?}, rang {rang}");
  }
}

/// It is held back until then too, so a pause set after the promise was read again finds it.
#[tokio::test]
async fn a_pause_holds_a_signal_told_past_the_deadline_that_rings_for_one_except_drops() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "by": "2090-01-05T12:00", "offset": { "days": 2 } });
  let rules = json!([{ "on": on, "start": "2020-01-01T00:00" }, once("2090-01-30T09:00")["rules"][0]]);
  let schedule = json!({ "rules": rules, "except": [{ "weekdays": ["saturday"] }] });
  let promise = world.promise("Look at the deployment", schedule).await;
  let settled = moment(1, "09:00");
  world.read_back_to(settled, moment(4, "21:00")).await;
  world.signal("dropped", "deployed", vec![], moment(5, "10:00"), None).await;
  world.read_back_to(settled, moment(5, "14:00")).await;
  world.signal("late", "deployed", vec![], moment(4, "20:00"), None).await;
  world.read_back_to(settled, moment(5, "15:00")).await;
  world.edited(promise).await;
  world.paused(promise, moment(8, "12:00")).await;

  assert_eq!(
    world.told_by(&[moment(8, "11:59"), moment(8, "12:00"), moment(9, "23:00")]).await,
    [0, 1, 1]
  );
}

#[tokio::test]
async fn a_count_is_spent_by_what_rings_alone() {
  let shifted = |on: Value| {
    let on = json!({ "on": on, "count": 1, "start": "2020-01-01T00:00" });
    json!({ "rules": [on, { "at": ["2090-01-30T09:00"] }], "shift": "after", "country": "KR" })
  };

  // The late one rings on Monday at ten, so the other, whose turn is at two, is one too many.
  let world = World::new().await;
  let each = shifted(json!({ "event": "deployed", "each": true }));
  world.promise("Look at the deployment", each).await;
  world.read_back_to(moment(1, "09:00"), moment(7, "10:00") - 1).await;
  world.signal("late", "deployed", vec![], moment(6, "08:00"), None).await;
  world.signal("in time", "deployed", vec![], moment(8, "14:00"), None).await;
  let clocks = ["09:59", "10:00", "14:00", "23:00"].map(|clock| moment(9, clock));
  assert_eq!(world.told_by(&clocks).await, [0, 1, 1, 1]);

  // The one told in time comes first, and the pause that catches the other spends nothing.
  let world = World::new().await;
  let each = shifted(json!({ "event": "deployed", "each": true, "offset": { "hours": 2 } }));
  let promise = world.promise("Look at the deployment", each).await;
  world.read_back_to(moment(1, "09:00"), moment(8, "11:00") - 1).await;
  world.signal("late", "deployed", vec![], moment(7, "15:00"), None).await;
  world.read_back_to(moment(1, "09:00"), moment(8, "08:33")).await;
  world.signal("in time", "deployed", vec![], moment(8, "09:00"), None).await;
  assert_eq!(world.told_by(&[moment(9, "10:59"), moment(9, "11:00")]).await, [0, 1]);
  world.paused(promise, moment(10, "22:00")).await;
  assert_eq!(world.told_by(&[moment(10, "22:00"), moment(11, "23:00")]).await, [1, 1]);

  // A deadline that rang has spent it, though a signal from before it is told of after.
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "by": "2090-01-05T12:00" });
  world.promise("Look at the deployment", shifted(on)).await;
  world.read_back_to(moment(1, "09:00"), moment(5, "09:00")).await;
  assert_eq!(world.told_by(&[moment(5, "12:00")]).await, [1]);
  world.signal("late", "deployed", vec![], moment(5, "11:00"), None).await;
  assert_eq!(world.told_by(&[moment(5, "13:00"), moment(6, "23:00")]).await, [1, 1]);
}

#[tokio::test]
async fn a_turn_except_drops_spends_no_count_beside_a_deadline_that_rang() {
  let world = World::new().await;
  // Its deadline, on a Saturday, rings on the Friday before.
  let on = json!({ "event": "deployed", "each": true, "by": "2090-01-07T12:00", "offset": { "hours": 2 } });
  let counted = json!({ "on": on, "count": 2, "start": "2020-01-01T00:00" });
  let except = json!([{ "weekdays": ["friday"] }]);
  let schedule = json!({ "rules": [counted, { "at": ["2090-01-31T09:00"] }], "except": except,
    "shift": "before", "country": "KR" });
  world.promise("Look at the deployment", schedule).await;
  world.read_back_to(moment(1, "09:00"), moment(6, "09:00")).await;
  assert_eq!(world.told_by(&[moment(6, "12:00")]).await, [1]);

  world.signal("dropped", "deployed", vec![], moment(6, "18:00"), None).await;
  world.signal("seen", "deployed", vec![], moment(7, "15:00"), None).await;
  assert_eq!(world.told_by(&[moment(7, "15:10"), moment(9, "23:00")]).await, [2, 2]);
}

/// The version before kept no moment a turn rang at, only when its last was told.
#[tokio::test]
async fn a_row_the_version_before_wrote_rings_for_no_signal_twice() {
  let world = World::new().await;
  let on = json!({ "on": { "event": "deployed" }, "start": "2020-01-01T00:00" });
  let rules = json!({ "rules": [on, { "at": ["2090-01-30T09:00"] }] });
  let source = world.promise("Look at the deployment", rules).await;
  let near = json!({ "rules": [{ "near": { "of": { "memory": source }, "offset": { "hours": 1 } } }] });
  let near = world.promise("Tell the team", near).await;
  world.read_back_to(moment(1, "09:00"), moment(5, "08:00") - 1).await;
  world.signal("seen", "deployed", vec![], moment(5, "08:00"), None).await;
  // Told ten minutes late.
  assert_eq!(world.told_by(&[moment(5, "08:10")]).await, [1]);

  sqlx::query("UPDATE schedules SET late = '[]', told = jsonb_build_object('0', jsonb_build_object('last', $1::bigint, 'count', 1)) WHERE told <> '{}'")
    .bind(moment(5, "08:10"))
    .execute(&world.served.store.pool)
    .await
    .unwrap();
  world.changed_so(source, ScheduleAction::Skip, Some(moment(29, "09:00")), None).await;
  assert_eq!(world.next_at(source).await, Some(moment(30, "09:00")));
  assert_eq!(world.next_at(near).await, Some(moment(5, "09:00")));
  let moments = [moment(5, "08:20"), moment(5, "09:00"), moment(6, "09:00")];
  assert_eq!(world.told_by(&moments).await, [1, 2, 2]);
}

/// Nor does it ring past its `count`, though a signal told late happened before the one the version before told.
#[tokio::test]
async fn a_row_the_version_before_wrote_rings_no_more_than_its_count() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true });
  let rules = json!([
    { "on": on, "count": 1, "start": "2020-01-01T00:00" },
    once("2090-01-30T09:00")["rules"][0],
  ]);
  let promise = world.promise("Look at the deployment", json!({ "rules": rules })).await;
  let settled = moment(1, "09:00");
  world.read_back_to(settled, moment(5, "09:00")).await;
  world.signal("told", "deployed", vec![], moment(5, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(5, "10:00")]).await, [1]);
  world.forget_what_rang().await;

  world.read_back_to(settled, moment(6, "09:00")).await;
  world.paused(promise, moment(7, "12:00")).await;
  world.read_back_to(settled, moment(6, "10:00")).await;
  world.signal("late", "deployed", vec![], moment(5, "08:00"), None).await;
  world.read_back_to(settled, moment(6, "11:00")).await;
  world.paused(promise, moment(7, "13:00")).await;
  assert_eq!(world.told_by(&[moment(7, "13:00"), moment(8, "13:00")]).await, [1, 1]);
}

/// Nor does that count let a turn `except` drops ring, whether it counts from before the one told or after it.
#[tokio::test]
async fn a_row_the_version_before_wrote_rings_for_no_turn_except_drops() {
  let counted = |on: Value| {
    let counted = json!({ "on": on, "count": 3, "start": "2020-01-01T00:00" });
    json!({ "rules": [counted, once("2090-01-30T09:00")["rules"][0]], "except": [{ "weekdays": ["saturday"] }] })
  };
  let settled = moment(1, "09:00");

  // The deadline rang, a signal told of since was in time for it, and the one after that falls on a Saturday.
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "by": "2090-01-05T12:00", "offset": { "days": 2 } });
  world.promise("Look at the deployment", counted(on)).await;
  world.read_back_to(settled, moment(5, "09:00")).await;
  assert_eq!(world.told_by(&[moment(5, "12:00")]).await, [1]);
  world.forget_what_rang().await;
  world.read_back_to(settled, moment(5, "14:00")).await;
  world.signal("late", "deployed", vec![], moment(4, "10:00"), None).await;
  world.signal("dropped", "deployed", vec![], moment(5, "15:00"), None).await;
  let clocks = [moment(6, "10:00"), moment(7, "15:00"), moment(8, "23:00")];
  assert_eq!(world.told_by(&clocks).await, [2, 2, 2]);

  // What rang on the Friday counts from after the signal whose turn falls on the Saturday.
  let world = World::new().await;
  let mut shifted =
    counted(json!({ "event": "deployed", "each": true, "offset": { "days": 2, "hours": 1 } }));
  shifted["shift"] = json!("before");
  shifted["country"] = json!("KR");
  let promise = world.promise("Look at the deployment", shifted).await;
  world.read_back_to(settled, moment(5, "04:00")).await;
  world.signal("dropped", "deployed", vec![], moment(5, "05:00"), None).await;
  world.signal("told", "deployed", vec![], moment(6, "08:00"), None).await;
  assert_eq!(world.told_by(&[moment(6, "09:00")]).await, [1]);
  world.forget_what_rang().await;
  world.edited(promise).await;
  assert_eq!(world.told_by(&[moment(7, "06:00"), moment(8, "23:00")]).await, [1, 1]);
  world.signal("next", "deployed", vec![], moment(9, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(11, "11:00")]).await, [2]);
}

/// A `count` whose first signal was let go of after its ring lets no turn `except` drops ring either.
#[tokio::test]
async fn a_signal_let_go_of_lets_no_turn_except_drops_ring() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "offset": { "hours": 1 } });
  let counted = json!({ "on": on, "count": 3, "start": "2020-01-01T00:00" });
  let schedule = json!({
    "rules": [counted, once("2090-01-30T09:00")["rules"][0]],
    "except": [{ "weekdays": ["saturday"] }],
  });
  let promise = world.promise("Look at the deployment", schedule).await;
  let settled = moment(1, "09:00");
  world.read_back_to(settled, moment(4, "09:00")).await;
  world.signal("let go of", "deployed", vec![], moment(4, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(4, "11:00")]).await, [1]);
  world.let_go_of_signals().await;
  world.signal("kept", "deployed", vec![], moment(5, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(5, "11:00")]).await, [2]);

  world.signal("dropped", "deployed", vec![], moment(7, "10:00"), None).await;
  world.edited(promise).await;
  assert_eq!(world.told_by(&[moment(7, "11:00"), moment(7, "23:00")]).await, [2, 2]);
  world.signal("next", "deployed", vec![], moment(9, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(9, "11:00")]).await, [3]);
}

/// Nor does a promise near it ring for a turn its `count` left out.
#[tokio::test]
async fn a_signal_let_go_of_tells_a_promise_near_it_of_no_turn_its_count_left_out() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "by": "2090-01-07T12:00", "offset": { "days": 2 } });
  let counted = json!({ "on": on, "count": 2, "start": "2020-01-01T00:00" });
  let schedule = json!({
    "rules": [counted, { "at": ["2090-01-10T12:00", "2090-01-30T09:00"] }],
    "except": [{ "weekdays": ["saturday"] }],
  });
  let promise = world.promise("Look at the deployment", schedule).await;
  let near = json!({ "of": { "memory": promise }, "offset": { "days": 1, "hours": 1 } });
  world.promise("Write it down", json!({ "rules": [{ "near": near }] })).await;
  let settled = moment(1, "09:00");
  world.read_back_to(settled, moment(4, "09:00")).await;
  world.signal("let go of", "deployed", vec![], moment(4, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(6, "10:00"), moment(7, "11:00")]).await, [1, 2]);
  world.let_go_of_signals().await;

  world.signal("kept", "deployed", vec![], moment(8, "10:00"), None).await;
  world.signal("left out", "deployed", vec![], moment(8, "11:00"), None).await;
  // The turn at noon has the promise read past the one left out.
  let clocks = [moment(10, "10:00"), moment(10, "12:00"), moment(11, "11:00"), moment(11, "12:59")];
  assert_eq!(world.told_by(&clocks).await, [3, 4, 5, 5]);
}

/// One left out is no turn to come either, so the promise is closed once the rest has rung.
#[tokio::test]
async fn a_signal_let_go_of_leaves_no_promise_open_for_a_turn_its_count_left_out() {
  let world = World::new().await;
  let on = json!({ "event": "deployed", "each": true, "by": "2090-01-07T12:00", "offset": { "days": 2 } });
  let counted = json!({ "on": on, "count": 2, "start": "2020-01-01T00:00" });
  let schedule = json!({
    "rules": [counted, { "at": ["2090-01-10T12:00"] }],
    "except": [{ "weekdays": ["saturday"] }],
  });
  let promise = world.promise("Look at the deployment", schedule).await;
  world.read_back_to(moment(1, "09:00"), moment(4, "09:00")).await;
  world.signal("let go of", "deployed", vec![], moment(4, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(6, "10:00")]).await, [1]);
  world.let_go_of_signals().await;

  world.signal("kept", "deployed", vec![], moment(8, "10:00"), None).await;
  world.signal("left out", "deployed", vec![], moment(8, "11:00"), None).await;
  assert_eq!(world.told_by(&[moment(10, "10:00")]).await, [2]);
  assert_eq!(world.stands(promise).await, (MemoryStatus::Active, None));
  assert_eq!(world.told_by(&[moment(10, "12:00")]).await, [3]);
  assert_eq!(world.stands(promise).await, (MemoryStatus::Done, Some("schedule-ended".to_owned())));
}

/// On a row the version before wrote, whose first signal was let go of, a promise near it still rings for the turn
/// that did ring.
#[tokio::test]
async fn a_promise_near_a_row_the_version_before_wrote_rings_for_the_turn_that_rang() {
  let world = World::new().await;
  let on = json!({ "on": { "event": "deployed", "each": true }, "count": 2, "start": "2020-01-01T00:00" });
  let schedule = json!({ "rules": [on, once("2090-01-30T09:00")["rules"][0]] });
  let promise = world.promise("Look at the deployment", schedule).await;
  let near = json!({ "of": { "memory": promise }, "offset": { "days": 1 } });
  let near = world.promise("Write it down", json!({ "rules": [{ "near": near }] })).await;
  world.read_back_to(moment(1, "09:00"), moment(4, "09:00")).await;
  world.signal("let go of", "deployed", vec![], moment(4, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(4, "10:00"), moment(5, "10:00")]).await, [1, 2]);
  world.let_go_of_signals().await;
  world.signal("kept", "deployed", vec![], moment(6, "10:00"), None).await;
  assert_eq!(world.told_by(&[moment(6, "10:00")]).await, [3]);

  world.forget_what_rang().await;
  world.edited(promise).await;
  assert_eq!(world.next_at(near).await, Some(moment(7, "10:00")));
  assert_eq!(
    world.told_by(&[moment(7, "09:59"), moment(7, "10:00"), moment(8, "23:00")]).await,
    [3, 4, 4]
  );
}

#[tokio::test]
async fn a_rule_an_edit_adds_rings_for_no_signal_from_before_its_start() {
  let world = World::new().await;
  let far = json!({ "at": ["2090-01-01T09:00"] });
  let on = |hours: i64| json!({ "event": "deployed", "each": true, "offset": { "hours": hours } });
  let first = json!({ "on": on(8), "start": "2020-01-01T00:00" });
  let promise = world.promise("Look at the deployment", json!({ "rules": [first, far] })).await;
  world.tell_late().await;
  // One with no `start` starts now, after the signal happened.
  let anew = json!({ "rules": [first, far, { "on": on(1) }] });
  let version = MemoryVersion {
    actor_name: "writer-a".to_owned(),
    schedule: Some(Some(schedule(anew))),
    ..MemoryVersion::default()
  };
  world.served.client.memory_version(world.brain, promise, &version).await.unwrap();

  let turn = world.next_at(promise).await.expect("a turn");
  assert!(turn > hours_on(3), "the turn of the rule that stood");
  assert_eq!(world.told_by(&[turn - MINUTE, turn, turn + DAY]).await, [0, 1, 1]);
}
