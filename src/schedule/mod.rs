//! A promise's schedule (`bmo_brain_client::Schedule`) read into turns. A turn has a name, the moment its rule
//! gave it, and rings at that moment unless `shift` or a change moves it. The rules' turns are taken together,
//! then `except`, `shift`, the turns that fell on one moment, `changes` and `also` act in that order. A change
//! leaves the turn of a signal that fell on the same moment.

mod check;
mod days;
mod holidays;
mod reading;
mod rules;
mod times;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use bmo_brain_client::{Edge, NearSource, Rule, Schedule, Shift, Signal};
use chrono::NaiveDate;
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

pub use check::{Defaults, check, reads_holidays, settle};
pub use holidays::{Year, holiday, knows, unknown_country};
pub use reading::{read, shown};
pub use times::{instant, local, machine_zone, moved};

use days::Holidays;
use rules::{Moves, Reach, Turn};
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

impl Name {
  /// The name as it is stored and sent.
  pub fn key(&self) -> String {
    match self {
      Self::At(turn) => format!("at:{turn}"),
      Self::Signal(id) => format!("signal:{id}"),
      Self::Deadline(at) => format!("deadline:{at}"),
    }
  }

  /// Whether a key is a deadline's.
  pub fn is_deadline(key: &str) -> bool {
    key.starts_with("deadline:")
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
  pub name: Name,
  /// When it rings, in milliseconds since the epoch.
  pub at: i64,
  /// The rules that gave it, by their place in the schedule; none for a turn `also` added.
  pub rules: BTreeSet<usize>,
  /// The signals it rings for, each by the place of its rule.
  pub signals: BTreeSet<(usize, String)>,
  /// The deadlines it rings for, each by the place of its rule.
  pub deadlines: BTreeSet<(usize, i64)>,
  /// Whether it rests on a year of public holidays nobody confirmed.
  pub unconfirmed: bool,
}

/// One of the turns that ring at a moment.
struct Ringing {
  name: Name,
  rule: usize,
  unconfirmed: bool,
}

impl Ringing {
  fn signal(&self) -> Option<(usize, String)> {
    let Name::Signal(id) = &self.name else { return None };
    Some((self.rule, id.clone()))
  }

  fn deadline(&self) -> Option<(usize, i64)> {
    let Name::Deadline(by) = self.name else { return None };
    Some((self.rule, by))
  }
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
  /// The moment it counts from: later than `happened` for one told late.
  pub at: i64,
  pub happened: i64,
  /// The moment `until` and `by` hold one `held` against, and those it is waited for beside: when it really happened,
  /// which no edit moves on as it does `at`, or for one told late, `at`.
  pub came: i64,
  /// When it was told, for one told late or `held`, before which its turn does not ring; none for one told in time.
  pub earliest: Option<i64>,
  /// Whether an earlier reading found it held back for the rule that listens, its turn not rung since.
  pub held: bool,
  /// The signals by the day of whose own turn an earlier reading judged it (`HeldSignal`).
  pub judged_by: BTreeSet<String>,
  /// When it was told.
  pub heard_at: i64,
  /// `heard_at`, where the schedule was not read since.
  pub unread: Option<i64>,
}

/// A signal held back: the place of its rule, its id, and the ids of those by the day of whose own turn, now over,
/// `except` judges it: its own, or the last of those it was waited for beside. None is taken out until it has rung or is
/// let go of.
/// Stored as an array, which `Store::prune_signals` looks the id up in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HeldSignal(pub usize, pub String, #[serde(default)] pub BTreeSet<String>);

pub type HeldBack = BTreeSet<HeldSignal>;

/// The next of another's turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTurn {
  At(i64),
  Waiting,
  Ended,
}

/// How often the turns of a rule were told, and when last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Told {
  pub last: Option<i64>,
  pub count: u32,
}

/// The ring of a signal told late, or of a turn near one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateRing {
  pub at: i64,
  /// Its turn counted from the signal's own moment, where that stands.
  pub own: Option<i64>,
  /// Whether it is itself counted from a signal's own moment, beside another's ring.
  pub added: bool,
}

