//! How a schedule's rules become turns: together, counted, taken out, moved, and waiting on something.

use bmo_brain::schedule::{Defaults, Heard, HeldBack, HeldSignal, Name, Next, Told, held, local, settle};
use bmo_brain_client::Schedule;
use serde_json::{Value, json};

use crate::support::schedule::{
  SEOUL, World, at, date, first, ruled, settled, settled_at, shown, turns, written,
};

fn daily_at(time: &str) -> Value {
  json!({ "every": { "unit": "day", "times": [{ "at": time }] } })
}

fn heard(event: &str, id: &str, shown: &str) -> (String, Heard) {
  (
    event.to_owned(),
    Heard {
      id: id.to_owned(),
      at: at(shown),
      happened: at(shown),
      earliest: None,
      held: false,
      judged_by: Default::default(),
    },
  )
}

/// A signal told late, at `told`.
fn late(event: &str, id: &str, happened: &str, told: &str) -> (String, Heard) {
  let (event, heard) = heard(event, id, happened);
  let told = at(told);
  (
    event,
    Heard {
      at: told,
      earliest: Some(told),
      ..heard
    },
  )
}

/// What is held back of a schedule read up to `after`.
fn held_at(schedule: &Schedule, after: i64, world: &World) -> HeldBack {
  held(schedule, after, after, world).expect("a readable schedule")
}

/// A signal an earlier reading found held back, whose turn may ring from `earliest`.
fn held_back(event: &str, id: &str, happened: &str, earliest: &str) -> (String, Heard) {
  let (event, late) = late(event, id, happened, earliest);
  (event, Heard { held: true, ..late })
}

#[test]
fn rules_join_and_one_moment_rings_once() {
  let both = settled(json!({
    "rules": [daily_at("09:00"), { "at": ["2026-12-25T09:00", "2026-12-25T12:00"] }]
  }));

  assert_eq!(
    shown(&both, 3, &World::default()),
    ["2026-12-25 09:00", "2026-12-25 12:00", "2026-12-26 09:00"]
  );
}

#[test]
fn a_count_includes_the_turns_taken_out_and_until_is_the_last_moment() {
  let world = World::default();
  let mut three = daily_at("09:00");
  three["count"] = json!(3);
  let counted = settled(json!({ "rules": [three], "except": [{ "dates": ["2026-12-26"] }] }));
  assert_eq!(shown(&counted, 5, &world), ["2026-12-25 09:00", "2026-12-27 09:00"]);
  assert_eq!(first(&counted, at("2026-12-27 09:00"), &world), Next::Ended);

  let mut through = daily_at("09:00");
  through["until"] = json!("2026-12-26T09:00");
  assert_eq!(shown(&ruled(through), 5, &world), ["2026-12-25 09:00", "2026-12-26 09:00"]);
}

#[test]
fn a_turn_on_a_day_off_moves_to_a_working_day() {
  let world = World {
    holidays: vec![date("2027-01-01")],
    ..World::default()
  };
  let on_the_first = |shift: &str| {
    settled(json!({
      "rules": [{ "every": { "unit": "month", "days": [{ "monthDays": [1] }], "times": [{ "at": "09:00" }] } }],
      "shift": shift
    }))
  };

  // The first of January is a holiday; the first of May 2027 a Saturday.
  assert_eq!(shown(&on_the_first("before"), 2, &world), ["2026-12-31 09:00", "2027-02-01 09:00"]);
  assert_eq!(shown(&on_the_first("after"), 2, &world), ["2027-01-04 09:00", "2027-02-01 09:00"]);
}

#[test]
fn a_change_takes_out_or_moves_one_turn_wherever_it_goes() {
  let world = World::default();
  let changed = |changes: Value| settled(json!({ "rules": [daily_at("09:00")], "changes": changes }));
  let turn = |day: &str| at(&format!("{day} 09:00"));

  let skipped = changed(json!([{ "turn": turn("2026-12-26") }]));
  assert_eq!(shown(&skipped, 2, &world), ["2026-12-25 09:00", "2026-12-27 09:00"]);

  let earlier = changed(json!([{ "turn": turn("2027-03-01"), "to": "2026-12-25T07:00" }]));
  let found = turns(&earlier, written(), 2, &world);
  assert_eq!((found[0].at, &found[0].name), (at("2026-12-25 07:00"), &Name::At(turn("2027-03-01"))));
  assert_eq!(found[1].at, turn("2026-12-25"));

  let later = changed(json!([{ "turn": turn("2026-12-25"), "to": "2026-12-26T18:00" }]));
  assert_eq!(shown(&later, 2, &world), ["2026-12-26 09:00", "2026-12-26 18:00"]);
}

/// Those the weekend's shift brings to the same moment go with the turn they are known by.
#[test]
fn a_turn_taken_out_takes_those_shifted_onto_it() {
  let skipped = settled(json!({
    "rules": [daily_at("09:00")],
    "shift": "before",
    "changes": [{ "turn": at("2026-12-25 09:00") }]
  }));

  assert_eq!(shown(&skipped, 1, &World::default()), ["2026-12-28 09:00"]);
}

#[test]
fn added_turns_ring_beside_the_rules_and_after_them() {
  let added = settled(json!({
    "rules": [{ "at": ["2026-12-26T09:00"] }],
    "also": ["2026-12-25T09:00", "2027-08-01T09:00"]
  }));

  assert_eq!(
    shown(&added, 5, &World::default()),
    ["2026-12-25 09:00", "2026-12-26 09:00", "2027-08-01 09:00"]
  );
}

