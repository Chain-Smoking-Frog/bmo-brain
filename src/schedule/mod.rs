//! A promise's schedule (`bmo_brain_client::Schedule`) read into turns. A turn has a name, the moment its rule
//! gave it, and rings at that moment unless `shift` or a change moves it. The rules' turns are taken together,
//! then `except`, `shift`, the turns that fell on one moment, `changes` and `also` act in that order.

mod check;
mod days;
mod rules;
mod times;

use std::collections::BTreeMap;
use std::fmt;

use bmo_brain_client::{Edge, NearSource, Rule, Schedule, Shift, Signal};
use chrono::NaiveDate;
use chrono_tz::Tz;

pub use check::{Defaults, check, reads_holidays, settle};
pub use times::{instant, local, machine_zone};

use days::Holidays;
use rules::{Reach, Turn};
use times::DAY_MS;

/// Why a schedule was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
  fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    out.write_str(&self.0)
  }
}

impl std::error::Error for Invalid {}

/// What a turn is known by, however it is moved.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
  /// The moment its rule gave it.
  At(i64),
  /// The signal, or signals, it rang for.
  Signal(String),
  /// The deadline that passed.
  Deadline(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
  pub name: Name,
  /// When it rings, in milliseconds since the epoch.
  pub at: i64,
  /// Whether it rests on a year of public holidays nobody confirmed.
  pub unconfirmed: bool,
}

/// What stands after a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
  Due(Due),
  /// Something has to happen first.
  Waiting,
  /// Held back until it is resumed.
  Paused,
  /// No turn will come.
  Ended,
  /// None was found as far as is looked, though the schedule has not ended.
  Unfound,
}

/// The public holidays of one date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayHoliday {
  /// The holidays the date is; none for an ordinary day.
  pub names: Vec<String>,
  /// Whether the year's holidays were confirmed.
  pub confirmed: bool,
}

/// A signal that was heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
  pub id: String,
  pub at: i64,
}

/// The next of another's turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTurn {
  At(i64),
  Waiting,
  Ended,
}

/// How often a schedule was told, and when last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Told {
  pub last: Option<i64>,
  pub count: u32,
}

/// What reading a schedule asks of the world around it.
pub trait Context {
  /// What tells this schedule's `any` times from another's.
  fn lineage(&self) -> i64;
  fn holiday(&self, country: &str, date: NaiveDate) -> DayHoliday;
  /// The signals matching `signal` heard at `from` or later, oldest first.
  fn heard(&self, signal: &Signal, from: i64) -> Vec<Heard>;
  /// The first turn after `after` of another's `edge`.
  fn source_turn(&self, of: &NearSource, edge: Edge, after: i64) -> SourceTurn;
  fn told(&self) -> Told;
  /// When the last turn was said to be done.
  fn done(&self) -> Option<i64>;
}

/// The farthest past `after` a turn is looked for.
const HORIZON: i64 = 200 * 366 * DAY_MS;

/// The most `shift` moves a turn, in either direction.
const SHIFT_REACH: i64 = 32 * DAY_MS;

/// One schedule being read.
struct Scan<'a> {
  schedule: &'a Schedule,
  context: &'a dyn Context,
  zone: Tz,
}