/// The last turn a `near` rule rang.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Beside {
  pub at: i64,
  /// Whether the other promise's turn it rang beside stood for a signal told late.
  pub late: bool,
}

/// The turns a `near` rule gave beside late rings of the other promise, by when that one rang, each with when it rang
/// itself; none for one that has not.
pub type GivenTurns = BTreeMap<i64, BTreeMap<i64, Option<i64>>>;

/// A turn of a `near` rule beside a late ring of the other promise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NearTurn {
  /// When the other rang.
  pub found: i64,
  /// The turn counted from that ring, or from the own moment of a signal it rang for.
  pub turn: i64,
  /// When it rings or rang; none for one skipped.
  pub at: Option<i64>,
  pub rung: bool,
}

/// What reading a schedule asks of the world around it.
pub trait Context {
  /// What tells this schedule's `any` times from another's.
  fn lineage(&self) -> i64;
  fn holiday(&self, country: &str, date: NaiveDate) -> DayHoliday;
  /// The signals matching `signal` heard at `from` or later, oldest first.
  fn heard(&self, signal: &Signal, from: i64) -> Vec<Heard>;
  /// The signals the rule at `rule`, which starts at `start`, listens for, oldest first.
  fn awaited(&self, _rule: usize, signal: &Signal, start: i64) -> Vec<Heard> {
    self.heard(signal, start)
  }
  /// The first turn after `after` of another's `edge`.
  fn source_turn(&self, of: &NearSource, edge: Edge, after: i64) -> SourceTurn;
  /// When another's `edge` stood for a ring of a signal told late.
  fn late_rings(&self, _of: &NearSource, _edge: Edge) -> Vec<LateRing> {
    Vec::new()
  }
  /// When another's rules were set, and its turns counted from when each signal kept really happened; none where it
  /// gives no turns now.
  fn own_turns(&self, _of: &NearSource, _edge: Edge) -> Option<(i64, Vec<i64>)> {
    None
  }
  /// The tellings of the turns the rule at `rule` gave.
  fn told(&self, rule: usize) -> Told;
  /// When each signal told late rang by the rule at `rule`, by its id; for one that rings once, its one turn.
  fn rang(&self, _rule: usize) -> BTreeMap<String, i64> {
    BTreeMap::new()
  }
  /// The turns the `near` rule at `rule` gave beside late rings.
  fn given(&self, _rule: usize) -> GivenTurns {
    GivenTurns::new()
  }
  /// The last turn the `near` rule at `rule` rang; none where the row does not say.
  fn beside(&self, _rule: usize) -> Option<Beside> {
    None
  }
  /// The last turn that was rung or read past; none for a schedule not read before.
  fn cursor(&self) -> Option<i64> {
    None
  }
  /// When a turn of the rule at `rule` was last said to be done.
  fn done(&self, rule: usize) -> Option<i64>;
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

impl<'a> Scan<'a> {
  fn new(schedule: &'a Schedule, context: &'a dyn Context) -> Result<Self, Invalid> {
    check(schedule)?;
    Ok(Self {
      schedule,
      context,
      zone: check::zone(schedule.zone.as_deref().unwrap_or_default())?,
    })
  }

  /// When the pause ends; none without one, or for one that stands until it is resumed.
  fn resumes(&self) -> Option<i64> {
    let until = self.schedule.paused?.until?;
    Some(times::instant(self.zone, until.0))
  }

  fn country(&self) -> &str {
    self.schedule.country.as_deref().unwrap_or_default()
  }

  fn zone_of(&self, rule: &Rule) -> Tz {
    rule.zone.as_deref().and_then(|name| name.parse().ok()).unwrap_or(self.zone)
  }

  /// Where a rule's turn rings once `except` and `shift` have acted on its date; none where `except` drops
  /// it.
  fn placed(&self, turn: &Turn) -> Option<(i64, bool)> {
    let (at, unconfirmed) = self.moved(turn.zone, turn.at, turn.date, turn.moves)?;
    Some((at, turn.unconfirmed || unconfirmed))
  }

