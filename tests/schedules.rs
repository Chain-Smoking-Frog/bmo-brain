//! A promise kept with its memory (docs/design.md, 「Schedules」): carried by every version, stopped with its
//! row, moved by a merge and a brain file, and changed by the routes.

use crate::support;

use bmo_brain_client::{
  BrainKind, Cursor, ExportQuery, Learning, MemoryMerge, MemoryMove, MemoryStatus, MemoryVersion, NewBrain,
  NewMemory, Restoration, RunStanding, Schedule, ScheduleAction, ScheduleChange, SchedulePreview,
  TabledDay, TabledHolidays,
};
use serde_json::{Value, json};
use support::{Served, brain_for, brain_of, refused};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn schedule(value: Value) -> Schedule {
  serde_json::from_value(value).expect("the grammar")
}

/// Every day at nine, from far enough ahead that no run of the test passes a turn.
fn daily() -> Schedule {
  schedule(json!({
    "zone": "Asia/Seoul",
    "rules": [{ "every": { "unit": "day", "times": [{ "at": "09:00" }] }, "start": "2090-01-01T00:00" }]
  }))
}

fn promise(text: &str, schedule: Schedule) -> NewMemory {
  NewMemory {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    schedule: Some(schedule),
    ..NewMemory::default()
  }
}

fn version(schedule: Option<Option<Schedule>>) -> MemoryVersion {
  MemoryVersion {
    text: Some("Water the plants, the big one too".to_owned()),
    schedule,
    actor_name: "writer-a".to_owned(),
    ..MemoryVersion::default()
  }
}

fn moved(status: MemoryStatus) -> MemoryMove {
  MemoryMove {
    status,
    at: None,
    actor_name: "writer-a".to_owned(),
    reason: None,
    text: None,
    standing: None,
  }
}

fn change(action: ScheduleAction) -> ScheduleChange {
  ScheduleChange {
    action,
    actor_name: "writer-a".to_owned(),
    turn: None,
    to: None,
    until: None,
  }
}

fn learning(text: &str, schedule: Option<Schedule>, strengthens: Option<i64>) -> Learning {
  serde_json::from_value(json!({
    "type": "fact", "text": text, "source": "own", "strengthens": strengthens, "schedule": schedule,
    "actorName": "writer-a"
  }))
  .expect("a learning")
}

/// The lineage's stored next turn, cursor and the moment its rules were set.
async fn state(served: &Served, lineage: i64) -> (Option<i64>, i64, i64, String) {
  sqlx::query_as("SELECT next_at, cursor, settled_at, standing FROM schedules WHERE lineage_id = $1")
    .bind(lineage)
    .fetch_one(&served.store.pool)
    .await
    .expect("a state")
}

/// The lineage as if it had last been read a day earlier.
async fn set_back(served: &Served, lineage: i64) {
  sqlx::query("UPDATE schedules SET cursor = cursor - $2 WHERE lineage_id = $1")
    .bind(lineage)
    .bind(DAY)
    .execute(&served.store.pool)
    .await
    .expect("set back");
}

#[tokio::test]
async fn a_new_version_carries_the_promise_and_only_a_changed_one_starts_over() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let spelled = schedule(json!({ "zone": "Asia/Seoul", "rules": [{ "every": { "unit": "day" } }] }));
  let first = served
    .client
    .memory_add(brain, &promise("Water the plants", spelled.clone()))
    .await
    .unwrap();
  assert_eq!(first.reading.as_ref().expect("read back").turns.len(), 5);
  set_back(&served, first.lineage_id).await;
  let before = state(&served, first.lineage_id).await;

  // New words leave it where it was, a turn it owes included; so does the same rule said again.
  let second = served.client.memory_version(brain, first.id, &version(None)).await.unwrap();
  assert_eq!(second.schedule, first.schedule);
  assert_eq!(state(&served, first.lineage_id).await, before);
  let third = served
    .client
    .memory_version(brain, second.id, &version(Some(Some(spelled))))
    .await
    .unwrap();
  assert_eq!(third.schedule, first.schedule);
  assert_eq!(state(&served, first.lineage_id).await.2, before.2);

  let cleared = served.client.memory_version(brain, third.id, &version(Some(None))).await.unwrap();
  assert_eq!(cleared.schedule, None);
  let after = state(&served, first.lineage_id).await;
  assert_eq!((after.0, after.3.as_str()), (None, "stopped"));
}