#[test]
fn a_change_takes_out_or_moves_an_added_turn() {
  let world = World::default();
  let changed = |changes: Value| {
    settled(json!({
      "rules": [{ "at": ["2026-12-26T09:00"] }],
      "also": ["2026-12-25T09:00", "2026-12-26T09:00"],
      "changes": changes
    }))
  };
  let (added, both) = (at("2026-12-25 09:00"), at("2026-12-26 09:00"));

  let skipped = changed(json!([{ "turn": added }, { "turn": both }]));
  assert_eq!(first(&skipped, written(), &world), Next::Ended);

  let moved = changed(json!([{ "turn": added, "to": "2026-12-27T10:00" }, { "turn": both }]));
  let found = turns(&moved, written(), 2, &world);
  assert_eq!(found.len(), 1);
  assert_eq!((found[0].at, &found[0].name), (at("2026-12-27 10:00"), &Name::At(added)));
  let Next::Due(due) = first(&moved, added, &world) else {
    panic!("the moved turn is lost")
  };
  assert_eq!(due.at, at("2026-12-27 10:00"));
}

/// The last listed date is over before the working day its turn moved to.
#[test]
fn a_turn_moved_past_the_last_listed_date_still_rings() {
  let listed =
    json!({ "unit": "day", "days": [{ "dates": ["2027-02-06"] }], "times": [{ "at": "09:00" }] });
  let moved = settled(json!({ "rules": [{ "every": listed }], "shift": "after" }));
  let holidays = ["2027-02-08", "2027-02-09"].map(date).to_vec();
  let world = World {
    holidays,
    ..World::default()
  };

  let Next::Due(due) = first(&moved, at("2027-02-08 12:00"), &world) else {
    panic!("the moved turn")
  };
  assert_eq!(due.at, at("2027-02-10 09:00"));
}

#[test]
fn every_other_week_counts_whole_weeks() {
  let fortnight = ruled(json!({ "every": {
    "n": 2, "unit": "week", "days": [{ "weekdays": ["monday", "friday"] }], "times": [{ "at": "09:00" }]
  } }));

  assert_eq!(
    shown(&fortnight, 3, &World::default()),
    ["2026-12-25 09:00", "2027-01-04 09:00", "2027-01-08 09:00"]
  );
}

#[test]
fn minutes_are_elapsed_time_on_the_days_allowed() {
  let often = ruled(json!({ "every": { "n": 90, "unit": "minute", "days": [{ "kinds": ["weekend"] }] } }));

  assert_eq!(
    shown(&often, 3, &World::default()),
    ["2026-12-26 01:00", "2026-12-26 02:30", "2026-12-26 04:00"]
  );
}

#[test]
fn a_turn_counted_from_done_is_counted_again_once_it_is_done() {
  let after = ruled(json!({ "every": { "n": 3, "unit": "day", "from": "done" }, "count": 3 }));
  let mut world = World::default();
  // Before anything is done each turn is counted from the one before it.
  assert_eq!(shown(&after, 5, &world), ["2026-12-27 10:00", "2026-12-30 10:00", "2027-01-02 10:00"]);

  world.told = [(
    0,
    Told {
      last: Some(at("2026-12-27 10:00")),
      count: 1,
    },
  )]
  .into();
  world.done = [(0, at("2026-12-28 18:00"))].into();
  let Next::Due(due) = first(&after, at("2026-12-28 18:00"), &world) else {
    panic!("a turn")
  };
  assert_eq!(due.at, at("2026-12-31 18:00"));

  world.told.entry(0).and_modify(|told| told.count = 3);
  assert_eq!(first(&after, at("2026-12-31 18:00"), &world), Next::Ended);
}

/// Written now, neither the moment of writing nor a turn of the count is lost to it.
#[test]
fn a_counted_rule_rings_as_often_as_it_says() {
  let world = World::default();
  let hourly = ruled(json!({ "every": { "n": 3, "unit": "hour" }, "count": 3 }));
  assert_eq!(shown(&hourly, 5, &world), ["2026-12-24 13:00", "2026-12-24 16:00", "2026-12-24 19:00"]);

  let daily = ruled(json!({ "every": { "unit": "day" }, "count": 2 }));
  assert_eq!(shown(&daily, 5, &world), ["2026-12-25 10:00", "2026-12-26 10:00"]);
}

/// The count's last turn stands far past the first stretch a reading looks through.
#[test]
fn a_counted_turn_far_ahead_is_still_to_come() {
  let world = World::default();
  let spaced = ruled(json!({ "every": { "n": 5, "unit": "day" }, "count": 3 }));
  assert_eq!(shown(&spaced, 5, &world), ["2026-12-29 10:00", "2027-01-03 10:00", "2027-01-08 10:00"]);
  assert_eq!(first(&spaced, at("2027-01-08 10:00"), &world), Next::Ended);

  let listed = ruled(json!({ "at": ["2027-08-01T09:00"], "count": 1 }));
  assert_eq!(shown(&listed, 2, &world), ["2027-08-01 09:00"]);

  let offset = ruled(json!({ "on": { "event": "deployed", "offset": { "days": 10 } }, "count": 1 }));
  let world = World {
    heard: vec![heard("deployed", "s1", "2026-12-25 09:00")],
    ..World::default()
  };
  assert_eq!(shown(&offset, 2, &world), ["2027-01-04 09:00"]);
}

