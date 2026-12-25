//! The turns of one rule between two moments, before `except`, `shift` and `changes` act on them.

use bmo_brain_client::{CountFrom, DaySet, Every, Near, On, Rule, Signal, Span, TimeSpec, Unit, WallTime};
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use chrono_tz::Tz;

use super::days::{self, Holidays};
use super::times::{self, DAY_MS, DayClock, MINUTE_MS};
use super::{Heard, Name, Scan, SourceTurn};

/// What still acts on a turn past the moment its rule gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Moves {
  /// `except`, and `shift` the way it says.
  AsSaid,
  /// `except`, and on a day off the next working day, whichever way `shift` says.
  Forward,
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
  for _ in 0..WALK {
    match reading.scan.context.source_turn(&near.of, near.edge, cursor) {
      SourceTurn::At(found) if found > cursor => {
        cursor = found;
        let at = times::moved(reading.zone, found, near.offset);
        if at > reading.hi {
          return reading.reach();
        }

        if !reading.moment(Name::At(at), at, Moves::AsSaid) {
          return Reach::Ended;
        }
      }
      SourceTurn::At(_) | SourceTurn::Ended => return Reach::Ended,
      SourceTurn::Waiting => {
        return if reading.until.is_some_and(|until| until <= reading.after) {
          Reach::Ended
        } else {
          Reach::Waiting
        };
      }
    }
  }

  Reach::Unfound
}

/// The turn of what was heard, as the rule gives it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Given {
  at: i64,
  name: Name,
  moves: Moves,
}

/// A signal the rule listens for.
struct Awaited {
  heard: Heard,
  /// Its offset after it happened. Never counted from the telling, whose lateness is forgotten once a later reading
  /// has passed it.
  turn: i64,
  /// The soonest it may ring, for one told late: as it was told, or as the pause it was told in ends.
  floor: Option<i64>,
}

impl Awaited {
  fn soonest(&self) -> i64 {
    self.floor.map_or(self.turn, |floor| self.turn.max(floor))
  }
}

/// An `on` rule and what it has heard of the signals it waits for.
struct Listening<'a, 'b> {
  scan: &'a Scan<'b>,
  zone: Tz,
  on: &'a On,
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
    start: Option<i64>,
    until: Option<i64>,
  ) -> Self {
    let wanted: Vec<Signal> = match &on.event {
      Some(event) => vec![Signal {
        event: event.clone(),
        subjects: on.subjects.clone(),
      }],
      None => on.all.clone(),
    };
    let mut listening = Self {
      scan,
      zone,
      on,
      found: Vec::new(),
    };
    for signal in &wanted {
      let mut heard = scan.context.awaited(index, signal, start.unwrap_or(i64::MIN));
      heard.retain(|heard| until.is_none_or(|until| heard.at <= until));
      let awaited = heard.into_iter().map(|heard| listening.awaited(heard)).collect();
      listening.found.push(awaited);
    }
    listening
  }

  fn awaited(&self, heard: Heard) -> Awaited {
    let turn = times::moved(self.zone, heard.happened, self.on.offset);
    let told = heard.earliest.map(|earliest| earliest.max(self.scan.resumes().unwrap_or(i64::MIN)));
    // One held back whose turn was read past, as where its pause was lifted, rings from then on.
    let floor = told.map(|floor| match self.scan.context.cursor() {
      Some(cursor) if heard.held && self.rests(self.placed(turn, floor)) <= cursor => floor.max(cursor + 1),
      _ => floor,
    });

    Awaited { heard, turn, floor }
  }

  /// Where a turn that may not ring before `floor` stands: where the schedule puts it, or once that is over, at
  /// `floor`.
  fn placed(&self, turn: i64, floor: i64) -> (i64, Moves) {
    let ahead = self.scan.rests(self.zone, turn, Moves::AsSaid).map_or(turn, |(at, _)| at) >= floor;
    if ahead { (turn, Moves::AsSaid) } else { (floor, Moves::Forward) }
  }

  fn given(&self, turn: i64, floor: Option<i64>) -> (i64, Moves) {
    floor.map_or((turn, Moves::AsSaid), |floor| self.placed(turn, floor))
  }

  /// When a turn rings; as its rule gives it where `except` drops it.
  fn rests(&self, (at, moves): (i64, Moves)) -> i64 {
    self.scan.rests(self.zone, at, moves).map_or(at, |(at, _)| at)
  }

  fn rests_of(&self, awaited: &Awaited) -> i64 {
    self.rests(self.given(awaited.turn, awaited.floor))
  }

  /// Whether a signal told late is kept for a later reading until its turn has rung, so a pause set before then holds
  /// it back too. One told in a pause without an end is not. One still waiting for another signal, or told once its
  /// rule was spent, is only where a pause or a day off holds its turn back.
  fn holds(&self, awaited: &Awaited) -> bool {
    let (Some(told), Some(floor)) = (awaited.heard.earliest, awaited.floor) else {
      return awaited.heard.held;
    };
    let resumes = self.scan.resumes();
    let paused = resumes.is_some_and(|resumes| told < resumes);
    let endless = self.scan.schedule.paused.is_some() && resumes.is_none();
    let (at, moves) = self.placed(awaited.turn, floor);
    let day_off = moves == Moves::Forward && self.rests((at, moves)) > at;
    awaited.heard.held || paused || (!endless && (day_off || self.owes(told)))
  }

  /// Whether every signal the rule waits for was heard, and for one that rings once, its turn had not gone by before
  /// `told`.
  fn owes(&self, told: i64) -> bool {
    let Some((turn, floor)) = self.complete() else { return false };
    let counted = self.found.iter().filter_map(|heard| heard.first()).map(|first| first.heard.at).max();
    let by = self.on.by.map(|by| times::instant(self.zone, by.0));
    let missed = by.is_some_and(|by| by < told && counted.is_some_and(|at| at > by));
    self.on.each || !(missed || self.rests(self.given(turn, floor)) < told)
  }

  /// The turn of a rule of several signals: their last, with the soonest it may ring; none while one was not heard.
  fn complete(&self) -> Option<(i64, Option<i64>)> {
    let firsts: Vec<&Awaited> = self
      .found
      .iter()
      .map(|awaited| awaited.iter().min_by_key(|awaited| awaited.soonest()))
      .collect::<Option<_>>()?;
    let floor = firsts.iter().filter_map(|awaited| awaited.floor).max();
    Some((firsts.iter().map(|awaited| awaited.turn).max()?, floor))
  }

  /// The earliest turn of a signal held back, beside the first of every other the rule waits for; none while one of
  /// those was not heard.
  fn held_turn(&self) -> Option<Given> {
    let each = self.found.iter().enumerate();
    let (place, held) = each
      .flat_map(|(place, awaited)| awaited.iter().map(move |awaited| (place, awaited)))
      .filter(|(_, awaited)| self.holds(awaited))
      .min_by_key(|(_, awaited)| self.rests_of(awaited))?;
    let mut set = self.found.iter().map(|awaited| awaited.first()).collect::<Option<Vec<_>>>()?;
    set[place] = held;
    let ids: Vec<_> = set.iter().map(|awaited| awaited.heard.id.as_str()).collect();
    let (at, moves) = self.given(held.turn, held.floor);
    Some(Given {
      at,
      name: Name::Signal(ids.join("+")),
      moves,
    })
  }
}

