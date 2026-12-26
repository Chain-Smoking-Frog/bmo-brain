//! The turns of one rule between two moments, before `except`, `shift` and `changes` act on them.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{CountFrom, DaySet, Every, Near, On, Rule, Signal, Span, TimeSpec, Unit, WallTime};
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use chrono_tz::Tz;

use super::days::{self, Holidays};
use super::times::{self, DAY_MS, DayClock, MINUTE_MS};
use super::{GivenTurns, Heard, HeldSignal, LateRing, Name, NearTurn, Scan, SourceTurn};

/// What still acts on a turn past the moment its rule gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Moves {
  /// `except`, and `shift` the way it says.
  AsSaid,
  /// `except`, and on a day off the next working day, whichever way `shift` says.
  Forward,
  /// `shift` as `Forward` has it, and no `except`, which let the date of its own turn stand.
  Kept,
  /// Nothing: it rang there.
  Rung,
}

/// A turn as its rule gives it.
pub(super) struct Turn {
  pub name: Name,
  pub at: i64,
  /// The date it belongs to, which a window past midnight leaves behind.
  pub date: NaiveDate,
  pub rule: usize,
  pub zone: Tz,
  pub moves: Moves,
  pub unconfirmed: bool,
}

/// What a rule may still give past the moment it was read up to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
  /// Turns that are known now.
  More,
  /// Turns only once something happens.
  Waiting,
  Ended,
  /// More than can be counted through.
  Unfound,
}

/// The most turns or steps one reading walks through.
const WALK: usize = 500_000;

/// One rule being read for the turns after `lo` up to `hi`.
struct Reading<'a, 'b> {
  scan: &'a Scan<'b>,
  index: usize,
  zone: Tz,
  seed: String,
  start: Option<i64>,
  until: Option<i64>,
  lo: i64,
  hi: i64,
  /// The moment the schedule is read from: what has not happened by it may still happen.
  after: i64,
  /// The turns still allowed, counted from the first.
  left: u32,
  out: &'a mut Vec<Turn>,
}

impl Reading<'_, '_> {
  /// Takes one turn of the rule, in order, and says whether the reading goes on. A turn past `hi` is left for a
  /// later reading and uses none of the count.
  fn take(&mut self, name: Name, at: i64, date: NaiveDate, moves: Moves, unconfirmed: bool) -> bool {
    let outside = self.start.is_some_and(|start| at < start) || self.until.is_some_and(|until| at > until);
    if outside || at > self.hi {
      return true;
    }

    self.left -= 1;
    if at > self.lo {
      self.out.push(Turn {
        name,
        at,
        date,
        rule: self.index,
        zone: self.zone,
        moves,
        unconfirmed,
      });
    }

    self.left > 0
  }

  fn timed(&mut self, at: i64, date: NaiveDate, unconfirmed: bool) -> bool {
    self.take(Name::At(at), at, date, Moves::AsSaid, unconfirmed)
  }

  /// A turn that belongs to the date it rings on.
  fn moment(&mut self, name: Name, at: i64, moves: Moves) -> bool {
    let date = times::local(self.zone, at).date();
    self.take(name, at, date, moves, false)
  }

  /// What a rule bound to the clock may give past `hi`.
  fn reach(&self) -> Reach {
    if self.left == 0 || self.until.is_some_and(|until| until <= self.hi) {
      Reach::Ended
    } else if self.out.len() > WALK {
      Reach::Unfound
    } else {
      Reach::More
    }
  }

  fn holidays(&self) -> Holidays<'_> {
    Holidays::new(self.scan.context, self.scan.country())
  }

  fn clock(&self) -> DayClock<'_> {
    DayClock {
      zone: self.zone,
      place: self.scan.schedule.place,
      seed: &self.seed,
    }
  }

  /// The moments of `date` the times name, in order.
  fn moments(&self, times: &[TimeSpec], date: NaiveDate) -> Vec<i64> {
    let mut found: Vec<i64> =
      times.iter().flat_map(|spec| times::of_day(spec, date, self.clock())).collect();
    found.sort_unstable();
    found.dedup();
    found
  }
}

/// The turns of the rule at `index` in `(lo, hi]`, pushed onto `out`.
pub(super) fn read(
  scan: &Scan,
  index: usize,
  rule: &Rule,
  after: i64,
  (lo, hi): (i64, i64),
  out: &mut Vec<Turn>,
) -> Reach {
  let zone = scan.zone_of(rule);
  let start = rule.start.map(|start| times::instant(zone, start.0));
  // Past the last date its days name, a rule is over as surely as past its `until`. A window past midnight
  // runs into the next date.
  let dated_end = rule.every.as_ref().and_then(|every| last_date(&every.days));
  let closed = dated_end
    .and_then(|date| times::add_days(date, 2))
    .map(|date| times::instant(zone, date.into()));
  let until = rule.until.map(|until| times::instant(zone, until.0));
  let mut reading = Reading {
    scan,
    index,
    zone,
    seed: format!("{}/{index}", scan.context.lineage()),
    start,
    until: [until, closed].into_iter().flatten().min(),
    lo,
    hi,
    after,
    left: rule.count.unwrap_or(u32::MAX),
    out,
  };

  if let Some(at) = &rule.at {
    listed(&mut reading, at)
  } else if let (Some(every), Some(start)) = (&rule.every, rule.start.map(|start| start.0)) {
    match (every.from, every.unit) {
      (CountFrom::Done, _) => chained(&mut reading, every, start),
      (CountFrom::Calendar, Unit::Minute | Unit::Hour) => elapsed(&mut reading, every, start),
      (CountFrom::Calendar, _) => dated(&mut reading, every, start),
    }
  } else if let Some(near) = &rule.near {
    beside(&mut reading, near)
  } else if let Some(on) = &rule.on {
    heard(&mut reading, on)
  } else {
    Reach::Ended
  }
}

/// The last date the sets can name; none where any of them runs on.
fn last_date(sets: &[DaySet]) -> Option<NaiveDate> {
  let ends = sets.iter().map(|set| {
    let listed = set.dates.iter().max().copied();
    [listed, set.range.map(|range| range.to)].into_iter().flatten().min()
  });

  ends.collect::<Option<Vec<_>>>()?.into_iter().max()
}

fn listed(reading: &mut Reading, at: &[WallTime]) -> Reach {
  let mut moments: Vec<i64> = at.iter().map(|at| times::instant(reading.zone, at.0)).collect();
  moments.sort_unstable();
  moments.dedup();
  for at in &moments {
    if !reading.moment(Name::At(*at), *at, Moves::AsSaid) {
      return Reach::Ended;
    }
  }

  if moments.last().is_some_and(|last| *last > reading.hi) {
    Reach::More
  } else {
    Reach::Ended
  }
}

fn step_of(every: &Every) -> i64 {
  let unit = if every.unit == Unit::Hour { 60 * MINUTE_MS } else { MINUTE_MS };
  i64::from(every.n) * unit
}