/// Another rule's tellings neither move a chain's base nor use up its count.
#[test]
fn a_chain_is_counted_from_its_own_turns_beside_another_rule() {
  let both = settled(json!({ "rules": [
    daily_at("09:00"),
    { "every": { "n": 3, "unit": "day", "from": "done", "times": [{ "at": "18:00" }] }, "count": 2 }
  ] }));
  let mut world = World::default();
  let found = turns(&both, written(), 3, &world);
  assert_eq!(
    found.iter().map(|due| due.at).collect::<Vec<_>>(),
    [at("2026-12-25 09:00"), at("2026-12-26 09:00"), at("2026-12-27 09:00")]
  );
  assert_eq!(found[0].rules, [0].into());

  world.told = [(
    0,
    Told {
      last: Some(at("2026-12-27 09:00")),
      count: 3,
    },
  )]
  .into();
  let Next::Due(due) = first(&both, at("2026-12-27 09:00"), &world) else {
    panic!("a turn")
  };
  assert_eq!((due.at, due.rules), (at("2026-12-27 18:00"), [1].into()));
}

#[test]
fn a_window_past_midnight_is_taken_out_and_moved_with_its_day() {
  let nights = |acting: (&str, Value)| {
    let mut schedule = json!({ "rules": [{ "every": {
      "unit": "week",
      "days": [{ "weekdays": ["friday"] }],
      "times": [{ "each": { "from": "23:00", "to": "00:00", "minutes": 60 } }]
    } }] });
    schedule[acting.0] = acting.1;
    settled(schedule)
  };
  let world = World {
    holidays: vec![date("2026-12-25")],
    ..World::default()
  };

  let excepted = nights(("except", json!([{ "dates": ["2026-12-25"] }])));
  assert_eq!(shown(&excepted, 2, &world), ["2027-01-01 23:00", "2027-01-02 00:00"]);
  let moved = nights(("shift", json!("before")));
  assert_eq!(shown(&moved, 2, &world), ["2026-12-24 23:00", "2026-12-25 00:00"]);
}

#[test]
fn a_turn_beside_another_follows_it_and_waits_while_it_may_still_come() {
  let before = ruled(json!({ "near": { "of": { "memory": 7 }, "offset": { "hours": -1 } } }));
  let mut world = World {
    source: vec![at("2026-12-28 15:00")],
    source_open: true,
    ..World::default()
  };
  assert_eq!(shown(&before, 2, &world), ["2026-12-28 14:00"]);
  assert_eq!(first(&before, at("2026-12-28 14:00"), &world), Next::Waiting);

  world.source_open = false;
  assert_eq!(first(&before, at("2026-12-28 14:00"), &world), Next::Ended);
}

#[test]
fn a_signal_in_time_leaves_no_deadline() {
  let either = ruled(json!({ "on": { "event": "spoken", "by": "2026-12-28T09:00" } }));
  let mut world = World::default();
  let deadline = turns(&either, written(), 3, &world);
  assert_eq!(
    deadline.iter().map(|due| due.name.clone()).collect::<Vec<_>>(),
    [Name::Deadline(at("2026-12-28 09:00"))]
  );

  world.heard = vec![heard("spoken", "s1", "2026-12-25 11:00")];
  let found = turns(&either, written(), 3, &world);
  assert_eq!((found.len(), &found[0].name), (1, &Name::Signal("s1".to_owned())));
  assert_eq!(first(&either, found[0].at, &world), Next::Ended);
}

#[test]
fn a_signal_is_waited_for_once_or_each_time() {
  let mut world = World::default();
  let once = ruled(json!({ "on": { "event": "deployed", "offset": { "minutes": 5 } } }));
  let each = ruled(json!({ "on": { "event": "deployed", "each": true } }));
  assert_eq!(first(&once, written(), &world), Next::Waiting);

  // One heard before the promise was written is not its own.
  world.heard = vec![
    heard("deployed", "s0", "2026-12-24 09:00"),
    heard("deployed", "s1", "2026-12-25 09:00"),
    heard("deployed", "s2", "2026-12-26 09:00"),
  ];
  assert_eq!(shown(&once, 3, &world), ["2026-12-25 09:05"]);
  assert_eq!(shown(&each, 3, &world), ["2026-12-25 09:00", "2026-12-26 09:00"]);
  assert_eq!(first(&each, at("2026-12-26 09:00"), &world), Next::Waiting);
}

#[test]
fn all_of_several_signals_ring_once_the_last_is_heard() {
  let both = ruled(json!({ "on": { "all": [{ "event": "deployed" }, { "event": "job-ended" }] } }));
  let mut world = World {
    heard: vec![heard("deployed", "s1", "2026-12-25 09:00")],
    ..World::default()
  };
  assert_eq!(first(&both, written(), &world), Next::Waiting);

  world.heard.push(heard("job-ended", "s2", "2026-12-27 09:00"));
  assert_eq!(shown(&both, 3, &world), ["2026-12-27 09:00"]);
}

#[test]
fn a_turn_is_passed_over_where_what_it_waits_against_happened() {
  let unless = settled(json!({ "rules": [daily_at("09:00")], "unless": [{ "event": "spoken" }] }));
  let world = World {
    heard: vec![heard("spoken", "s1", "2026-12-24 12:00")],
    ..World::default()
  };

  assert_eq!(shown(&unless, 2, &world), ["2026-12-26 09:00", "2026-12-27 09:00"]);
}

