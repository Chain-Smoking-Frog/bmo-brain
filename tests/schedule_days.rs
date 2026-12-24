//! Which days and times a schedule takes: the calendar's ends, the lunisolar calendars, windows, clock changes
//! and the sun.

use bmo_brain::schedule::local;
use chrono::Timelike;
use serde_json::{Value, json};

use crate::support::schedule::{SEOUL, World, date, ruled, settled, shown, turns, written};

/// A yearly rule on these days at nine.
fn yearly(days: Value) -> Value {
  json!({ "every": { "unit": "year", "days": [days], "times": [{ "at": "09:00" }] } })
}

fn lunar(calendar: &str, month: u8, day: i8, leap: bool) -> Value {
  json!({ "lunar": { "calendar": calendar, "dates": [{ "month": month, "day": day, "leap": leap }] } })
}

/// The expected dates are the Korean and Chinese almanacs'.
#[test]
fn a_lunar_date_falls_where_the_almanac_puts_it() {
  let world = World::default();
  let chuseok = ruled(yearly(lunar("korean", 8, 15, false)));
  assert_eq!(shown(&chuseok, 3, &world), ["2027-09-15 09:00", "2028-10-03 09:00", "2029-09-22 09:00"]);

  // The two calendars read midnight in their own capitals, and in 2027 their new years are a day apart.
  assert_eq!(shown(&ruled(yearly(lunar("korean", 1, 1, false))), 1, &world), ["2027-02-07 09:00"]);
  assert_eq!(shown(&ruled(yearly(lunar("chinese", 1, 1, false))), 1, &world), ["2027-02-06 09:00"]);
  // The eve of the new year is the last day of the twelfth month, 29 or 30.
  assert_eq!(shown(&ruled(yearly(lunar("korean", 12, -1, false))), 1, &world), ["2027-02-06 09:00"]);
}

#[test]
fn a_leap_month_is_its_own_month() {
  let world = World::default();
  let from = |leap| {
    let mut rule = yearly(lunar("korean", 6, 1, leap));
    rule["start"] = json!("2025-01-01T00:00");
    let found = turns(&ruled(rule), crate::support::schedule::at("2025-01-01 00:00"), 1, &world);
    local(SEOUL, found[0].at).date()
  };

  assert_eq!(from(false), date("2025-06-25"));
  assert_eq!(from(true), date("2025-07-25"));
}

#[test]
fn a_day_the_month_lacks_is_its_last() {
  let world = World::default();
  let monthly = ruled(json!({ "every": { "unit": "month" }, "start": "2027-01-31T09:00" }));
  assert_eq!(shown(&monthly, 3, &world), ["2027-01-31 09:00", "2027-02-28 09:00", "2027-03-31 09:00"]);

  let leap_day = ruled(yearly(json!({ "yearDays": [{ "month": 2, "day": 29 }] })));
  assert_eq!(shown(&leap_day, 2, &world), ["2027-02-28 09:00", "2028-02-29 09:00"]);

  // A fifth Friday is not moved to a fourth: the month without one has no turn.
  let fifth = ruled(json!({
    "every": { "unit": "month", "days": [{ "nth": [{ "n": 5, "of": "friday" }] }], "times": [{ "at": "09:00" }] }
  }));
  assert_eq!(shown(&fifth, 2, &world), ["2027-01-29 09:00", "2027-04-30 09:00"]);
}

#[test]
fn the_last_working_day_passes_over_weekends_and_holidays() {
  let world = World {
    holidays: vec![date("2026-12-31")],
    ..World::default()
  };
  let last = ruled(json!({
    "every": { "unit": "month", "days": [{ "nth": [{ "n": -1, "of": "workday" }] }], "times": [{ "at": "09:00" }] }
  }));

  assert_eq!(shown(&last, 3, &world), ["2026-12-30 09:00", "2027-01-29 09:00", "2027-02-26 09:00"]);
}

#[test]
fn a_window_past_midnight_belongs_to_the_day_it_starts_on() {
  let nights = ruled(json!({ "every": {
    "unit": "week",
    "days": [{ "weekdays": ["friday"] }],
    "times": [{ "each": { "from": "23:00", "to": "01:00", "minutes": 60 } }]
  } }));

  assert_eq!(
    shown(&nights, 4, &World::default()),
    ["2026-12-25 23:00", "2026-12-26 00:00", "2026-12-26 01:00", "2027-01-01 23:00"]
  );
}

#[test]
fn a_skipped_hour_rings_after_the_jump_and_a_repeated_one_once() {
  let daily = |start: &str, time: &str| {
    settled(json!({
      "zone": "America/New_York",
      "rules": [{ "every": { "unit": "day", "times": [{ "at": time }] }, "start": start, "count": 2 }]
    }))
  };
  let utc = |schedule| {
    let found = turns(&schedule, written(), 3, &World::default());
    found
      .iter()
      .map(|due| local(chrono_tz::UTC, due.at).format("%m-%d %H:%M").to_string())
      .collect::<Vec<_>>()
  };

  assert_eq!(utc(daily("2027-03-14T00:00", "02:30")), ["03-14 07:30", "03-15 06:30"]);
  assert_eq!(utc(daily("2027-11-07T00:00", "01:30")), ["11-07 05:30", "11-08 06:30"]);
}

#[test]
fn the_sun_rises_on_the_local_date() {
  let sunrise = settled(json!({
    "place": { "lat": 37.57, "lon": 126.98 },
    "rules": [{ "every": { "unit": "day", "times": [{ "sun": { "event": "rise", "offset": -10 } }] },
                "start": "2027-06-21T00:00" }]
  }));
  let found = turns(&sunrise, written(), 1, &World::default());
  let shown = local(SEOUL, found[0].at);

  // Seoul's sun rises at 05:11 on the longest day.
  assert_eq!(shown.date(), date("2027-06-21"));
  assert!((shown.hour() * 60 + shown.minute()).abs_diff(5 * 60 + 1) <= 3, "{shown}");
}

#[test]
fn any_time_of_a_window_is_drawn_once_for_each_day() {
  let some =
    ruled(json!({ "every": { "unit": "day", "times": [{ "any": { "from": "13:00", "to": "15:00" } }] } }));
  let drawn = shown(&some, 5, &World::default());

  assert_eq!(drawn, shown(&some, 5, &World::default()));
  assert!(drawn.iter().all(|turn| ("13:00".."15:00").contains(&&turn[11..])), "{drawn:?}");
  assert!(drawn.windows(2).any(|pair| pair[0][11..] != pair[1][11..]), "{drawn:?}");
}