/// Every so many minutes or hours from `start`, on the days the rule allows.
fn elapsed(reading: &mut Reading, every: &Every, start: NaiveDateTime) -> Reach {
  let origin = times::instant(reading.zone, start);
  let step = step_of(every);
  let counted = reading.left != u32::MAX;
  let from = if counted { origin } else { origin.max(reading.lo) };
  let mut date = times::local(reading.zone, from).date();
  let last = times::local(reading.zone, reading.hi).date();
  while date <= last {
    let Some(next) = date.succ_opt() else { break };
    let holidays = reading.holidays();
    if every.days.is_empty() || days::any(&every.days, date, &holidays) {
      let unconfirmed = holidays.take_unconfirmed();
      let midnight = |date: NaiveDate| times::instant(reading.zone, date.into());
      let opens = midnight(date).max(from);
      let closes = midnight(next).min(reading.hi.saturating_add(1));
      let mut at = origin + (opens - origin + step - 1).div_euclid(step) * step;
      while at < closes {
        if !reading.timed(at, date, unconfirmed) || reading.out.len() > WALK {
          return reading.reach();
        }

        at += step;
      }
    }

    date = next;
  }

  reading.reach()
}

fn monday_of(date: NaiveDate) -> i64 {
  i64::from(date.num_days_from_ce()) - i64::from(date.weekday().num_days_from_monday())
}

/// Whether `date` is in one of the periods every `n` units count from `start`'s.
fn in_period(every: &Every, start: NaiveDate, date: NaiveDate) -> bool {
  let months = |date: NaiveDate| i64::from(date.year()) * 12 + i64::from(date.month0());
  let apart = match every.unit {
    Unit::Week => (monday_of(date) - monday_of(start)) / 7,
    Unit::Month => months(date) - months(start),
    Unit::Year => i64::from(date.year()) - i64::from(start.year()),
    Unit::Day | Unit::Minute | Unit::Hour => (date - start).num_days(),
  };

  apart >= 0 && apart % i64::from(every.n) == 0
}

/// The day a rule that names no days takes within its period: the one `start` names.
fn is_start_day(unit: Unit, start: NaiveDate, date: NaiveDate) -> bool {
  let day_of_month = start.day().min(days::month_length(date));
  match unit {
    Unit::Week => date.weekday() == start.weekday(),
    Unit::Month => date.day() == day_of_month,
    Unit::Year => date.month() == start.month() && date.day() == day_of_month,
    Unit::Day | Unit::Minute | Unit::Hour => true,
  }
}

fn times_of(every: &Every, start: NaiveDateTime) -> Vec<TimeSpec> {
  if every.times.is_empty() {
    vec![TimeSpec::At(start.time())]
  } else {
    every.times.clone()
  }
}

/// The dates of the calendar, every so many days, weeks, months or years.
fn dated(reading: &mut Reading, every: &Every, start: NaiveDateTime) -> Reach {
  let origin = start.date();
  let counted = reading.left != u32::MAX;
  let times = times_of(every, start);
  // A window past midnight puts a date's turns on the next, so the reading starts two dates early.
  let early = times::local(reading.zone, reading.lo - 2 * DAY_MS).date();
  let mut date = if counted { origin } else { origin.max(early) };
  let last = times::local(reading.zone, reading.hi.saturating_add(DAY_MS)).date();
  while date <= last {
    let holidays = reading.holidays();
    let takes = in_period(every, origin, date)
      && if every.days.is_empty() {
        is_start_day(every.unit, origin, date)
      } else {
        days::any(&every.days, date, &holidays)
      };
    if takes {
      let unconfirmed = holidays.take_unconfirmed();
      for at in reading.moments(&times, date) {
        if !reading.timed(at, date, unconfirmed) {
          return Reach::Ended;
        }
      }
    }

    let Some(next) = date.succ_opt() else { break };
    date = next;
  }

  reading.reach()
}

/// The turn after `base`, `every` counted from it.
fn after_done(reading: &Reading, every: &Every, base: i64) -> Option<(i64, NaiveDate, bool)> {
  let from = times::local(reading.zone, base);
  let holidays = reading.holidays();
  let allows = |date: NaiveDate| every.days.is_empty() || days::any(&every.days, date, &holidays);
  if matches!(every.unit, Unit::Minute | Unit::Hour) {
    let step = step_of(every);
    let found = (1..=WALK as i64)
      .map(|n| base + n * step)
      .find(|at| allows(times::local(reading.zone, *at).date()));
    return found.map(|at| (at, times::local(reading.zone, at).date(), holidays.take_unconfirmed()));
  }

  let n = i64::from(every.n);
  let mut date = match every.unit {
    Unit::Week => times::add_days(from.date(), n * 7),
    Unit::Month => times::add_months(from.date(), n),
    Unit::Year => times::add_months(from.date(), n * 12),
    Unit::Day | Unit::Minute | Unit::Hour => times::add_days(from.date(), n),
  }?;
  let times = times_of(every, from);
  for _ in 0..WALK {
    if allows(date)
      && let Some(at) = reading.moments(&times, date).into_iter().find(|at| *at > base)
    {
      return Some((at, date, holidays.take_unconfirmed()));
    }

    date = date.succ_opt()?;
  }

  None
}

/// Counted from when the last turn was done, or told where that is later; from `start` before either.
fn chained(reading: &mut Reading, every: &Every, start: NaiveDateTime) -> Reach {
  let told = reading.scan.context.told(reading.index);
  if reading.left != u32::MAX {
    reading.left = reading.left.saturating_sub(told.count);
    if reading.left == 0 {
      return Reach::Ended;
    }
  }

  let origin = times::instant(reading.zone, start);
  let mut base = told.last.max(reading.scan.context.done(reading.index));
  if base.is_none() {
    let times = times_of(every, start);
    let holidays = reading.holidays();
    let mut date = start.date();
    let first = (0..WALK).find_map(|_| {
      let allowed = every.days.is_empty() || days::any(&every.days, date, &holidays);
      let found = allowed.then(|| reading.moments(&times, date).into_iter().find(|at| *at >= origin));
      let taken = date;
      date = date.succ_opt()?;
      found.flatten().map(|at| (at, taken))
    });
    let Some((first, date)) = first else { return Reach::Unfound };
    if !reading.timed(first, date, holidays.take_unconfirmed()) {
      return Reach::Ended;
    }

    base = Some(first);
  }

  // The chain is its own count from the base, so `start` no longer holds its turns back.
  reading.start = None;
  while let Some(last) = base {
    let Some((at, date, unconfirmed)) = after_done(reading, every, last) else {
      return Reach::Unfound;
    };
    if at > reading.hi || !reading.timed(at, date, unconfirmed) || reading.out.len() > WALK {
      break;
    }

    base = Some(at);
  }

  reading.reach()
}