#[test]
fn a_pause_holds_turns_back_until_its_end() {
  let paused = |pause: Value| settled(json!({ "rules": [daily_at("09:00")], "paused": pause }));
  let world = World::default();

  assert_eq!(first(&paused(json!({})), written(), &world), Next::Paused);
  assert_eq!(shown(&paused(json!({ "until": "2027-01-05T09:00" })), 1, &world), ["2027-01-05 09:00"]);
}

/// A rule waiting on `on`, in a pause until noon of the 25th.
fn paused_to_noon(on: Value) -> Schedule {
  settled(json!({ "rules": [{ "on": on }], "paused": { "until": "2026-12-25T12:00" } }))
}

fn world_of(heard: Vec<(String, Heard)>) -> World {
  World {
    heard,
    ..World::default()
  }
}

#[test]
fn a_signal_told_late_in_a_pause_rings_once_as_the_pause_ends() {
  let day = |time: &str| format!("2026-12-25 {time}");
  // Its offset over as it is told, over later in the pause, and over past its end.
  for (told, minutes, rung) in [("11:50", 30, "12:00"), ("10:00", 180, "12:00"), ("10:00", 300, "13:00")] {
    for each in [true, false] {
      let on = json!({ "event": "deployed", "each": each, "offset": { "minutes": minutes } });
      let schedule = paused_to_noon(on);
      let world = world_of(vec![late("deployed", "s1", &day("08:00"), &day(told))]);
      assert_eq!(shown(&schedule, 3, &world), [day(rung)], "told {told}, each: {each}");
    }
  }
}

#[test]
fn signals_told_late_in_one_pause_are_one_turn() {
  let world = world_of(vec![
    late("deployed", "s1", "2026-12-25 08:00", "2026-12-25 10:00"),
    late("deployed", "s2", "2026-12-25 07:00", "2026-12-25 11:00"),
  ]);

  for each in [true, false] {
    let schedule = paused_to_noon(json!({ "event": "deployed", "each": each }));
    assert_eq!(shown(&schedule, 3, &world), ["2026-12-25 12:00"], "each: {each}");
  }
}

#[test]
fn a_late_signal_rings_after_a_pause_its_rule_let_a_turn_go_by_in() {
  let noon = at("2026-12-25 12:00");
  let signal = |id: &str| Name::Signal(id.to_owned());
  let told_late = || late("deployed", "late", "2026-12-25 08:00", "2026-12-25 11:30");
  let in_time = heard("deployed", "s1", "2026-12-25 09:00");
  let ended = heard("job-ended", "s2", "2026-12-25 10:00");
  let both = json!({ "all": [{ "event": "deployed" }, { "event": "job-ended" }] });
  let cases = [
    (json!({ "event": "deployed" }), vec![in_time.clone(), told_late()], "late"),
    (json!({ "event": "deployed", "by": "2026-12-25T09:00" }), vec![told_late()], "late"),
    (both.clone(), vec![in_time.clone(), ended.clone(), told_late()], "late+s2"),
    (both.clone(), vec![ended, told_late()], "late+s2"),
  ];
  for (on, heard, name) in cases {
    let schedule = paused_to_noon(on.clone());
    let world = world_of(heard);
    let found = turns(&schedule, written(), 3, &world);
    let found: Vec<_> = found.into_iter().map(|due| (due.at, due.name)).collect();
    assert_eq!(found, [(noon, signal(name))], "{on}");
    assert_eq!(first(&schedule, noon, &world), Next::Ended, "{on}");
  }

  let mut rang = world_of(vec![in_time, told_late()]);
  let last = Some(at("2026-12-24 12:00"));
  rang.told.insert(0, Told { last, count: 1 });
  assert_eq!(first(&paused_to_noon(json!({ "event": "deployed" })), written(), &rang), Next::Ended);
  assert_eq!(first(&paused_to_noon(both), written(), &world_of(vec![told_late()])), Next::Waiting);
}

#[test]
fn a_change_of_the_turn_as_a_pause_ends_leaves_the_signal_held_back() {
  let noon = at("2026-12-25 12:00");
  let signal = |moment: i64| (moment, Name::Signal("s1".to_owned()), vec![1]);
  let clock = |moment: i64, turn: i64| (moment, Name::At(turn), vec![0]);
  let (later, tomorrow) = (at("2026-12-25 15:00"), at("2026-12-26 12:00"));
  let changes = [
    (json!({ "turn": noon }), vec![signal(noon), clock(tomorrow, tomorrow)]),
    (
      json!({ "turn": noon, "to": "2026-12-25T15:00" }),
      vec![signal(noon), clock(later, noon)],
    ),
  ];
  for (change, expected) in changes {
    for (told, minutes) in [("10:00", 0), ("11:50", 30)] {
      for each in [true, false] {
        let on = json!({ "event": "deployed", "each": each, "offset": { "minutes": minutes } });
        let schedule = settled(json!({
          "rules": [daily_at("12:00"), { "on": on }],
          "paused": { "until": "2026-12-25T12:00" },
          "changes": [change]
        }));
        let world =
          world_of(vec![late("deployed", "s1", "2026-12-25 08:00", &format!("2026-12-25 {told}"))]);
        let found: Vec<_> = turns(&schedule, written(), 2, &world)
          .into_iter()
          .map(|due| (due.at, due.name, due.rules.into_iter().collect::<Vec<_>>()))
          .collect();
        assert_eq!(found, expected, "{change}, told {told}, each: {each}");
      }
    }
  }
}