impl Scan<'_> {
  fn country(&self) -> &str {
    self.schedule.country.as_deref().unwrap_or_default()
  }

  fn zone_of(&self, rule: &Rule) -> Tz {
    rule.zone.as_deref().and_then(|name| name.parse().ok()).unwrap_or(self.zone)
  }

  /// Where a rule's turn rings once `except` and `shift` have acted; none where `except` drops it.
  fn placed(&self, turn: &Turn) -> Option<(i64, bool)> {
    let holidays = Holidays::new(self.context, self.country());
    let shown = times::local(turn.zone, turn.at);
    if days::any(&self.schedule.except, shown.date(), &holidays) {
      return None;
    }

    let at = match self.schedule.shift {
      Some(shift) if holidays.is_off(shown.date()) => {
        let date = days::working_day(shown.date(), shift == Shift::After, &holidays);
        times::instant(turn.zone, date.and_time(shown.time()))
      }
      _ => turn.at,
    };

    Some((at, turn.unconfirmed || holidays.take_unconfirmed()))
  }

  fn is_changed(&self, name: &Name) -> bool {
    matches!(name, Name::At(turn) if self.schedule.changes.iter().any(|change| change.turn == *turn))
  }

  /// The turns a change moved or `also` added that ring after `after`.
  fn set_by_hand(&self, after: i64) -> Option<Due> {
    let moved = self.schedule.changes.iter().filter_map(|change| {
      let at = times::instant(self.zone, change.to?.0);
      (at > after && self.gives(change.turn)).then_some(Due {
        name: Name::At(change.turn),
        at,
        unconfirmed: false,
      })
    });
    let added = self.schedule.also.iter().filter_map(|also| {
      let at = times::instant(self.zone, also.0);
      (at > after).then_some(Due {
        name: Name::At(at),
        at,
        unconfirmed: false,
      })
    });

    moved
      .chain(added)
      .min_by(|one, other| (one.at, &one.name).cmp(&(other.at, &other.name)))
  }

  /// Whether the rules give a turn of this name that `except` leaves.
  fn gives(&self, turn: i64) -> bool {
    let mut found = Vec::new();
    for (index, rule) in self.schedule.rules.iter().enumerate() {
      let before = turn.saturating_sub(1);
      rules::read(self, index, rule, before, (before, turn), &mut found);
    }

    found.iter().any(|found| found.name == Name::At(turn) && self.placed(found).is_some())
  }

  /// The first turn ringing after `after`, `unless` and a pause aside.
  fn first_after(&self, after: i64) -> Next {
    let margin = if self.schedule.shift.is_some() { SHIFT_REACH } else { 2 * DAY_MS };
    let by_hand = self.set_by_hand(after);
    // Turns by the moment they ring; those of one moment are one, under the least of their names.
    let mut ringing: BTreeMap<i64, (Name, bool)> = BTreeMap::new();
    let mut read_to = after.saturating_sub(margin);
    let mut width = margin + 2 * DAY_MS;
    let (found, reaches) = loop {
      let hi = read_to.max(after).saturating_add(width);
      let mut turns = Vec::new();
      let reaches: Vec<Reach> = self
        .schedule
        .rules
        .iter()
        .enumerate()
        .map(|(index, rule)| rules::read(self, index, rule, after, (read_to, hi), &mut turns))
        .collect();
      for turn in turns {
        let Some((at, unconfirmed)) = self.placed(&turn) else { continue };
        let entry = ringing.entry(at).or_insert_with(|| (turn.name.clone(), unconfirmed));
        entry.0 = entry.0.clone().min(turn.name);
        entry.1 |= unconfirmed;
      }

      read_to = hi;
      let more = reaches.contains(&Reach::More);
      // Past this moment a turn not yet read could still be shifted in front of one already read.
      let settled = if more { hi.saturating_sub(margin) } else { i64::MAX };
      let found = ringing
        .iter()
        .filter(|(at, (name, _))| **at > after && **at <= settled && !self.is_changed(name))
        .map(|(at, (name, unconfirmed))| Due {
          name: name.clone(),
          at: *at,
          unconfirmed: *unconfirmed,
        })
        .next();
      let beaten = by_hand.as_ref().is_some_and(|due| due.at <= settled);
      if found.is_some() || beaten || !more || hi.saturating_sub(after) > HORIZON {
        break (found, reaches);
      }

      width = width.saturating_mul(2);
    };

    match [found, by_hand].into_iter().flatten().min_by_key(|due| due.at) {
      Some(due) => Next::Due(due),
      None if reaches.iter().any(|reach| matches!(reach, Reach::More | Reach::Unfound)) => Next::Unfound,
      None if reaches.contains(&Reach::Waiting) => Next::Waiting,
      None => Next::Ended,
    }
  }
}

/// The first turn of a settled schedule that rings after `after`. A turn is passed over where a signal of
/// `unless` was heard since `after`, or since the turn passed over before it.
pub fn next(schedule: &Schedule, after: i64, context: &dyn Context) -> Result<Next, Invalid> {
  check(schedule)?;
  let zone = check::zone(schedule.zone.as_deref().unwrap_or_default())?;
  let scan = Scan {
    schedule,
    context,
    zone,
  };
  let mut after = after;
  if let Some(pause) = schedule.paused {
    let Some(until) = pause.until else { return Ok(Next::Paused) };
    // A turn at the very moment the pause ends rings.
    after = after.max(times::instant(zone, until.0) - 1);
  }

  loop {
    let found = scan.first_after(after);
    let Next::Due(due) = &found else { return Ok(found) };
    let stopped = schedule.unless.iter().any(|signal| {
      context
        .heard(signal, after.saturating_add(1))
        .first()
        .is_some_and(|heard| heard.at <= due.at)
    });
    if !stopped {
      return Ok(found);
    }

    after = due.at;
  }
}