/// A turn a `near` rule gives beside a late ring of the other promise.
#[derive(Clone)]
struct LateTurn {
  /// When the other rang.
  found: i64,
  /// The turn counted from that ring.
  ring: i64,
  /// The turn it gives: that one, or one counted from the own moment of a signal it rang for.
  turn: i64,
  /// When it rang.
  rung: Option<i64>,
}

/// The turns of a `near` rule, by those of the other promise.
struct NearTurns<'a, 'b> {
  scan: &'a Scan<'b>,
  zone: Tz,
  near: &'a Near,
  bounds: (Option<i64>, Option<i64>),
  late: Vec<LateRing>,
  given: GivenTurns,
}

impl<'a, 'b> NearTurns<'a, 'b> {
  fn new(scan: &'a Scan<'b>, index: usize, rule: &'a Rule, near: &'a Near) -> Self {
    let zone = scan.zone_of(rule);
    let bound = |bound: Option<WallTime>| bound.map(|bound| times::instant(zone, bound.0));
    Self {
      scan,
      zone,
      near,
      bounds: (bound(rule.start), bound(rule.until)),
      late: scan.context.late_rings(&near.of, near.edge),
      given: scan.context.given(index),
    }
  }

  fn after(&self, at: i64) -> i64 {
    times::moved(self.zone, at, self.near.offset)
  }

  /// Where a turn rings by the schedule, and none where it is dropped or outside the rule's bounds.
  fn rests(&self, turn: i64) -> Option<i64> {
    let (start, until) = self.bounds;
    let within = start.is_none_or(|start| turn >= start) && until.is_none_or(|until| turn <= until);
    within
      .then(|| self.scan.rests(self.zone, turn, Moves::AsSaid))
      .flatten()
      .map(|(at, _)| at)
  }

  /// When a turn not rung yet is to ring; none for one skipped.
  fn rings(&self, turn: i64) -> Option<i64> {
    match self.scan.change(turn) {
      Some(to) => to,
      None => self.rests(turn),
    }
  }

  /// The turns beside each late ring: as they rang, else the one counted from the ring, or where that is dropped, one
  /// of these rang or was moved by hand, those counted from the signals' own moments that are still ahead.
  fn beside_late(&self) -> Vec<LateTurn> {
    let founds: BTreeSet<i64> = self.late.iter().map(|late| late.at).collect();
    founds.into_iter().flat_map(|found| self.beside(found)).collect()
  }

  fn beside(&self, found: i64) -> Vec<LateTurn> {
    let ring = self.after(found);
    let given = self.given.get(&ring);
    let turn = |turn: i64, rung: Option<i64>| LateTurn {
      found,
      ring,
      turn,
      rung,
    };
    let cursor = self.scan.context.cursor();
    // One moved by hand once it rang is to ring again.
    let again = |turn: i64, rung: i64| {
      let to = self.scan.change(turn).flatten();
      to.is_some_and(|to| to != rung && cursor.is_none_or(|cursor| to > cursor))
    };
    let mut turns: Vec<LateTurn> = given
      .into_iter()
      .flatten()
      .filter_map(|(at, rung)| Some((*at, (*rung)?)))
      .map(|(at, rung)| turn(at, (!again(at, rung)).then_some(rung)))
      .collect();
    if turns.iter().any(|turn| turn.turn == ring) {
      return turns;
    }

    let moved = |own: i64| {
      given.is_some_and(|given| given.contains_key(&own)) && self.scan.change(own).flatten().is_some()
    };
    let ahead = |own: &i64| {
      let at = if moved(*own) { self.scan.change(*own).flatten() } else { self.rests(*own) };
      self.rests(*own).is_some() && at.is_some_and(|at| cursor.is_none_or(|cursor| at > cursor))
    };
    let own: BTreeSet<i64> = self
      .late
      .iter()
      .filter(|late| late.at == found)
      .filter_map(|late| late.own.filter(|own| *own < found))
      .map(|own| self.after(own))
      .filter(|own| turns.iter().all(|turn| turn.turn != *own))
      .filter(ahead)
      .collect();
    if turns.is_empty() && self.rests(ring).is_some() && !own.iter().any(|own| moved(*own)) {
      return vec![turn(ring, None)];
    }

    turns.extend(own.into_iter().map(|own| turn(own, None)));
    turns
  }
}

/// `schedule::beside_late`.
pub(super) fn beside_late(scan: &Scan, index: usize, rule: &Rule) -> Vec<NearTurn> {
  let Some(near) = &rule.near else { return Vec::new() };
  let turns = NearTurns::new(scan, index, rule, near);
  let given = turns.beside_late().into_iter();
  given
    .map(|given| NearTurn {
      ring: given.ring,
      turn: given.turn,
      at: given.rung.or_else(|| turns.rings(given.turn)),
      rung: given.rung.is_some(),
    })
    .collect()
}

/// The places of a `count` the turns read past took.
#[derive(Default)]
struct Places {
  /// How often the rule was told.
  told: u32,
  /// Those of the turns that took one.
  spent: u32,
  /// Those of the turns beside late rings that took none: read past with no row saying they rang, or dropped.
  spare: u32,
}

impl Places {
  /// Takes a place for each of `spare` that must have rung, for the rule to have been told so often; whether none is
  /// left.
  fn settle(&mut self, left: &mut u32) -> bool {
    let rung = std::mem::take(&mut self.spare).min(self.told.saturating_sub(self.spent));
    self.spent += rung;
    *left = left.saturating_sub(rung);
    *left == 0
  }
}