/// A signal's turn stands `offset` after it happened, where `shift` puts that, or where that is over as it is told or
/// as its pause ends, on the first working day from then; `offset` after the telling where that rings sooner. The 25th
/// is a Friday.
#[test]
fn a_signal_told_late_rings_once_wherever_shift_puts_its_turn() {
  let (friday, saturday, sunday) = ("2026-12-25", "2026-12-26", "2026-12-27");
  let monday = |time: &str| format!("2026-12-28 {time}");
  // The shift, the days after it, when it happened, when it was told, the end of a pause and when it rings.
  let cases = [
    (
      "after",
      0,
      (saturday, "08:00"),
      (saturday, "08:30"),
      Some((saturday, "12:00")),
      monday("08:00"),
    ),
    (
      "after",
      0,
      (friday, "08:00"),
      (friday, "10:00"),
      Some((saturday, "12:00")),
      monday("12:00"),
    ),
    (
      "after",
      0,
      (saturday, "14:00"),
      (saturday, "15:00"),
      Some((sunday, "10:00")),
      monday("14:00"),
    ),
    ("after", 2, ("2026-12-24", "14:00"), (sunday, "10:00"), None, monday("14:00")),
    ("after", 0, (saturday, "14:00"), (sunday, "10:00"), None, monday("10:00")),
    (
      "before",
      0,
      (friday, "08:00"),
      (friday, "10:00"),
      Some((saturday, "12:00")),
      monday("12:00"),
    ),
    (
      "before",
      3,
      ("2026-12-24", "20:00"),
      (friday, "10:00"),
      Some((saturday, "12:00")),
      monday("10:00"),
    ),
    ("before", 3, ("2026-12-24", "08:00"), (friday, "10:00"), None, format!("{friday} 10:00")),
    ("before", 0, (friday, "08:00"), (saturday, "10:00"), None, monday("10:00")),
  ];
  let written = at("2026-12-24 06:00");
  for (shift, days, happened, told, ends, rung) in cases {
    for each in [true, false] {
      let case =
        format!("{shift}, {days} days after {happened:?}, told {told:?}, pause {ends:?}, each: {each}");
      let on = json!({ "event": "deployed", "each": each, "offset": { "days": days } });
      let mut value = json!({ "rules": [{ "on": on }], "shift": shift });
      if let Some((day, time)) = ends {
        value["paused"] = json!({ "until": format!("{day}T{time}") });
      }
      let schedule = settled_at(value, written);
      let clock = |(day, time): (&str, &str)| format!("{day} {time}");
      let signal = late("deployed", "s1", &clock(happened), &clock(told));
      let found: Vec<_> =
        turns(&schedule, written, 3, &world_of(vec![signal])).iter().map(|due| due.at).collect();
      assert_eq!(found, [at(&rung)], "{case}");
    }
  }
}

/// So a pause set before then finds it.
#[test]
fn a_signal_told_late_is_held_back_until_its_turn_has_rung() {
  for each in [true, false] {
    let on = json!({ "event": "deployed", "each": each, "offset": { "hours": 6 } });
    let schedule = ruled(json!({ "on": on }));
    let world = world_of(vec![late("deployed", "s1", "2026-12-25 08:00", "2026-12-25 10:00")]);
    let ids = |clock: &str| held_at(&schedule, at(&format!("2026-12-25 {clock}")), &world).len();

    assert_eq!(shown(&schedule, 3, &world), ["2026-12-25 14:00"], "each: {each}");
    assert_eq!((ids("13:59"), ids("14:00")), (1, 0), "each: {each}");
  }
}

#[test]
fn a_signal_whose_turn_waits_for_a_working_day_is_held_back_until_it_rings() {
  for paused in [true, false] {
    let mut value = json!({ "rules": [{ "on": { "event": "deployed" } }], "shift": "after" });
    if paused {
      value["paused"] = json!({ "until": "2026-12-26T12:00" });
    }
    let schedule = settled(value);
    let world = world_of(vec![late("deployed", "s1", "2026-12-25 08:00", "2026-12-26 10:00")]);
    let ids = |after: &str| held_at(&schedule, at(after), &world).len();

    let rung = "2026-12-28 10:00";
    assert_eq!(shown(&schedule, 3, &world), [rung], "paused: {paused}");
    assert_eq!((ids("2026-12-28 09:00"), ids(rung)), (1, 0), "paused: {paused}");
  }
}

#[test]
fn a_change_of_a_clocks_turn_takes_the_deadline_at_that_moment_with_it() {
  let noon = at("2026-12-25 12:00");
  let on = json!({ "event": "deployed", "by": "2026-12-25T12:00" });
  let mut value = json!({ "rules": [daily_at("12:00"), { "on": on }] });
  assert_eq!(
    shown(&settled(value.clone()), 2, &World::default()),
    ["2026-12-24 12:00", "2026-12-25 12:00"]
  );
  value["changes"] = json!([{ "turn": noon }]);
  assert_eq!(shown(&settled(value), 2, &World::default()), ["2026-12-24 12:00", "2026-12-26 12:00"]);
}

/// An edit would otherwise ring it a day late.
#[test]
fn a_signal_told_late_whose_turn_except_drops_is_not_held_back() {
  for each in [true, false] {
    let schedule = settled(json!({
      "rules": [{ "on": { "event": "deployed", "each": each } }],
      "except": [{ "weekdays": ["friday"] }]
    }));
    let world = world_of(vec![late("deployed", "s1", "2026-12-24 08:00", "2026-12-25 10:00")]);
    assert!(shown(&schedule, 3, &world).is_empty(), "each: {each}");
    assert!(held_at(&schedule, written(), &world).is_empty(), "each: {each}");
  }
}