#[tokio::test]
async fn a_row_that_is_not_active_does_not_ring_and_one_coming_back_owes_nothing_from_before() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let body = NewMemory {
    status: Some(MemoryStatus::Pending),
    ..promise("Water the plants", daily())
  };
  let waiting = served.client.memory_add(brain, &body).await.unwrap();
  assert_eq!(state(&served, waiting.lineage_id).await.0, None);
  let approved = served
    .client
    .memory_move(brain, waiting.id, &moved(MemoryStatus::Active))
    .await
    .unwrap();
  assert!(state(&served, waiting.lineage_id).await.0.is_some());

  served.client.memory_move(brain, approved.id, &moved(MemoryStatus::Done)).await.unwrap();
  let closed = state(&served, waiting.lineage_id).await;
  assert_eq!((closed.0, closed.3.as_str()), (None, "stopped"));
  set_back(&served, waiting.lineage_id).await;
  let restoration = Restoration {
    actor_name: "writer-a".to_owned(),
    text: None,
    labels: None,
    standing: None,
  };
  let restored = served.client.memory_restore(brain, approved.id, &restoration).await.unwrap();
  let after = state(&served, waiting.lineage_id).await;
  assert!(after.0.is_some() && after.1 >= closed.1, "{after:?} after {closed:?}");

  let invalidated = moved(MemoryStatus::Invalidated);
  served.client.memory_move(brain, restored.id, &invalidated).await.unwrap();
  let wrong = state(&served, waiting.lineage_id).await;
  assert_eq!((wrong.0, wrong.3.as_str()), (None, "stopped"));
}

#[tokio::test]
async fn a_merge_keeps_the_one_promise_and_refuses_two() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let kept = served.client.memory_add(brain, &promise("Water the plants", daily())).await.unwrap();
  let other = served.client.memory_add(brain, &promise("Feed the fish", daily())).await.unwrap();
  let plain = NewMemory {
    schedule: None,
    ..promise("The plants are on the sill", daily())
  };
  let plain = served.client.memory_add(brain, &plain).await.unwrap();
  let merge = |ids: Vec<i64>| MemoryMerge {
    memory_ids: ids,
    kind: "fact".to_owned(),
    text: "Water the plants on the sill".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..MemoryMerge::default()
  };

  let both = served.client.memory_merge(brain, &merge(vec![kept.id, other.id])).await;
  assert_eq!(refused(both), (409, "conflict".to_owned()));
  let settled_at = state(&served, kept.lineage_id).await.2;
  let merged = served.client.memory_merge(brain, &merge(vec![kept.id, plain.id])).await.unwrap();
  assert_eq!(merged.schedule, kept.schedule);
  assert_eq!(state(&served, merged.lineage_id).await.2, settled_at);
  let seed: i64 = sqlx::query_scalar("SELECT seed FROM schedules WHERE lineage_id = $1")
    .bind(merged.lineage_id)
    .fetch_one(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(seed, kept.lineage_id);
  // The merged row's old number still names it.
  let status = served.client.schedule_status(brain, kept.id).await.unwrap();
  assert_eq!((status.memory_id, status.standing), (merged.id, RunStanding::Due));
}