/// So far from another's turns.
fn beside(reading: &mut Reading, near: &Near) -> Reach {
  let back = Span {
    years: -near.offset.years,
    months: -near.offset.months,
    weeks: -near.offset.weeks,
    days: -near.offset.days,
    hours: -near.offset.hours,
    minutes: -near.offset.minutes,
  };
  let first = if reading.left == u32::MAX {
    Some(reading.lo).max(reading.start)
  } else {
    reading.start
  };
  // Two days early, for a date the offset's months or a clock change do not take back exactly.
  let mut cursor = times::moved(reading.zone, first.unwrap_or(reading.lo), back).saturating_sub(2 * DAY_MS);
  let turns =
    NearTurns::new(reading.scan, reading.index, &reading.scan.schedule.rules[reading.index], near);
  let shown =
    |found: i64| reading.scan.context.source_turn(&near.of, near.edge, found - 1) == SourceTurn::At(found);
  let counted = reading.left != u32::MAX;
  let mut late = turns.beside_late();
  // Whether each late ring gives a turn.
  let late_founds: BTreeMap<i64, bool> = turns
    .late
    .iter()
    .map(|ring| (ring.at, late.iter().any(|turn| turn.found == ring.at)))
    .collect();
  late.retain(|turn| (counted || turn.rung.unwrap_or(turn.turn) > reading.lo) && shown(turn.found));
  late.sort_by_key(|turn| turn.turn);
  let mut late = late.into_iter().peekable();
  // Whether one that rang past `hi` was left.
  let mut beyond = false;
  let read = reading.scan.context.cursor().unwrap_or(i64::MIN);
  let mut places = Places {
    told: reading.scan.context.told(reading.index).count,
    ..Places::default()
  };
  for _ in 0..WALK {
    let found = match reading.scan.context.source_turn(&near.of, near.edge, cursor) {
      SourceTurn::At(found) if found > cursor => Ok(found),
      SourceTurn::Waiting => Err(Reach::Waiting),
      SourceTurn::At(_) | SourceTurn::Ended => Err(Reach::Ended),
    };
    let turn = found.map_or(i64::MAX, |found| turns.after(found));
    while let Some(given) = late.next_if(|given| given.turn <= turn.min(reading.hi)) {
      let at = given.rung.unwrap_or(given.turn);
      if given.rung.is_some() {
        places.spent += 1;
      } else if turns.rests(given.turn).is_none_or(|at| at > read) {
        if places.settle(&mut reading.left) {
          return if beyond { Reach::More } else { Reach::Ended };
        }
      } else if turns.rings(given.turn).is_some_and(|at| at <= read) {
        places.spare += 1;
        reading.left = reading.left.saturating_add(1);
      }
      if at > reading.hi {
        beyond = true;
        reading.left -= 1;
        if reading.left == 0 {
          return Reach::More;
        }
        continue;
      }

      // One that rang met `until` by its own turn.
      let moves = if given.rung.is_some() { Moves::Rung } else { Moves::AsSaid };
      let until = if moves == Moves::Rung { reading.until.take() } else { None };
      let goes_on = reading.moment(Name::At(at), at, moves);
      reading.until = reading.until.or(until);
      if !goes_on {
        return if beyond { Reach::More } else { Reach::Ended };
      }
    }

    if turn > read && places.settle(&mut reading.left) {
      return if beyond { Reach::More } else { Reach::Ended };
    }

    match found {
      Ok(_) if turn > reading.hi => return if beyond { Reach::More } else { reading.reach() },
      Ok(found) => {
        cursor = found;
        if let Some(gives) = late_founds.get(&found) {
          places.spare += u32::from(!gives && turn <= read);
          continue;
        }

        places.spent += u32::from(turn <= read);
        if !reading.moment(Name::At(turn), turn, Moves::AsSaid) {
          return if beyond { Reach::More } else { Reach::Ended };
        }
      }
      Err(_) if beyond || late.peek().is_some() => return Reach::More,
      Err(Reach::Waiting) if reading.until.is_none_or(|until| until > reading.after) => {
        return Reach::Waiting;
      }
      Err(_) => return Reach::Ended,
    }
  }

  Reach::Unfound
}

/// The turn of what was heard, as the rule gives it.
#[derive(Clone)]
struct Given {
  /// The offset after the moment it counts from, which orders the turns of a rule: a pause or a day off moves the ring
  /// and not this.
  order: i64,
  at: i64,
  name: Name,
  moves: Moves,
}

/// Where the turn of what was heard may stand.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stand {
  /// The offset after it happened. Never counted from the telling, whose lateness is forgotten once a later reading
  /// has passed it.
  turn: i64,
  /// The offset after the moment it counts from.
  order: i64,
  /// The offset after it was told.
  waited: i64,
  /// The soonest it may ring, for one told late: as it was told, or as the pause it was told in ends.
  floor: Option<i64>,
  /// When it was told, for one told late.
  told: Option<i64>,
  /// Whether `except` judges it by the day of its own turn, whatever day it rings on.
  own_day: bool,
}

impl Stand {
  /// Of two that are waited for together.
  fn later(self, other: Self) -> Self {
    Self {
      turn: self.turn.max(other.turn),
      order: self.order.max(other.order),
      waited: self.waited.max(other.waited),
      floor: self.floor.max(other.floor),
      told: self.told.max(other.told),
      own_day: self.own_day || other.own_day,
    }
  }
}

/// A signal the rule listens for.
struct Awaited {
  heard: Heard,
  stand: Stand,
}

/// An `on` rule and what it has heard of the signals it waits for.
struct Listening<'a, 'b> {
  scan: &'a Scan<'b>,
  zone: Tz,
  on: &'a On,
  /// Whether one told late waits its whole offset from the telling: which turn `unless` or a `count` takes hangs on
  /// what comes before it.
  whole: bool,
  /// Whether the ring of another signal, or a turn near one, took the reading past turns of those told after it, as the
  /// last reading shows it: one held back keeps what was found of it.
  overtaken: bool,
  /// When those told late that rang would have, a whole offset after the telling.
  waited: Vec<i64>,
  /// What was heard of each signal, oldest first.
  found: Vec<Vec<Awaited>>,
}

impl<'a, 'b> Listening<'a, 'b> {
  /// `until` bounds what may happen, not the offset after it.
  fn new(
    scan: &'a Scan<'b>,
    index: usize,
    zone: Tz,
    on: &'a On,
    (start, until): (Option<i64>, Option<i64>),
  ) -> Self {
    let counted = scan.schedule.rules.get(index).is_some_and(|rule| rule.count.is_some());
    let mut listening = Self {
      scan,
      zone,
      on,
      whole: counted || !scan.schedule.unless.is_empty(),
      overtaken: read_to_a_late_ring(scan) || (on.each && !counted && late_since_the_clock(scan)),
      waited: if on.each && !counted && scan.schedule.unless.is_empty() {
        waited(scan)
      } else {
        Vec::new()
      },
      found: Vec::new(),
    };
    let wanted = wanted(on);
    let heard = wanted
      .iter()
      .map(|signal| scan.context.awaited(index, signal, start.unwrap_or(i64::MIN)));
    let heard: Vec<Vec<Heard>> = heard.collect();
    let holds: Vec<bool> = heard.iter().map(|heard| heard.iter().any(|heard| heard.held)).collect();
    let stands = |heard: &Heard| until.is_none_or(|until| heard.came <= until);
    for (place, heard) in heard.into_iter().enumerate() {
      let beside_held = holds.iter().enumerate().any(|(other, holds)| *holds && other != place);
      let came = |heard: Heard| Heard {
        came: if heard.held || beside_held { heard.came } else { heard.at },
        ..heard
      };
      let heard = heard.into_iter().map(came).filter(stands);
      listening.found.push(heard.map(|heard| listening.awaited(heard, until)).collect());
    }
    listening
  }

  fn awaited(&self, mut heard: Heard, until: Option<i64>) -> Awaited {
    let after = |at: i64| times::moved(self.zone, at, self.on.offset);
    // One whose own turn `except` drops waits from its telling where another's late ring, had it waited so too, would
    // have taken the reading past it.
    if let Some(told) = heard
      .unread
      .filter(|told| heard.earliest.is_none() && until.is_none_or(|until| *told <= until))
      && self.waited.iter().any(|at| heard.happened <= *at && *at <= told)
      && self.rung((after(heard.happened), Moves::AsSaid)).is_none()
    {
      heard.earliest = Some(told);
    }
    let mut stand = Stand {
      turn: after(heard.happened),
      order: after(heard.at),
      waited: after(heard.earliest.unwrap_or(heard.happened)),
      floor: heard.earliest.map(|told| told.max(self.scan.resumes().unwrap_or(i64::MIN))),
      told: heard.earliest,
      own_day: !heard.judged_by.is_empty(),
    };
    stand.own_day |= self.owed_its_day(stand);
    let stand = self.unread(stand, heard.held);
    Awaited { heard, stand }
  }