/// Told on the excluded Friday after another's ring took the reading past its turn, it rings where that turn was on
/// the Thursday, and never where it was on the Friday itself.
#[test]
fn except_drops_a_signal_told_late_by_the_day_of_its_own_turn_once_another_told_late_rang() {
  let schedule = settled(json!({
    "rules": [{ "on": { "event": "deployed", "each": true, "offset": { "hours": 1 } } }],
    "except": [{ "weekdays": ["friday"] }]
  }));
  let rang = at("2026-12-24 23:50");
  for (happened, rings) in [("2026-12-24 22:30", vec!["2026-12-25 00:20"]), ("2026-12-24 23:10", vec![])] {
    let mut world = world_of(vec![
      late("deployed", "before", "2026-12-24 20:00", "2026-12-24 23:50"),
      late("deployed", "after", happened, "2026-12-25 00:20"),
    ]);
    world.cursor = Some(rang);
    world.rang.insert(0, [("before".to_owned(), rang)].into());
    let ahead: Vec<_> = turns(&schedule, rang, 3, &world)
      .iter()
      .map(|due| local(SEOUL, due.at).format("%Y-%m-%d %H:%M").to_string())
      .collect();
    assert_eq!(ahead, rings, "{happened}");

    let kept: Vec<_> = rings
      .iter()
      .map(|_| HeldSignal(0, "after".to_owned(), ["after".to_owned()].into()))
      .collect();
    assert_eq!(held_at(&schedule, rang, &world).into_iter().collect::<Vec<_>>(), kept, "{happened}");
  }
}

/// The turns after noon of Saturday the 26th, a day of `except`, of a rule waiting on `on` an hour after what was
/// `heard`.
fn read_past(on: Value, heard: Vec<(String, Heard)>) -> Vec<String> {
  let mut on = on;
  on["offset"] = json!({ "hours": 1 });
  let schedule = settled(json!({
    "rules": [{ "on": on }],
    "except": [{ "weekdays": ["saturday"] }],
    "shift": "after"
  }));
  let noon = at("2026-12-26 12:00");
  let mut world = world_of(heard);
  world.cursor = Some(noon);
  let ahead = turns(&schedule, noon, 3, &world);
  ahead
    .iter()
    .map(|due| local(SEOUL, due.at).format("%Y-%m-%d %H:%M").to_string())
    .collect()
}

/// A signal held back just past midnight of the Saturday, and how it was judged.
fn overnight(happened: &str, own_day: bool) -> (String, Heard) {
  let (event, held) = held_back("deployed", "overnight", happened, "2026-12-26 00:01");
  let judged_by = own_day.then(|| held.id.clone()).into_iter().collect();
  (event, Heard { judged_by, ..held })
}

#[test]
fn a_signal_judged_by_the_day_of_its_own_turn_stays_so_wherever_the_reading_has_gone() {
  for each in [true, false] {
    for (own_day, rings) in [(true, vec!["2026-12-28 00:01"]), (false, vec![])] {
      let on = json!({ "event": "deployed", "each": each });
      let heard = vec![overnight("2026-12-25 22:31", own_day)];
      assert_eq!(read_past(on, heard), rings, "each: {each}, own day: {own_day}");
    }
  }
}

/// Read past in a pause or behind a telling still owed, it rings from then on, and never where the day of its own turn
/// was taken out before.
#[test]
fn a_signal_told_before_its_own_turn_is_judged_by_the_day_of_that_turn_until_it_is_over() {
  for each in [true, false] {
    let on = json!({ "event": "deployed", "each": each });
    for (happened, rings) in [("2026-12-25 22:31", vec!["2026-12-28 12:00"]), ("2026-12-25 23:05", vec![])]
    {
      let heard = vec![held_back("deployed", "ahead", happened, "2026-12-25 23:15")];
      assert_eq!(read_past(on.clone(), heard), rings, "each: {each}, {happened}");
    }

    let mut on = on;
    on["offset"] = json!({ "hours": 1 });
    let rules = json!({ "rules": [{ "on": on }], "except": [{ "weekdays": ["saturday"] }] });
    let world = world_of(vec![late("deployed", "ahead", "2026-12-25 22:31", "2026-12-25 23:15")]);
    let kept = |read: &str| {
      let held = held(&settled(rules.clone()), at("2026-12-25 23:15"), at(read), &world).unwrap();
      held
        .into_iter()
        .map(|HeldSignal(.., judged_by)| !judged_by.is_empty())
        .collect::<Vec<_>>()
    };
    assert_eq!(
      (kept("2026-12-25 23:30"), kept("2026-12-26 12:00")),
      (vec![false], vec![true]),
      "each: {each}"
    );
  }
}

#[test]
fn signals_waited_for_together_are_judged_by_the_day_of_the_last_of_their_own_turns() {
  let monday = vec!["2026-12-28 00:01"];
  for (other, rings) in [("21:00", monday.clone()), ("22:45", monday), ("23:30", vec![])] {
    let both = json!({ "all": [{ "event": "deployed" }, { "event": "job-ended" }] });
    let told = vec![
      overnight("2026-12-25 22:31", true),
      heard("job-ended", "in time", &format!("2026-12-25 {other}")),
    ];
    assert_eq!(read_past(both, told), rings, "the other at {other}");
  }
}