#[tokio::test]
async fn a_learning_makes_a_promise_and_the_one_strengthening_it_keeps_it() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let first = served
    .client
    .learn(brain, &learning("Water the plants", Some(daily()), None))
    .await
    .unwrap();
  let first = first.written.expect("a row");
  assert_eq!(first.schedule.as_ref().map(|schedule| schedule.rules.len()), Some(1));

  let again = learning("Water the plants and the herbs", None, Some(first.id));
  let second = served.client.learn(brain, &again).await.unwrap().written.expect("a row");
  assert_eq!(second.lineage_id, first.lineage_id);
  assert_eq!(second.schedule, first.schedule);
  assert!(state(&served, first.lineage_id).await.0.is_some());
}

#[tokio::test]
async fn a_brain_file_whose_promise_leans_on_a_closed_memory_still_goes_in() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let class = served.client.memory_add(brain, &promise("The class", daily())).await.unwrap();
  let near =
    schedule(json!({ "zone": "Asia/Seoul", "rules": [{ "near": { "of": { "memory": class.id } } }] }));
  served.client.memory_add(brain, &promise("Leave for class", near)).await.unwrap();
  served.client.memory_move(brain, class.id, &moved(MemoryStatus::Done)).await.unwrap();

  let file = served.client.export(brain, &ExportQuery::default()).await.unwrap();
  let copy = brain_for(&served.client, "agent-b").await;
  served.client.inject(copy, file).await.unwrap();
  let memories = served.client.memories(copy, &Default::default()).await.unwrap();
  let reminder = memories
    .items
    .iter()
    .find(|memory| memory.text == "Leave for class")
    .expect("the words");
  assert_eq!(reminder.schedule, None);
}

#[tokio::test]
async fn a_promise_near_another_follows_it_and_never_leans_back_on_itself() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let class = served.client.memory_add(brain, &promise("The class", daily())).await.unwrap();
  let before = |id: i64| {
    schedule(
      json!({ "zone": "Asia/Seoul", "rules": [{ "near": { "of": { "memory": id }, "offset": { "hours": -1 } } }] }),
    )
  };
  let reminder = served
    .client
    .memory_add(brain, &promise("Leave for class", before(class.id)))
    .await
    .unwrap();
  let due = state(&served, class.lineage_id).await.0.unwrap();
  assert_eq!(state(&served, reminder.lineage_id).await.0, Some(due - 60 * 60 * 1000));

  let circle = served
    .client
    .memory_version(brain, class.id, &version(Some(Some(before(reminder.id)))))
    .await;
  assert_eq!(refused(circle).0, 400);
  let missing = served.client.memory_add(brain, &promise("Leave", before(9_999))).await;
  assert_eq!(refused(missing).0, 400);

  served
    .client
    .schedule_change(brain, class.id, &change(ScheduleAction::Skip))
    .await
    .unwrap();
  assert_eq!(state(&served, reminder.lineage_id).await.0, Some(due + DAY - 60 * 60 * 1000));

  let query = ExportQuery::default();
  let file = served.client.export(brain, &query).await.unwrap();
  let copy = brain_for(&served.client, "agent-b").await;
  served.client.inject(copy, file).await.unwrap();
  let listed = served.client.schedules(copy, &Cursor::default()).await.unwrap();
  let [early, late] = &listed.items[..] else { panic!("both promises: {listed:?}") };
  assert_eq!((early.text.as_str(), late.text.as_str()), ("Leave for class", "The class"));
  assert_eq!(early.next_at, late.next_at.map(|at| at - 60 * 60 * 1000));
}