  /// Where one held back whose turn was read past, as where its pause was lifted, may stand: from then on.
  fn unread(&self, stand: Stand, held: bool) -> Stand {
    match (stand.floor, self.scan.context.cursor()) {
      (Some(floor), Some(cursor)) if held && self.rests(self.given(stand)) <= cursor => Stand {
        floor: Some(floor.max(cursor + 1)),
        ..stand
      },
      _ => stand,
    }
  }

  /// Whether `except` lets the day of its own turn stand, and no ordinary reading had passed that turn as it was told:
  /// it was still ahead, or another's late ring took the reading past it.
  fn owed_its_day(&self, stand: Stand) -> bool {
    let own = self.rung((stand.turn, Moves::AsSaid));
    own.zip(stand.told).is_some_and(|(own, told)| self.overtaken || own >= told)
  }

  /// Whether its own turn, the last of those waited for together, was over as it was told, or by `read`.
  fn over(&self, stand: Stand, read: i64) -> bool {
    self.rests((stand.turn, Moves::AsSaid)) <= stand.told.unwrap_or(i64::MIN).max(read)
  }

  fn rung(&self, (at, moves): (i64, Moves)) -> Option<i64> {
    self.scan.rests(self.zone, at, moves).map(|(at, _)| at)
  }

  /// When a turn rings; as its rule gives it where `except` drops it.
  fn rests(&self, turn: (i64, Moves)) -> i64 {
    self.rung(turn).unwrap_or(turn.0)
  }

  /// The turn of one told late: where the schedule puts it, or once that is over as it may ring, then; or a whole
  /// offset after the telling, where that rings sooner, `except` drops the other or it is waited for. Where `except`
  /// drops them all, one judged by the day of its own turn rings as it may.
  fn given(&self, stand: Stand) -> (i64, Moves) {
    let said = (stand.turn, Moves::AsSaid);
    let Some(floor) = stand.floor else { return said };
    let mut own = if self.rests(said) >= floor { said } else { (floor, Moves::Forward) };
    if stand.own_day && self.rung(own).is_none() {
      own.1 = Moves::Kept;
    }
    let unread = self.scan.context.cursor().map_or(floor, |cursor| cursor + 1);
    let soonest = unread.max(self.scan.resumes().unwrap_or(i64::MIN));
    let counted = [stand.order, stand.waited].map(|at| (at, Moves::AsSaid));
    let mut ahead = counted.into_iter().filter(|turn| self.rung(*turn).is_some_and(|at| at >= soonest));
    if self.whole {
      return ahead.next().unwrap_or(own);
    }

    let own_rings = (own.1 != Moves::Kept && self.rung(own).is_some()).then_some(own);
    own_rings.into_iter().chain(ahead).min_by_key(|turn| self.rests(*turn)).unwrap_or(own)
  }

  /// Where its turn stands among those a rule that rings once takes one of: one `except` drops comes last,
  /// and before it one that rings on a day of `except`.
  fn place(&self, stand: Stand) -> (bool, bool, i64) {
    let turn = self.given(stand);
    (self.rung(turn).is_none(), turn.1 == Moves::Kept, self.rests(turn))
  }

  /// Where the one turn of signals waited for together may stand. The day of the last of their own turns judges them,
  /// so where `except` drops that one, another judged by its own day does not save it, unless an earlier reading judged
  /// one of them by that very day.
  fn joint(&self, set: &[&Awaited]) -> Option<Stand> {
    let stand = set.iter().map(|awaited| awaited.stand).reduce(Stand::later)?;
    let judged_by = |id: &String| set.iter().any(|awaited| awaited.heard.judged_by.contains(id));
    let marked = set.iter().any(|awaited| !awaited.heard.judged_by.is_empty());
    let stands = last(set, stand).any(judged_by) || self.rung((stand.turn, Moves::AsSaid)).is_some();
    let own_day = (marked && stands) || self.owed_its_day(stand);
    let stand = Stand { own_day, ..stand };
    // One turn that would still not ring from then on is over, and leaves the signal held back to its own.
    let unread = self.unread(stand, set.iter().any(|awaited| awaited.heard.held));
    Some(if self.rung(self.given(unread)).is_some() { unread } else { stand })
  }

  /// Where the turn of `awaited` may stand, judged as those it is waited for beside, whose one turn stands at `joint`.
  fn beside(&self, awaited: &Awaited, joint: Stand) -> Stand {
    let stand = Stand {
      own_day: joint.own_day,
      ..awaited.stand
    };
    self.unread(stand, awaited.heard.held)
  }

  /// By the day of whose own turn a signal waited for beside those of `set`, which may stand at `joint`, is judged once
  /// that turn is over by `read`, beside those an earlier reading judged it by.
  fn judged_by(&self, awaited: &Awaited, set: &[&Awaited], joint: Stand, read: i64) -> BTreeSet<String> {
    let own = self.owed_its_day(awaited.stand) && self.over(awaited.stand, read);
    let own = own.then_some(&awaited.heard.id);
    let beside = last(set, joint).filter(|_| joint.own_day && self.over(joint, read));
    awaited.heard.judged_by.iter().chain(own).chain(beside).cloned().collect()
  }

  /// Each signal heard, beside the first of each other the rule waits for; alone while one of those was not heard.
  fn sets(&self) -> impl Iterator<Item = (Vec<&Awaited>, &Awaited)> {
    let firsts = self.found.iter().map(|awaited| awaited.first()).collect::<Option<Vec<_>>>();
    let each = self.found.iter().enumerate();
    let each = each.flat_map(|(place, found)| found.iter().map(move |awaited| (place, awaited)));
    each.map(move |(place, awaited)| {
      let set = firsts.clone().map(|mut set| {
        set[place] = awaited;
        set
      });
      (set.unwrap_or_else(|| vec![awaited]), awaited)
    })
  }

  /// Whether it was heard of past the deadline.
  fn missed(&self, awaited: &Awaited) -> bool {
    let heard = awaited.heard.earliest.unwrap_or(awaited.heard.at);
    self.deadline().is_some_and(|by| heard > by)
  }

  /// Whether an edit past the deadline, itself over by `after`, moved on a signal the rule had heard by then.
  fn edited_past_deadline(&self, after: i64) -> bool {
    let mut firsts = self.found.iter().filter_map(|heard| heard.first());
    let over = self.deadline().filter(|by| self.rests((*by, Moves::AsSaid)) <= after);
    over.is_some_and(|by| firsts.any(|awaited| awaited.heard.at > by))
  }