  /// `placed` for a turn that belongs to the date it rings on.
  fn rests(&self, zone: Tz, at: i64, moves: Moves) -> Option<(i64, bool)> {
    self.moved(zone, at, times::local(zone, at).date(), moves)
  }

  fn moved(&self, zone: Tz, at: i64, date: NaiveDate, moves: Moves) -> Option<(i64, bool)> {
    if moves == Moves::Rung {
      return Some((at, false));
    }

    let holidays = Holidays::new(self.context, self.country());
    if moves != Moves::Kept && days::any(&self.schedule.except, date, &holidays) {
      return None;
    }

    let at = match self.schedule.shift {
      Some(shift) if holidays.is_off(date) => {
        let forward = shift == Shift::After || matches!(moves, Moves::Forward | Moves::Kept);
        let apart = days::working_day(date, forward, &holidays) - date;
        times::instant(zone, times::local(zone, at) + apart)
      }
      _ => at,
    };

    Some((at, holidays.take_unconfirmed()))
  }

  /// Where a change takes the turn named by `turn`, none where it is skipped; none at all without one.
  fn change(&self, turn: i64) -> Option<Option<i64>> {
    let change = self.schedule.changes.iter().find(|change| change.turn == turn)?;
    Some(change.to.map(|to| times::instant(self.zone, to.0)))
  }

  fn is_changed(&self, name: &Name) -> bool {
    matches!(name, Name::At(turn) if self.schedule.changes.iter().any(|change| change.turn == *turn))
  }

  /// The turns that ring at `at` as one, under the least of their names; none where a change takes them out.
  fn rung_at(&self, at: i64, turns: &[Ringing]) -> Option<Due> {
    let least = turns.iter().map(|turn| &turn.name).min()?;
    let changed = self.is_changed(least);
    let left = || turns.iter().filter(|turn| !changed || matches!(turn.name, Name::Signal(_)));

    Some(Due {
      name: left().map(|turn| &turn.name).min()?.clone(),
      at,
      rules: left().map(|turn| turn.rule).collect(),
      signals: left().filter_map(Ringing::signal).collect(),
      deadlines: left().filter_map(Ringing::deadline).collect(),
      unconfirmed: left().any(|turn| turn.unconfirmed),
    })
  }

  /// The turns a change moved or `also` added that ring after `after`.
  fn set_by_hand(&self, after: i64) -> Option<Due> {
    let moved = self.schedule.changes.iter().filter_map(|change| {
      let at = times::instant(self.zone, change.to?.0);
      let rules = self.giving(change.turn);
      (at > after && (!rules.is_empty() || self.adds(change.turn))).then_some(Due {
        name: Name::At(change.turn),
        at,
        rules,
        signals: BTreeSet::new(),
        deadlines: BTreeSet::new(),
        unconfirmed: false,
      })
    });
    let added = self.schedule.also.iter().filter_map(|also| {
      let at = times::instant(self.zone, also.0);
      (at > after && !self.is_changed(&Name::At(at))).then_some(Due {
        name: Name::At(at),
        at,
        rules: BTreeSet::new(),
        signals: BTreeSet::new(),
        deadlines: BTreeSet::new(),
        unconfirmed: false,
      })
    });

    moved
      .chain(added)
      .min_by(|one, other| (one.at, &one.name).cmp(&(other.at, &other.name)))
  }

  fn adds(&self, turn: i64) -> bool {
    self.schedule.also.iter().any(|also| times::instant(self.zone, also.0) == turn)
  }

  /// The rules that give a turn of this name which `except` leaves.
  fn giving(&self, turn: i64) -> BTreeSet<usize> {
    let mut found = Vec::new();
    for (index, rule) in self.schedule.rules.iter().enumerate() {
      let before = turn.saturating_sub(1);
      rules::read(self, index, rule, before, (before, turn), &mut found);
    }

    found.retain(|found| found.name == Name::At(turn) && self.placed(found).is_some());
    found.into_iter().map(|found| found.rule).collect()
  }