#[tokio::test]
async fn the_routes_move_pause_and_finish_a_turn() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let memory = served.client.memory_add(brain, &promise("Water the plants", daily())).await.unwrap();
  let first = served.client.schedule_status(brain, memory.id).await.unwrap().next_at.unwrap();

  let skipped = served
    .client
    .schedule_change(brain, memory.id, &change(ScheduleAction::Skip))
    .await
    .unwrap();
  assert_ne!(skipped.memory_id, memory.id);
  assert_eq!(skipped.next_at, Some(first + DAY));
  let turn = skipped.reading.turns[0].turn;
  let later = ScheduleChange {
    turn,
    to: serde_json::from_value(json!("2090-01-02T15:00")).unwrap(),
    ..change(ScheduleAction::Move)
  };
  let moved = served.client.schedule_change(brain, memory.id, &later).await.unwrap();
  assert_eq!(moved.next_at, Some(first + DAY + DAY / 4));

  let paused = served
    .client
    .schedule_change(brain, memory.id, &change(ScheduleAction::Pause))
    .await
    .unwrap();
  assert_eq!((paused.standing, paused.next_at), (RunStanding::Paused, None));
  let resumed = served
    .client
    .schedule_change(brain, memory.id, &change(ScheduleAction::Resume))
    .await
    .unwrap();
  assert_eq!(resumed.next_at, Some(first + DAY + DAY / 4));
  let nothing = served.client.schedule_change(brain, memory.id, &change(ScheduleAction::Done)).await;
  assert_eq!(refused(nothing).0, 409);

  let chain = schedule(json!({ "rules": [{ "every": { "unit": "day", "n": 3, "from": "done" } }] }));
  let filter = served.client.memory_add(brain, &promise("Change the filter", chain)).await.unwrap();
  let before = state(&served, filter.lineage_id).await.0.unwrap();
  set_back(&served, filter.lineage_id).await;
  let done = served
    .client
    .schedule_change(brain, filter.id, &change(ScheduleAction::Done))
    .await
    .unwrap();
  assert!(done.next_at.is_some_and(|at| at >= before), "{:?} against {before}", done.next_at);
}

#[tokio::test]
async fn a_tabled_year_moves_the_turns_that_read_it_and_opens_a_country_nothing_computes() {
  let served = Served::new().await;
  let brain = brain_of(&served.client).await;
  let working = |country: &str| {
    schedule(json!({
      "zone": "Asia/Seoul",
      "country": country,
      "rules": [{
        "every": { "unit": "day", "days": [{ "kinds": ["workday"] }], "times": [{ "at": "09:00" }] },
        "start": "2090-01-01T00:00"
      }]
    }))
  };
  let french = served.client.memory_add(brain, &promise("Report", working("FR"))).await;
  assert_eq!(refused(french), (400, "holidays-unknown".to_owned()));
  let preview = SchedulePreview {
    schedule: working("KR"),
    brain_id: None,
  };
  let due = served.client.schedule_preview(&preview).await.unwrap().turns[0].at;
  let memory = served.client.memory_add(brain, &promise("Report", working("KR"))).await.unwrap();
  assert_eq!(state(&served, memory.lineage_id).await.0, Some(due));

  // 2 January 2090 is the first working day the calendar gives; the table takes it.
  let tabled = TabledHolidays {
    days: vec![TabledDay {
      date: "2090-01-02".parse().unwrap(),
      names: vec!["temporary".to_owned()],
    }],
  };
  served.client.holidays_put("KR", 2090, &tabled).await.unwrap();
  assert_eq!(state(&served, memory.lineage_id).await.0, Some(due + DAY));
  served.client.holidays_put("FR", 2090, &tabled).await.unwrap();
  served.client.memory_add(brain, &promise("Report", working("FR"))).await.unwrap();
  let outside = served.client.holidays_put("KR", 2091, &tabled).await;
  assert_eq!(refused(outside).0, 400);
}

#[tokio::test]
async fn an_organisations_memory_makes_no_promise() {
  let served = Served::new().await;
  let org = NewBrain {
    account_key: "company-a".to_owned(),
    agent_key: "unit-a".to_owned(),
    name: None,
    kind: Some(BrainKind::Org),
    listed: None,
  };
  let org = served.client.brain_add(&org).await.unwrap().id;
  let answer = served.client.memory_add(org, &promise("Water the plants", daily())).await;
  assert_eq!(refused(answer).0, 400);
}