  fn deadline(&self) -> Option<i64> {
    self.on.by.map(|by| times::instant(self.zone, by.0))
  }

  /// Whether a signal told late is kept for a later reading until its turn has rung, so a pause set before then holds
  /// it back too. One told in a pause without an end is not, nor one whose turn `except` drops. One still waiting for
  /// another signal, or told once its rule was spent, is only where a pause or a day off holds its turn back. `stand` is
  /// where it may stand, judged by itself or with those it is waited for beside.
  fn holds(&self, awaited: &Awaited, stand: Stand) -> bool {
    let Some(told) = awaited.heard.earliest else { return false };
    let resumes = self.scan.resumes();
    if awaited.heard.held || resumes.is_some_and(|resumes| told < resumes) {
      return true;
    }

    let endless = self.scan.schedule.paused.is_some() && resumes.is_none();
    let (at, moves) = self.given(stand);
    let rung = self.rung((at, moves));
    let day_off = moves != Moves::AsSaid && rung.is_some_and(|rung| rung > at);
    !endless && rung.is_some() && (day_off || self.owes(told))
  }

  /// Whether every signal the rule waits for was heard, and for one that rings once, its turn had not gone by before
  /// `told`.
  fn owes(&self, told: i64) -> bool {
    if self.on.each {
      return true;
    }

    let Some((came, turn)) = self.complete() else { return false };
    let missed = self.deadline().is_some_and(|by| by < told && came > by);
    !missed && self.rests((turn.at, turn.moves)) >= told
  }

  /// What a rule that rings once rings for; none while a signal it waits for was not heard. One held back that an
  /// earlier reading judged takes the place of another of its event where they then ring sooner together. One that missed
  /// the deadline is taken only where no other was heard, or where `except` drops the turn the others give.
  fn firsts(&self) -> Option<Vec<&Awaited>> {
    let in_time = self.earliest(true)?;
    let judged = self.found.iter().enumerate().flat_map(|(place, found)| {
      let judged = found
        .iter()
        .filter(|awaited| !awaited.heard.judged_by.is_empty() && !self.missed(awaited));
      judged.map(move |awaited| (place, awaited))
    });
    let beside = judged.map(|(place, awaited)| {
      let mut set = in_time.clone();
      set[place] = awaited;
      set
    });
    let sets = std::iter::once(in_time.clone()).chain(beside);
    let ringing = sets.filter_map(|set| Some((self.rung(self.given(self.joint(&set)?))?, set)));
    let soonest = ringing.min_by_key(|(at, _)| *at).map(|(_, set)| set);
    soonest.or_else(|| self.earliest(false))
  }

  /// Of each signal the one whose turn comes first, those told in time in the order they happened, and one whose turn
  /// `except` drops after every other; with `by`, one that missed the deadline after those.
  fn earliest(&self, by: bool) -> Option<Vec<&Awaited>> {
    let first = |heard: &'_ Vec<Awaited>| {
      let in_time = heard.iter().position(|awaited| awaited.stand.floor.is_none());
      let late = |at: &usize| heard[*at].stand.floor.is_some();
      let places = in_time.into_iter().chain((0..heard.len()).filter(late));
      places.min_by_key(|at| (by && self.missed(&heard[*at]), self.place(heard[*at].stand)))
    };
    self.found.iter().map(|heard| heard.get(first(heard)?)).collect()
  }

  /// The moment by which each signal the rule waits for had come, whichever of them it rings for, and the turn it rings;
  /// none while a signal was not heard.
  fn complete(&self) -> Option<(i64, Given)> {
    let came = self
      .found
      .iter()
      .filter_map(|heard| heard.first())
      .map(|awaited| awaited.heard.came)
      .max()?;
    let firsts = self.firsts()?;
    let stand = self.joint(&firsts)?;
    let ids: Vec<_> = firsts.iter().map(|awaited| awaited.heard.id.as_str()).collect();
    let (at, moves) = self.given(stand);
    let order = stand.order;
    let name = Name::Signal(ids.join("+"));
    Some((
      came,
      Given {
        order,
        at,
        name,
        moves,
      },
    ))
  }

  /// The turn of the signal held back that comes first, beside the first of each other signal the rule waits for; none
  /// while one of those was not heard.
  fn held_turn(&self) -> Option<Given> {
    let whole = self.sets().filter(|(set, _)| set.len() == self.found.len());
    let (set, stand) = whole
      .filter_map(|(set, held)| {
        let stand = self.beside(held, self.joint(&set)?);
        let holds = self.holds(held, stand) || self.holds(held, held.stand);
        holds.then_some((set, stand))
      })
      .min_by_key(|(_, stand)| self.place(*stand))?;
    let ids: Vec<_> = set.iter().map(|awaited| awaited.heard.id.as_str()).collect();
    let (at, moves) = self.given(stand);
    Some(Given {
      order: stand.order,
      at,
      name: Name::Signal(ids.join("+")),
      moves,
    })
  }
}

/// Those of signals waited for together whose own turn is the last of theirs, where the one turn of them all stands.
fn last<'s>(set: &'s [&Awaited], joint: Stand) -> impl Iterator<Item = &'s String> {
  let last = set.iter().filter(move |awaited| awaited.stand.turn == joint.turn);
  last.map(|awaited| &awaited.heard.id)
}

/// The signals an `on` rule waits for.
fn wanted(on: &On) -> Vec<Signal> {
  match &on.event {
    Some(event) => vec![Signal {
      event: event.clone(),
      subjects: on.subjects.clone(),
    }],
    None => on.all.clone(),
  }
}

/// Whether what was read last is the ring of a signal told late, or a turn near one.
fn read_to_a_late_ring(scan: &Scan) -> bool {
  let Some(cursor) = scan.context.cursor() else { return false };
  let mut rules = scan.schedule.rules.iter().enumerate();
  rules.any(|(index, rule)| match &rule.on {
    Some(on) => rang_late(scan, index, rule, on, cursor),
    None => near_late_rung(scan, index, rule).iter().any(|ring| ring.at == cursor),
  })
}

/// When the signals told late that rang would have, had each waited its whole offset from the telling.
fn waited(scan: &Scan) -> Vec<i64> {
  let rules = scan.schedule.rules.iter().enumerate();
  let on = rules.filter_map(|(index, rule)| Some((index, rule, rule.on.as_ref()?)));
  on.flat_map(|(index, rule, on)| {
    let (rang, zone) = (scan.context.rang(index), scan.zone_of(rule));
    let start = rule.start.map_or(i64::MIN, |start| times::instant(zone, start.0));
    let heard: Vec<Heard> = wanted(on)
      .iter()
      .flat_map(|signal| scan.context.awaited(index, signal, start))
      .collect();
    let late = |heard: &Heard| rang.get(&heard.id).is_some_and(|at| rang_late(scan, index, rule, on, *at));
    let rung = heard.into_iter().filter(late);
    let after = rung.map(|heard| times::moved(zone, heard.heard_at, on.offset));
    after
      .filter_map(|at| scan.rests(zone, at, Moves::AsSaid))
      .map(|(at, _)| at)
      .collect::<Vec<_>>()
  })
  .collect()
}

