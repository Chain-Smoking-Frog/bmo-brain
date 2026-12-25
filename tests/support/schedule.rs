//! What the schedule tests read a schedule against: a world of holidays, signals and others' turns.

use std::collections::BTreeMap;

use bmo_brain::schedule::{
  Context, DayHoliday, Defaults, Due, Heard, Next, SourceTurn, Told, holiday, instant, local, next, settle,
};
use bmo_brain_client::{Edge, NearSource, Schedule, Signal};
use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};

pub const SEOUL: chrono_tz::Tz = chrono_tz::Asia::Seoul;

/// Holidays by date, signals by event, and another's turns.
#[derive(Default)]
pub struct World {
  /// Whether holidays are the country files' and not `holidays`.
  pub almanac: bool,
  pub holidays: Vec<NaiveDate>,
  /// The years whose holidays nobody confirmed.
  pub unconfirmed: Vec<i32>,
  pub heard: Vec<(String, Heard)>,
  pub source: Vec<i64>,
  /// Whether the source may still give turns once `source` runs out.
  pub source_open: bool,
  /// What was told and done, by the rule's place.
  pub told: BTreeMap<usize, Told>,
  pub done: BTreeMap<usize, i64>,
  /// What was read last, and when each signal told late rang, by the rule's place.
  pub cursor: Option<i64>,
  pub rang: BTreeMap<usize, BTreeMap<String, i64>>,
}

impl Context for World {
  fn lineage(&self) -> i64 {
    1
  }

  fn holiday(&self, country: &str, date: NaiveDate) -> DayHoliday {
    if self.almanac {
      return holiday(country, date, None).unwrap_or(DayHoliday {
        names: Vec::new(),
        confirmed: false,
      });
    }

    let names = self.holidays.contains(&date).then(|| "holiday".to_owned()).into_iter().collect();
    DayHoliday {
      names,
      confirmed: !self.unconfirmed.contains(&date.year()),
    }
  }

  fn heard(&self, signal: &Signal, from: i64) -> Vec<Heard> {
    let matching = self.heard.iter().filter(|(event, heard)| *event == signal.event && heard.at >= from);
    matching.map(|(_, heard)| heard.clone()).collect()
  }

  fn source_turn(&self, _: &NearSource, _: Edge, after: i64) -> SourceTurn {
    match self.source.iter().find(|at| **at > after) {
      Some(at) => SourceTurn::At(*at),
      None if self.source_open => SourceTurn::Waiting,
      None => SourceTurn::Ended,
    }
  }

  fn told(&self, rule: usize) -> Told {
    self.told.get(&rule).copied().unwrap_or_default()
  }

  fn cursor(&self) -> Option<i64> {
    self.cursor
  }

  fn rang(&self, rule: usize) -> BTreeMap<String, i64> {
    self.rang.get(&rule).cloned().unwrap_or_default()
  }

  fn done(&self, rule: usize) -> Option<i64> {
    self.done.get(&rule).copied()
  }
}

/// A moment of Seoul's clocks, written `2027-01-02 09:00`.
pub fn at(shown: &str) -> i64 {
  instant(
    SEOUL,
    chrono::NaiveDateTime::parse_from_str(shown, "%Y-%m-%d %H:%M").expect("a date and time"),
  )
}

pub fn date(shown: &str) -> NaiveDate {
  shown.parse().expect("a date")
}

/// The moment every schedule here is written: a Thursday.
pub fn written() -> i64 {
  at("2026-12-24 10:00")
}

pub fn settled(schedule: Value) -> Schedule {
  settled_at(schedule, written())
}

/// A schedule as written at `now`.
pub fn settled_at(schedule: Value, now: i64) -> Schedule {
  let schedule = serde_json::from_value(schedule).expect("the grammar");
  let defaults = Defaults {
    zone: "Asia/Seoul",
    country: Some("KR"),
  };
  settle(schedule, now, defaults).expect("a schedule")
}

/// A schedule of one rule.
pub fn ruled(rule: Value) -> Schedule {
  settled(json!({ "rules": [rule] }))
}

pub fn first(schedule: &Schedule, after: i64, world: &World) -> Next {
  next(schedule, after, world).expect("a readable schedule")
}

/// Up to `most` turns after `after`, each read from the one before it.
pub fn turns(schedule: &Schedule, after: i64, most: usize, world: &World) -> Vec<Due> {
  let mut found: Vec<Due> = Vec::new();
  let mut after = after;
  while found.len() < most {
    let Next::Due(due) = first(schedule, after, world) else { break };
    assert!(due.at > after, "a turn after the one before it");
    after = due.at;
    found.push(due);
  }

  found
}

/// The turns as Seoul's clocks show them.
pub fn shown(schedule: &Schedule, most: usize, world: &World) -> Vec<String> {
  let found = turns(schedule, written(), most, world);
  found
    .iter()
    .map(|due| local(SEOUL, due.at).format("%Y-%m-%d %H:%M").to_string())
    .collect()
}