  /// The first turn ringing after `after`, `unless` and a pause aside.
  fn first_after(&self, after: i64) -> Next {
    let margin = if self.schedule.shift.is_some() { SHIFT_REACH } else { 2 * DAY_MS };
    let by_hand = self.set_by_hand(after);
    // Turns by the moment they ring.
    let mut ringing: BTreeMap<i64, Vec<Ringing>> = BTreeMap::new();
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
        ringing.entry(at).or_default().push(Ringing {
          name: turn.name,
          rule: turn.rule,
          unconfirmed,
        });
      }

      read_to = hi;
      let more = reaches.contains(&Reach::More);
      // Past this moment a turn not yet read could still be shifted in front of one already read.
      let settled = if more { hi.saturating_sub(margin) } else { i64::MAX };
      let mut ahead = ringing.iter().filter(|(at, _)| **at > after && **at <= settled);
      let found = ahead.find_map(|(at, turns)| self.rung_at(*at, turns));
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
  let scan = Scan::new(schedule, context)?;
  let mut after = after;
  if schedule.paused.is_some() {
    let Some(resumes) = scan.resumes() else { return Ok(Next::Paused) };
    // A turn at the very moment the pause ends rings.
    after = after.max(resumes - 1);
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

/// The signals told late whose turns have not rung yet, each by its id with the place of a rule that may still ring for
/// it. One a rule let a turn go by for at `after` or before is held back for that rule no more. `read` is the moment the
/// schedule is read by: later than `after` where turns in between are still to be told.
pub fn held(
  schedule: &Schedule,
  after: i64,
  read: i64,
  context: &dyn Context,
) -> Result<HeldBack, Invalid> {
  let scan = Scan::new(schedule, context)?;
  let resting = schedule.paused.is_some() && scan.resumes().is_none();
  let mut waiting = HeldBack::new();
  for (index, rule) in schedule.rules.iter().enumerate() {
    let Some(on) = &rule.on else { continue };
    if !on.each && context.told(index).last.is_some() {
      continue;
    }

    let rang = context.rang(index);
    let unrung = rules::held(&scan, index, rule, on, read).into_iter();
    let ahead = unrung.filter(|(at, signal)| !rang.contains_key(&signal.1) && (resting || *at > after));
    waiting.extend(ahead.map(|(_, signal)| signal));
  }

  Ok(waiting)
}

/// Whether the turn the rule at `rule` rang at `at` stood near the ring of a signal told late to another promise.
pub fn rang_beside_late(
  schedule: &Schedule,
  rule: usize,
  at: i64,
  context: &dyn Context,
) -> Result<bool, Invalid> {
  let scan = Scan::new(schedule, context)?;
  Ok(
    schedule
      .rules
      .get(rule)
      .is_some_and(|given| rules::near_late_rung(&scan, rule, given).iter().any(|ring| ring.at == at)),
  )
}

/// The turns the `near` rule at `rule` gives beside each late ring of the other promise.
pub fn beside_late(
  schedule: &Schedule,
  rule: usize,
  context: &dyn Context,
) -> Result<Vec<NearTurn>, Invalid> {
  let scan = Scan::new(schedule, context)?;
  let given = schedule.rules.get(rule);
  Ok(given.map_or_else(Vec::new, |given| rules::beside_late(&scan, rule, given)))
}

/// When the signals told late to a schedule rang, and its turns near such a ring of another.
pub fn late_rings(schedule: &Schedule, context: &dyn Context) -> Result<Vec<LateRing>, Invalid> {
  Ok(rules::late_rings(&Scan::new(schedule, context)?))
}

/// The turns of a schedule counted from when each signal kept really happened, whenever its rules were set.
pub fn own_turns(schedule: &Schedule, context: &dyn Context) -> Result<Vec<i64>, Invalid> {
  Ok(rules::own_turns(&Scan::new(schedule, context)?))
}