/// Whether a signal told late rang by the rule at `at`. A rule with a `count`, or one that rings once, keeps the rings
/// of those told in time as well, so there it is one no signal's own turn stands at.
fn rang_late(scan: &Scan, index: usize, rule: &Rule, on: &On, at: i64) -> bool {
  let rang = scan.context.rang(index);
  if !rang.iter().any(|(name, rung)| *rung == at && !Name::is_deadline(name)) {
    return false;
  }

  if on.each && rule.count.is_none() {
    return true;
  }

  let zone = scan.zone_of(rule);
  let start = rule.start.map_or(i64::MIN, |start| times::instant(zone, start.0));
  let own_turn = |heard: &Heard| {
    let turn = times::moved(zone, heard.happened, on.offset);
    scan.rests(zone, turn, Moves::AsSaid).is_some_and(|(own, _)| own == at)
  };
  !wanted(on)
    .iter()
    .flat_map(|signal| scan.context.awaited(index, signal, start))
    .any(|heard| own_turn(&heard))
}

/// The turns of a `near` rule beside late rings of the other promise, as that one shows them now, those still ahead
/// among them, and the last it told as the row keeps it, whatever has become of the other since. One already told
/// comes with the turn its signal gave.
fn near_late(scan: &Scan, index: usize, rule: &Rule) -> Vec<LateRing> {
  let Some(near) = &rule.near else { return Vec::new() };
  let last = scan.context.told(index).last;
  let beside = NearTurns::new(scan, index, rule, near);
  let mut rings = Vec::new();
  for given in beside.beside_late() {
    let Some(at) = given.rung.or_else(|| beside.rings(given.turn)) else { continue };
    // One moved by hand counts from where it was moved to.
    let stands = given.turn == given.ring
      && last.is_some_and(|last| at <= last)
      && beside.rests(given.turn) == Some(at);
    for late in beside.late.iter().filter(|late| late.at == given.found) {
      let own = late.own.filter(|_| stands).map(|own| beside.after(own));
      let own = own.and_then(|own| Some(scan.rests(beside.zone, own, Moves::AsSaid)?.0));
      rings.push(LateRing { at, own });
    }
  }
  if let Some(kept) = scan.context.beside(index)
    && last.is_some()
    && kept.late
    && rings.iter().all(|ring| ring.at != kept.at)
  {
    rings.push(LateRing {
      at: kept.at,
      own: None,
    });
  }
  rings
}

/// Those of `near_late` up to the last turn the rule told.
pub(super) fn near_late_rung(scan: &Scan, index: usize, rule: &Rule) -> Vec<LateRing> {
  let Some(last) = scan.context.told(index).last else { return Vec::new() };
  let mut rung = near_late(scan, index, rule);
  rung.retain(|ring| ring.at <= last);
  rung
}

/// The turn of the signals kept under `name`, counted from the last of their own moments; none where `except` drops it or
/// one of them is no longer kept.
fn own_turn(scan: &Scan, index: usize, rule: &Rule, on: &On, name: &str) -> Option<i64> {
  let zone = scan.zone_of(rule);
  let start = rule.start.map_or(i64::MIN, |start| times::instant(zone, start.0));
  let heard: Vec<Heard> = wanted(on)
    .iter()
    .flat_map(|signal| scan.context.awaited(index, signal, start))
    .collect();
  let ids = name.strip_prefix("signal:").unwrap_or(name);
  let happened = |id: &str| heard.iter().find(|heard| heard.id == id).map(|heard| heard.happened);
  let last = happened(ids)
    .or_else(|| ids.split('+').map(happened).collect::<Option<Vec<_>>>()?.into_iter().max())?;
  scan.rests(zone, times::moved(zone, last, on.offset), Moves::AsSaid).map(|(at, _)| at)
}

/// When the signals told late rang, and the turns near such a ring of another promise.
pub(super) fn late_rings(scan: &Scan) -> Vec<LateRing> {
  let rules = scan.schedule.rules.iter().enumerate();
  rules
    .flat_map(|(index, rule)| match &rule.on {
      Some(on) => {
        let rang = scan.context.rang(index).into_iter();
        let late = rang.filter(|(_, at)| rang_late(scan, index, rule, on, *at));
        late
          .map(|(name, at)| LateRing {
            at,
            own: own_turn(scan, index, rule, on, &name),
          })
          .collect()
      }
      None => near_late(scan, index, rule),
    })
    .collect()
}

/// Whether a signal told late to an `each` rule without a `count`, or a turn near one, rang after the clock's last turn:
/// those told in time that rang since stand on what it took the reading past.
fn late_since_the_clock(scan: &Scan) -> bool {
  let Some(cursor) = scan.context.cursor() else { return false };
  let mut clock = None;
  let mut late = Vec::new();
  for (index, rule) in scan.schedule.rules.iter().enumerate() {
    if let Some(on) = &rule.on {
      if on.each && rule.count.is_none() {
        late.extend(scan.context.rang(index).into_values());
      }
      continue;
    }

    let beside: Vec<i64> = near_late_rung(scan, index, rule).iter().map(|ring| ring.at).collect();
    let last = scan.context.told(index).last;
    let late_last = match scan.context.beside(index) {
      Some(kept) => kept.late,
      None => beside.iter().max().is_some_and(|at| is_last(scan, index, rule, *at, last)),
    };
    if !late_last {
      clock = clock.max(last);
    }
    late.extend(beside);
  }

  late.into_iter().any(|at| at <= cursor && clock.is_none_or(|clock| at > clock))
}

/// Whether the rule gave no turn after the one at `at` up to `last`, when it was last told.
fn is_last(scan: &Scan, index: usize, rule: &Rule, at: i64, last: Option<i64>) -> bool {
  let Some(last) = last.filter(|last| *last > at) else { return true };
  let mut turns = Vec::new();
  read(scan, index, rule, at, (at, last), &mut turns);
  !turns
    .iter()
    .filter_map(|turn| scan.placed(turn))
    .any(|(rung, _)| rung > at && rung <= last)
}

