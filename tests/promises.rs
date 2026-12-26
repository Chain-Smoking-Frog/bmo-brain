//! The promises people make, each as a schedule with the turns it must ring at. The expected turns are read
//! off the calendar and the almanacs, on Seoul's clocks; a turn written `13:00~15:00` rings somewhere within.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain::schedule::{Heard, Next, Told, local, read};
use serde::Deserialize;
use serde_json::Value;

use crate::support::schedule::{SEOUL, World, at, first, settled_at, turns};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Promise {
  category: String,
  promise: String,
  schedule: Value,
  #[serde(default)]
  written: Option<String>,
  #[serde(default)]
  world: Facts,
  turns: Vec<String>,
  then: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Facts {
  heard: Vec<(String, String)>,
  source: Vec<String>,
  source_open: bool,
  told: BTreeMap<usize, (String, u32)>,
  done: BTreeMap<usize, String>,
}

impl Facts {
  fn world(&self) -> World {
    let heard = self.heard.iter().enumerate().map(|(index, (event, when))| {
      (
        event.clone(),
        Heard {
          id: format!("s{index}"),
          at: at(when),
          happened: at(when),
          came: at(when),
          earliest: None,
          held: false,
          judged_by: Default::default(),
          heard_at: at(when),
          unread: None,
        },
      )
    });
    let told = self.told.iter().map(|(rule, (last, count))| {
      (
        *rule,
        Told {
          last: Some(at(last)),
          count: *count,
        },
      )
    });
    World {
      almanac: true,
      heard: heard.collect(),
      source: self.source.iter().map(|when| at(when)).collect(),
      source_open: self.source_open,
      told: told.collect(),
      done: self.done.iter().map(|(rule, when)| (*rule, at(when))).collect(),
      ..World::default()
    }
  }
}

fn rings_as(expected: &str, rang: &str) -> bool {
  match expected.split_once('~') {
    Some((from, to)) => {
      let (date, from) = from.split_at(11);
      rang.starts_with(date) && (from..=to).contains(&&rang[11..])
    }
    None => expected == rang,
  }
}

fn standing(next: &Next) -> &'static str {
  match next {
    Next::Due(_) => "more",
    Next::Waiting => "waiting",
    Next::Paused => "paused",
    Next::Ended => "ended",
    Next::Unfound => "unfound",
  }
}

#[test]
fn every_promise_is_held_and_rings_when_it_should() {
  let promises: Vec<Promise> =
    serde_json::from_str(include_str!("fixtures/promises.json")).expect("the promises");
  let mut wrong = Vec::new();
  let mut categories: BTreeMap<&str, usize> = BTreeMap::new();
  for promise in &promises {
    *categories.entry(&promise.category).or_default() += 1;
    let written = at(promise.written.as_deref().unwrap_or("2026-12-24 10:00"));
    let schedule = settled_at(promise.schedule.clone(), written);
    let world = promise.world.world();
    let found = turns(&schedule, written, promise.turns.len(), &world);
    let rang: Vec<String> = found
      .iter()
      .map(|due| local(SEOUL, due.at).format("%Y-%m-%d %H:%M").to_string())
      .collect();
    let last = found.last().map_or(written, |due| due.at);
    let then = standing(&first(&schedule, last, &world));
    let as_expected = rang.len() == promise.turns.len()
      && promise.turns.iter().zip(&rang).all(|(expected, rang)| rings_as(expected, rang))
      && then == promise.then;
    if !as_expected {
      wrong.push(format!("{}: {rang:?} then {then}", promise.promise));
    }

    // What is read back is what rings.
    let reading = read(&schedule, written, &world).expect("a reading");
    let read_at: Vec<i64> = reading.turns.iter().take(found.len()).map(|turn| turn.at).collect();
    let rung: Vec<i64> = found.iter().take(reading.turns.len()).map(|due| due.at).collect();
    assert_eq!(read_at, rung, "{}", promise.promise);
  }

  assert!(wrong.is_empty(), "{wrong:#?}");
  let thin: BTreeSet<_> = categories.iter().filter(|(_, count)| **count < 3).collect();
  assert!(thin.is_empty() && categories.len() == 11, "{categories:?}");
}