/// Those that ring for the rule without the one held back let their turn go by on a day of `except`, and moved on from
/// there it would be on that day still: the one held back rings at its own.
#[test]
fn a_signal_held_back_rings_where_the_turn_of_the_others_went_by_on_a_day_of_except() {
  let both =
    json!({ "all": [{ "event": "deployed" }, { "event": "merged" }], "offset": { "minutes": 10 } });
  let schedule = settled(json!({
    "rules": [{ "on": both }], "except": [{ "weekdays": ["sunday"] }], "shift": "after"
  }));
  let written_anew = "2026-12-27 08:43";
  let mut world = world_of(vec![
    heard("deployed", "in time", written_anew),
    held_back("deployed", "held back", written_anew, "2026-12-26 16:29"),
    heard("merged", "last", written_anew),
  ]);
  let read = at("2026-12-27 15:04");
  world.cursor = Some(read);

  let found = turns(&schedule, read, 3, &world);
  assert_eq!(found.iter().map(|due| due.at).collect::<Vec<_>>(), [at("2026-12-28 16:39")]);
}

/// Of those a judged signal may ring beside, the soonest is taken, though it is the one that rings by its judged day.
#[test]
fn signals_waited_for_together_ring_as_soon_as_any_of_them_may() {
  let schedule = settled(json!({
    "rules": [{ "on": { "all": [{ "event": "deployed" }, { "event": "merged" }] } }],
    "except": [{ "weekdays": ["saturday"] }],
    "shift": "after"
  }));
  let judged = |event: &str, id: &str, happened: &str, told: &str| {
    let (event, held) = held_back(event, id, happened, told);
    let judged_by = [id.to_owned()].into();
    (event, Heard { judged_by, ..held })
  };
  let mut world = world_of(vec![
    judged("deployed", "overnight", "2026-12-25 15:55", "2026-12-26 00:11"),
    heard("merged", "in time", "2026-12-24 18:46"),
    judged("merged", "read past", "2026-12-24 04:21", "2026-12-25 23:57"),
  ]);
  let read = at("2026-12-27 11:42");
  world.cursor = Some(read);

  let found = turns(&schedule, read, 1, &world);
  assert_eq!(found[0].at, at("2026-12-28 00:11"));
}

/// `Store::prune_signals` finds a signal by the array it stands in.
#[test]
fn a_signal_held_back_is_stored_as_an_array_and_read_without_how_it_was_judged() {
  let read: HeldBack =
    serde_json::from_value(json!([[0, "s1"], [1, "s2", ["s3"]]])).expect("signals held back");
  let expected = [(0, "s1", vec![]), (1, "s2", vec!["s3".to_owned()])];
  assert_eq!(
    read,
    expected
      .map(|(rule, id, by)| HeldSignal(rule, id.to_owned(), by.into_iter().collect()))
      .into()
  );
  assert_eq!(serde_json::to_value(&read).unwrap(), json!([[0, "s1", []], [1, "s2", ["s3"]]]));
}

/// What a promise `near` it counts from.
#[test]
fn a_rule_that_rang_once_gives_the_turn_it_rang() {
  let once = settled(json!({ "rules": [{ "on": { "event": "deployed" } }], "shift": "after" }));
  let monday = at("2026-12-28 10:00");
  let mut world = world_of(vec![heard("deployed", "s1", "2026-12-26 14:00")]);
  let last = Some(monday);
  world.told.insert(0, Told { last, count: 1 });

  let found = turns(&once, written(), 3, &world);
  assert_eq!(found.iter().map(|due| due.at).collect::<Vec<_>>(), [monday]);
}

#[test]
fn a_pause_moves_no_turn_of_a_signal_told_in_time_or_after_it() {
  let deployed = |each: bool| json!({ "event": "deployed", "each": each });
  let in_time = world_of(vec![heard("deployed", "s1", "2026-12-25 09:00")]);
  assert_eq!(first(&paused_to_noon(deployed(true)), written(), &in_time), Next::Waiting);
  assert_eq!(first(&paused_to_noon(deployed(false)), written(), &in_time), Next::Ended);

  let told_after = world_of(vec![late("deployed", "s1", "2026-12-25 08:00", "2026-12-25 12:30")]);
  let told_within = world_of(vec![late("deployed", "s1", "2026-12-25 08:00", "2026-12-25 10:30")]);
  for each in [true, false] {
    assert_eq!(shown(&paused_to_noon(deployed(each)), 3, &told_after), ["2026-12-25 12:30"]);
    let running = ruled(json!({ "on": deployed(each) }));
    assert_eq!(shown(&running, 3, &told_within), ["2026-12-25 10:30"]);
  }
}

#[test]
fn a_pause_ends_by_the_clocks_of_its_schedule() {
  let schedule = settled(json!({
    "rules": [{ "on": { "event": "deployed" }, "zone": "UTC" }],
    "paused": { "until": "2026-12-25T12:00" }
  }));
  let world = world_of(vec![late("deployed", "s1", "2026-12-25 08:00", "2026-12-25 10:30")]);

  assert_eq!(shown(&schedule, 3, &world), ["2026-12-25 12:00"]);
}