/// The signals held back that the rule listens for, each with its turn: the last moment there is while another signal
/// the rule waits for was not heard. Each keeps how it was judged.
pub(super) fn held(scan: &Scan, index: usize, rule: &Rule, on: &On, read: i64) -> Vec<(i64, HeldSignal)> {
  let zone = scan.zone_of(rule);
  let bound = |bound: Option<WallTime>| bound.map(|bound| times::instant(zone, bound.0));
  let listening = Listening::new(scan, index, zone, on, (bound(rule.start), bound(rule.until)));
  // A rule that rings once waits for the turn it rings.
  let last = if on.each {
    i64::MIN
  } else {
    let complete = listening.complete();
    complete.map_or(i64::MAX, |(_, turn)| listening.rests((turn.at, turn.moves)))
  };
  listening
    .sets()
    .filter_map(|(set, awaited)| {
      let joint = listening.joint(&set)?;
      let stand = listening.beside(awaited, joint);
      let judged_by = listening.judged_by(awaited, &set, joint, read);
      let signal = HeldSignal(index, awaited.heard.id.clone(), judged_by);
      // One `except` drops beside the others may still ring once the reading has passed that day.
      let stands = [stand, awaited.stand].into_iter().filter(|stand| listening.holds(awaited, *stand));
      let turn = stands.map(|stand| listening.rests(listening.given(stand))).max()?;
      Some((turn.max(last), signal))
    })
    .collect()
}

/// When it happens, and at its deadline where it has not.
fn heard(reading: &mut Reading, on: &On) -> Reach {
  let (scan, zone) = (reading.scan, reading.zone);
  let until = reading.until.take();
  let listening = Listening::new(scan, reading.index, zone, on, (reading.start, until));
  let rang = scan.context.rang(reading.index);
  // The moment each came, and its turn.
  let mut happened: Vec<(i64, Given)> = if on.each {
    let each = listening.found.iter().flatten();
    each
      .map(|awaited| {
        let id = &awaited.heard.id;
        let (at, moves) =
          rang.get(id).map_or_else(|| listening.given(awaited.stand), |at| (*at, Moves::Rung));
        let given = Given {
          order: awaited.stand.order,
          at,
          name: Name::Signal(id.clone()),
          moves,
        };
        (awaited.heard.came, given)
      })
      .collect()
  } else {
    listening.complete().into_iter().collect()
  };
  happened.sort_by_key(|(at, _)| *at);

  let deadline = listening.deadline();
  let missed = deadline.filter(|by| happened.first().is_none_or(|(at, _)| at > by));
  let deadline_rung = deadline.and_then(|by| Some((by, *rang.get(&Name::Deadline(by).key())?)));
  let by_deadline = |by, at, moves| Given {
    order: by,
    at,
    name: Name::Deadline(by),
    moves,
  };
  let mut turns: Vec<Given> = missed.map(|by| by_deadline(by, by, Moves::AsSaid)).into_iter().collect();
  // A missed deadline is the one turn of a rule that rings once.
  if on.each || missed.is_none() {
    turns.extend(happened.into_iter().map(|(_, given)| given));
  }

  turns.sort_by(|one, other| (one.order, &one.name).cmp(&(other.order, &other.name)));
  if on.each {
    if let Some(count) = scan.schedule.rules[reading.index].count {
      let read = scan.context.cursor().unwrap_or(i64::MIN).max(reading.after);
      let past = |turn: &Given| listening.rung((turn.at, turn.moves)).is_none_or(|at| at <= read);
      // How many were told and not which, on a row an earlier version wrote or once its signals were let go of: as many
      // of the turns that rang by now.
      let told = usize::try_from(scan.context.told(reading.index).count).unwrap_or(usize::MAX);
      let rung = |turn: &Given| listening.rung((turn.at, turn.moves)).is_some_and(|at| at <= read);
      let gone = |(_, turn): &(usize, &mut Given)| turn.moves != Moves::Rung && rung(turn);
      let mut left_out = Vec::new();
      for (place, turn) in turns.iter_mut().enumerate().filter(gone).take(told.saturating_sub(rang.len())) {
        turn.at = listening.rests((turn.at, turn.moves));
        turn.moves = Moves::Rung;
        // One past the count spends it for a turn not named, and is taken for one the count had left out: a promise near
        // this one does not ring for it.
        if u32::try_from(place).is_ok_and(|place| place >= count) {
          left_out.push(turn.name.clone());
        }
      }

      turns = counted(turns, count, deadline_rung.map(|(by, at)| by_deadline(by, at, Moves::Rung)), past);
      let kept = turns.len();
      turns.retain(|turn| !left_out.contains(&turn.name));
      reading.left -= u32::try_from(kept - turns.len()).unwrap_or(0);
    }
  } else {
    turns.truncate(1);
    let told = scan.context.told(reading.index).last;
    if let Some(told) = told {
      turns = vec![rung_once(&listening, turns.pop(), rang, told)];
    } else if let [turn] = turns.as_mut_slice()
      && (listening.rests((turn.at, turn.moves)) <= reading.after
        || listening.edited_past_deadline(reading.after))
      && let Some(held) = listening.held_turn()
    {
      // A turn that went by untold, as in a pause, or that an edit past the deadline gives, is not the one a signal held
      // back still waits for.
      *turn = held;
    }
  }

  let fired = !turns.is_empty();
  let beyond = turns.iter().any(|turn| turn.at > reading.hi);
  for turn in turns {
    if !reading.moment(turn.name, turn.at, turn.moves) {
      return Reach::Ended;
    }
  }

  if beyond {
    Reach::More
  } else if until.is_some_and(|until| until <= reading.after) || (fired && !on.each) {
    Reach::Ended
  } else {
    Reach::Waiting
  }
}

/// The turns, in the order they count, a `count` leaves: the first so many, and never more with those that rang, though
/// what is heard later puts one before them. `past` says a turn will not ring any more, and `deadline` is the one that
/// rang, which a signal heard in time after it takes out of the turns.
fn counted(
  turns: Vec<Given>,
  count: u32,
  deadline: Option<Given>,
  past: impl Fn(&Given) -> bool,
) -> Vec<Given> {
  let count = usize::try_from(count).unwrap_or(usize::MAX);
  let placed = turns.into_iter().enumerate();
  let within = placed.filter(|(place, turn)| {
    let again = deadline.as_ref().is_some_and(|deadline| deadline.name == turn.name);
    !again && (*place < count || turn.moves == Moves::Rung)
  });
  let mut left: Vec<Given> = deadline.iter().cloned().chain(within.map(|(_, turn)| turn)).collect();
  left.sort_by_key(|turn| (turn.moves != Moves::Rung, past(turn)));
  left.truncate(count);
  left
}

/// The one turn of a rule that rings once and was told at `told`: as it rang, or for a row that does not say, `turn`, as
/// its signals give it now, but never past what was read.
fn rung_once(listening: &Listening, turn: Option<Given>, rang: BTreeMap<String, i64>, told: i64) -> Given {
  let rung = |name: Name, at: i64| Given {
    order: at,
    at,
    name,
    moves: Moves::Rung,
  };
  if let Some((name, at)) = rang.into_iter().next() {
    return rung(Name::Signal(name), at);
  }

  let read = told.min(listening.scan.context.cursor().unwrap_or(told));
  match turn {
    Some(turn) => rung(turn.name, listening.rests((turn.at, turn.moves)).min(read)),
    None => rung(Name::Signal(String::new()), read),
  }
}