/// The signals held back that the rule listens for, each with its turn: the last moment there is while another signal
/// the rule waits for was not heard.
pub(super) fn held(scan: &Scan, index: usize, rule: &Rule, on: &On) -> Vec<(i64, String)> {
  let zone = scan.zone_of(rule);
  let bound = |bound: Option<WallTime>| bound.map(|bound| times::instant(zone, bound.0));
  let listening = Listening::new(scan, index, zone, on, bound(rule.start), bound(rule.until));
  // Only a rule of several signals waits for the last of them.
  let last = if on.event.is_some() {
    i64::MIN
  } else {
    let complete = listening.complete();
    complete.map_or(i64::MAX, |(turn, floor)| listening.rests(listening.given(turn, floor)))
  };
  let held = listening.found.iter().flatten().filter(|awaited| listening.holds(awaited));
  held
    .map(|awaited| (listening.rests_of(awaited).max(last), awaited.heard.id.clone()))
    .collect()
}

/// When it happens, and at its deadline where it has not.
fn heard(reading: &mut Reading, on: &On) -> Reach {
  let (scan, zone) = (reading.scan, reading.zone);
  let until = reading.until.take();
  let listening = Listening::new(scan, reading.index, zone, on, reading.start, until);
  let rang = scan.context.rang(reading.index);
  // The moment each counts from, and its turn.
  let mut happened: Vec<(i64, Given)> = if on.event.is_some() {
    let each = listening.found.iter().flatten();
    each
      .map(|awaited| {
        let id = &awaited.heard.id;
        let (at, moves) = rang
          .get(id)
          .map_or_else(|| listening.given(awaited.turn, awaited.floor), |at| (*at, Moves::Rung));
        let name = Name::Signal(id.clone());
        (awaited.heard.at, Given { at, name, moves })
      })
      .collect()
  } else {
    // Every one of them, at the moment the last first happened.
    let firsts: Option<Vec<_>> = listening.found.iter().map(|awaited| awaited.first()).collect();
    firsts
      .and_then(|firsts| {
        let counted = firsts.iter().map(|awaited| awaited.heard.at).max()?;
        let ids: Vec<_> = firsts.iter().map(|awaited| awaited.heard.id.as_str()).collect();
        let (turn, floor) = listening.complete()?;
        let (at, moves) = listening.given(turn, floor);
        let name = Name::Signal(ids.join("+"));
        Some((counted, Given { at, name, moves }))
      })
      .into_iter()
      .collect()
  };
  happened.sort();

  let deadline = on.by.map(|by| times::instant(reading.zone, by.0));
  let missed = deadline.filter(|by| happened.first().is_none_or(|(at, _)| at > by));
  let by_deadline = |by| Given {
    at: by,
    name: Name::Deadline(by),
    moves: Moves::AsSaid,
  };
  let mut turns: Vec<Given> = missed.map(by_deadline).into_iter().collect();
  // A missed deadline is the one turn of a rule that rings once.
  if on.each || missed.is_none() {
    turns.extend(happened.into_iter().map(|(_, given)| given));
  }

  turns.sort();
  let told = scan.context.told(reading.index).last.filter(|_| !on.each);
  if let Some(told) = told {
    // One told before its turn was kept beside it rang about when it was told.
    let (name, at) = rang.into_iter().next().unwrap_or_else(|| (String::new(), told));
    turns = vec![Given {
      at,
      name: Name::Signal(name),
      moves: Moves::Rung,
    }];
  } else if !on.each {
    // One put forward past a day off may ring before one its rule gave earlier.
    if turns.iter().any(|turn| turn.moves == Moves::Forward) {
      turns.sort_by_key(|turn| listening.rests((turn.at, turn.moves)));
    }
    turns.truncate(1);
    // A turn that went by untold, as in a pause, is not the one a signal held back still waits for.
    if let [turn] = turns.as_mut_slice()
      && listening.rests((turn.at, turn.moves)) <= reading.after
      && let Some(held) = listening.held_turn()
    {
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