#[test]
fn a_signal_held_back_is_known_until_its_rule_rings() {
  let ids = |schedule: &Schedule, world: &World| -> Vec<String> {
    held_at(schedule, written(), world).into_iter().map(|HeldSignal(_, id, _)| id).collect()
  };
  let on = |each: bool| json!({ "event": "deployed", "each": each });
  let mut world = world_of(vec![
    heard("deployed", "in-time", "2026-12-25 09:00"),
    late("deployed", "within", "2026-12-25 08:00", "2026-12-25 10:30"),
    held_back("deployed", "before", "2026-12-25 08:00", "2026-12-25 11:00"),
    late("deployed", "after", "2026-12-25 08:00", "2026-12-25 12:30"),
  ]);
  let endless = settled(json!({ "rules": [{ "on": on(true) }], "paused": {} }));
  let running = |each: bool| ruled(json!({ "on": on(each) }));

  assert_eq!(ids(&paused_to_noon(on(false)), &world), ["before", "within"]);
  assert_eq!(ids(&endless, &world), ["before"]);
  assert_eq!(ids(&running(true), &world), ["after", "before", "within"]);
  // One of a set the rest of which is still to come.
  let both = json!({ "all": [{ "event": "deployed" }, { "event": "job-ended" }] });
  let both = paused_to_noon(both);
  assert_eq!(ids(&both, &world), ["before", "within"]);
  let evening = at("2026-12-25 18:00");
  assert_eq!(held_at(&both, evening, &world).len(), 2, "its turn is not known yet");
  assert!(held_at(&paused_to_noon(on(true)), evening, &world).is_empty());
  let bounded = settled(json!({
    "rules": [{ "on": on(true), "until": "2026-12-25T10:45" }],
    "paused": { "until": "2026-12-25T12:00" }
  }));
  assert_eq!(ids(&bounded, &world), ["within"]);

  // Its pause lifted, it rings from the soonest it may, though its rule let a turn go by before.
  world.heard.retain(|(_, heard)| ["in-time", "before"].contains(&heard.id.as_str()));
  for each in [true, false] {
    let found = turns(&running(each), at("2026-12-25 10:59"), 3, &world);
    let found: Vec<_> = found.into_iter().map(|due| (due.at, due.name)).collect();
    assert_eq!(found, [(at("2026-12-25 11:00"), Name::Signal("before".to_owned()))], "each: {each}");
  }

  let last = Some(at("2026-12-25 11:00"));
  world.told.insert(0, Told { last, count: 1 });
  assert!(ids(&running(false), &world).is_empty());
  assert_eq!(ids(&running(true), &world), ["before"]);
}

#[test]
fn a_year_of_holidays_nobody_confirmed_marks_the_turn() {
  let world = World {
    unconfirmed: vec![2027],
    ..World::default()
  };
  let working = ruled(json!({ "every": { "unit": "day", "days": [{ "kinds": ["workday"] }] } }));
  let found = turns(&working, at("2026-12-30 10:00"), 2, &world);

  assert_eq!(found.iter().map(|due| due.unconfirmed).collect::<Vec<_>>(), [false, true]);
}

#[test]
fn a_schedule_nothing_can_meet_is_said_to_be_unfound_and_not_ended() {
  let never = settled(
    json!({ "rules": [daily_at("09:00")], "except": [{ "range": { "from": "2000-01-01", "to": "2500-01-01" } }] }),
  );

  assert_eq!(first(&never, written(), &World::default()), Next::Unfound);
}

#[test]
fn a_span_from_now_is_stored_as_its_moment() {
  let soon = ruled(json!({ "in": { "days": 1, "hours": 2 } }));

  assert_eq!(soon.rules[0].after, None);
  assert_eq!(shown(&soon, 2, &World::default()), ["2026-12-25 12:00"]);

  // The second 01:30 of the night the clocks go back has no name of its own on that zone's clocks.
  let repeated =
    bmo_brain::schedule::instant(chrono_tz::UTC, "2027-11-07T06:30:00".parse().expect("a time"));
  let written: Schedule =
    serde_json::from_value(json!({ "rules": [{ "in": { "hours": 1 } }] })).expect("the grammar");
  let defaults = Defaults {
    zone: "America/New_York",
    country: None,
  };
  let settled = settle(written, repeated - 3_600_000, defaults).expect("a schedule");
  assert_eq!(turns(&settled, 0, 1, &World::default())[0].at, repeated);
  assert_eq!(local(SEOUL, repeated).to_string(), "2027-11-07 15:30:00");
}

#[test]
fn what_the_grammar_cannot_read_is_refused() {
  let parsed = |schedule: Value| serde_json::from_value::<Schedule>(schedule);
  assert!(parsed(json!({ "rules": [{ "at": [], "untill": "2027-01-01T00:00" }] })).is_err());
  assert!(parsed(json!({ "rules": [{ "every": { "unit": "day", "time": [] } }] })).is_err());

  let refused = |schedule: Value| {
    let defaults = Defaults {
      zone: "Asia/Seoul",
      country: None,
    };
    settle(parsed(schedule).expect("the grammar"), written(), defaults).expect_err("a refusal")
  };
  refused(json!({ "rules": [{}] }));
  refused(json!({ "rules": [{ "at": ["2027-01-01T09:00"], "in": { "days": 1 } }] }));
  refused(json!({ "rules": [{ "every": { "unit": "day" } }], "zone": "Mars/Olympus" }));
  refused(
    json!({ "rules": [{ "every": { "n": 4, "unit": "minute" } }], "condition": "the build is green" }),
  );
  refused(json!({ "rules": [{ "every": { "unit": "day", "times": [{ "sun": { "event": "set" } }] } }] }));
  // With no country, nothing can say which days are holidays.
  refused(json!({ "rules": [{ "every": { "unit": "day", "days": [{ "kinds": ["off"] }] } }] }));
}
