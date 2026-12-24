//! Refusing a schedule that cannot be read as written, and settling what it leaves to the moment of writing.

use bmo_brain_client::{
  CountFrom, DayKind, DaySet, NthOf, Rule, Schedule, Signal, Span, TimeSpec, Unit, WallTime,
};
use chrono::{DurationRound, TimeDelta, Timelike};
use chrono_tz::Tz;

use super::Invalid;
use super::times;

/// What a schedule takes where it names none.
#[derive(Debug, Clone, Copy)]
pub struct Defaults<'a> {
  pub zone: &'a str,
  pub country: Option<&'a str>,
}

/// The most turns a rule counts.
const MOST_COUNT: u32 = 100_000;

/// The least minutes between the turns of a schedule that carries a condition.
const CONDITION_MINUTES: i64 = 5;

fn refuse<T>(why: impl Into<String>) -> Result<T, Invalid> {
  Err(Invalid(why.into()))
}

fn require(holds: bool, why: &str) -> Result<(), Invalid> {
  if holds { Ok(()) } else { refuse(why) }
}

pub(super) fn zone(name: &str) -> Result<Tz, Invalid> {
  name.parse().or_else(|_| refuse(format!("`{name}` is no IANA time zone.")))
}

/// The schedule as it is stored: its zone and country named, `in` turned into `at`, and `start` fixed at `now`
/// for the rules that count or listen from it.
pub fn settle(mut schedule: Schedule, now: i64, defaults: Defaults) -> Result<Schedule, Invalid> {
  let named = schedule.zone.get_or_insert_with(|| defaults.zone.to_owned());
  let own = zone(named)?;
  if schedule.country.is_none() {
    schedule.country = defaults.country.map(str::to_owned);
  }

  if let Some(country) = &mut schedule.country {
    country.make_ascii_uppercase();
  }

  for rule in &mut schedule.rules {
    let mut local = rule.zone.as_deref().map(zone).transpose()?.unwrap_or(own);
    if let Some(span) = rule.after.take() {
      require(rule.at.is_none(), "A rule takes one of `at` and `in`.")?;
      bounded(span)?;
      let due = times::moved(local, now, span).div_euclid(1000) * 1000;
      // The second passing of a repeated hour has no wall-clock name of its own.
      if times::instant(local, times::local(local, due)) != due {
        local = Tz::UTC;
        rule.zone = Some(local.name().to_owned());
      }

      rule.at = Some(vec![WallTime(times::local(local, due))]);
    }

    if rule.start.is_none() {
      settle_start(rule, local, now);
    }
  }

  check(&schedule)?;
  Ok(schedule)
}

/// Where a rule that counts or listens starts, so that the moment of writing is never one of its turns.
fn settle_start(rule: &mut Rule, zone: Tz, now: i64) {
  let written = times::local(zone, now);
  let written = written.duration_trunc(TimeDelta::seconds(1)).unwrap_or(written);
  let Some(every) = &mut rule.every else {
    rule.start = (rule.on.is_some() || rule.near.is_some()).then_some(WallTime(written));
    return;
  };

  // The first turn of a chain, and of elapsed time, is one step from now.
  if every.from == CountFrom::Done || matches!(every.unit, Unit::Minute | Unit::Hour) {
    let n = i32::try_from(every.n).unwrap_or(i32::MAX);
    let mut step = Span::default();
    *match every.unit {
      Unit::Minute => &mut step.minutes,
      Unit::Hour => &mut step.hours,
      Unit::Day => &mut step.days,
      Unit::Week => &mut step.weeks,
      Unit::Month => &mut step.months,
      Unit::Year => &mut step.years,
    } = n;
    let due = times::moved(zone, times::instant(zone, written), step);
    rule.start = Some(WallTime(times::local(zone, due)));
    let dated = !matches!(every.unit, Unit::Minute | Unit::Hour);
    if dated && !every.times.is_empty() {
      rule.start = rule.start.map(|start| WallTime(start.0.date().into()));
    }

    return;
  }

  // A date's turn takes the time of writing, and counting begins just past it.
  if every.times.is_empty() {
    every.times.push(TimeSpec::At(written.time()));
  }

  rule.start = Some(WallTime(written + TimeDelta::seconds(1)));
}

/// Whether a settled schedule can be read.
pub fn check(schedule: &Schedule) -> Result<(), Invalid> {
  zone(schedule.zone.as_deref().unwrap_or_default())?;
  require(
    !schedule.rules.is_empty() || !schedule.also.is_empty(),
    "A schedule names at least one turn.",
  )?;
  if let Some(place) = schedule.place {
    require(
      place.lat.abs() <= 90.0 && place.lon.abs() <= 180.0,
      "`place` is a latitude and a longitude.",
    )?;
  }

  let coded = schedule
    .country
    .as_deref()
    .is_none_or(|code| code.len() == 2 && code.bytes().all(|byte| byte.is_ascii_uppercase()));
  require(coded, "`country` is a two-letter ISO 3166 code.")?;
  let condition = schedule.condition.as_deref();
  require(condition.is_none_or(|words| !words.trim().is_empty()), "`condition` is said in words.")?;
  for rule in &schedule.rules {
    check_rule(rule, schedule)?;
  }

  for set in &schedule.except {
    check_days(set)?;
  }

  for signal in &schedule.unless {
    check_signal(signal)?;
  }

  if let Some(again) = &schedule.again {
    bounded(again.every)?;
    let minutes = minutes_of(again.every);
    let parts = [again.every.years, again.every.months, again.every.weeks, again.every.days];
    let forward = parts.iter().chain([&again.every.hours, &again.every.minutes]).all(|part| *part >= 0);
    require(forward && minutes >= 1, "`again.every` is a minute or longer.")?;
    require(again.times >= 1, "`again.times` is 1 or more.")?;
    require(
      condition.is_none() || minutes >= CONDITION_MINUTES,
      "With a `condition`, turns are 5 minutes apart or more.",
    )?;
    again.until.as_ref().map_or(Ok(()), check_signal)?;
  }

  let mut turns: Vec<i64> = schedule.changes.iter().map(|change| change.turn).collect();
  turns.sort_unstable();
  let distinct = turns.windows(2).all(|pair| pair[0] != pair[1]);
  require(distinct, "`changes` names a turn once.")?;

  if reads_holidays(schedule) {
    require(schedule.country.is_some(), "A schedule that reads public holidays names its `country`.")?;
  }

  Ok(())
}

fn check_rule(rule: &Rule, schedule: &Schedule) -> Result<(), Invalid> {
  let kinds = [
    rule.at.is_some(),
    rule.after.is_some(),
    rule.every.is_some(),
    rule.near.is_some(),
    rule.on.is_some(),
  ];
  require(
    kinds.iter().filter(|kind| **kind).count() == 1,
    "A rule is exactly one of `at`, `in`, `every`, `near` and `on`.",
  )?;
  require(rule.after.is_none(), "`in` is settled into `at` as the schedule is written.")?;
  rule.zone.as_deref().map(zone).transpose()?;
  require(
    rule.count.is_none_or(|count| (1..=MOST_COUNT).contains(&count)),
    "`count` is from 1 to 100000.",
  )?;
  require(rule.at.as_ref().is_none_or(|at| !at.is_empty()), "`at` names a date and time.")?;

  if let Some(every) = &rule.every {
    require(rule.start.is_some(), "`every` counts from a `start`.")?;
    require((1..=100_000).contains(&every.n), "`every.n` is from 1 to 100000.")?;
    let short = matches!(every.unit, Unit::Minute | Unit::Hour);
    require(
      !short || every.times.is_empty(),
      "Minutes and hours take no `times`; a window of the day is an `each` time of a longer unit.",
    )?;
    if schedule.condition.is_some() {
      let apart = every.unit != Unit::Minute || i64::from(every.n) >= CONDITION_MINUTES;
      require(apart, "With a `condition`, turns are 5 minutes apart or more.")?;
    }

    for set in &every.days {
      check_days(set)?;
    }

    for spec in &every.times {
      check_time(spec, schedule)?;
    }
  }

  if let Some(near) = &rule.near {
    bounded(near.offset)?;
  }

  if let Some(on) = &rule.on {
    bounded(on.offset)?;
    require(on.event.is_some() == on.all.is_empty(), "`on` takes one of `event` and `all`.")?;
    require(
      on.event.is_some() || on.subjects.is_empty(),
      "With `all`, each signal names its subjects.",
    )?;
    require(on.event.is_some() || !on.each, "`all` happens once; it takes no `each`.")?;
    require(on.event.as_deref() != Some(""), "A signal names its event.")?;
    for signal in &on.all {
      check_signal(signal)?;
    }
  }

  Ok(())
}

fn check_signal(signal: &Signal) -> Result<(), Invalid> {
  require(!signal.event.is_empty(), "A signal names its event.")
}

fn check_time(spec: &TimeSpec, schedule: &Schedule) -> Result<(), Invalid> {
  match *spec {
    TimeSpec::At(_) => Ok(()),
    TimeSpec::Each { from, to, minutes } => {
      require(from != to, "A window's `from` and `to` differ.")?;
      require(from.second() == 0 && to.second() == 0, "A window is told in whole minutes.")?;
      require((1..24 * 60).contains(&minutes), "A window's `minutes` is from 1 to 1439.")?;
      require(
        schedule.condition.is_none() || i64::from(minutes) >= CONDITION_MINUTES,
        "With a `condition`, turns are 5 minutes apart or more.",
      )
    }
    TimeSpec::Any { from, to } => require(from != to, "A window's `from` and `to` differ."),
    TimeSpec::Sun { offset, .. } => {
      require(schedule.place.is_some(), "A time by the sun needs the schedule's `place`.")?;
      require(offset.abs() <= 12 * 60, "A time by the sun is within 12 hours of it.")
    }
  }
}

fn check_days(set: &DaySet) -> Result<(), Invalid> {
  require(*set != DaySet::default(), "A set of days names something.")?;
  require(
    set.month_days.iter().all(|day| *day != 0 && (-31..=31).contains(day)),
    "A day of the month is from 1 to 31, or -1 to -31 from its end.",
  )?;
  require(
    set.nth.iter().all(|nth| nth.n != 0 && (-5..=5).contains(&nth.n)),
    "`nth.n` is 1 to 5 or -1 to -5.",
  )?;
  require(set.months.iter().all(|month| (1..=12).contains(month)), "A month is from 1 to 12.")?;
  require(
    set
      .year_days
      .iter()
      .all(|day| (1..=12).contains(&day.month) && (1..=31).contains(&day.day)),
    "A day of the year is a month and a day of it.",
  )?;
  require(
    set.range.is_none_or(|range| range.from <= range.to),
    "A range ends on or after its start.",
  )?;
  if let Some(lunar) = &set.lunar {
    require(!lunar.dates.is_empty(), "`lunar` names its dates.")?;
    require(
      lunar
        .dates
        .iter()
        .all(|date| (1..=12).contains(&date.month) && date.day != 0 && (-30..=30).contains(&date.day)),
      "A lunar date is a month from 1 to 12 and a day from 1 to 30, or -1 from the month's end.",
    )?;
  }

  Ok(())
}

fn minutes_of(span: Span) -> i64 {
  let days = i64::from(span.years) * 365
    + i64::from(span.months) * 28
    + i64::from(span.weeks) * 7
    + i64::from(span.days);
  days * 24 * 60 + i64::from(span.hours) * 60 + i64::from(span.minutes)
}

/// Whether a span stays within what a calendar can be moved by.
fn bounded(span: Span) -> Result<(), Invalid> {
  let longest = 200 * 366 * 24 * 60;
  require(minutes_of(span).abs() <= longest, "A span is 200 years at most.")
}

fn set_reads_holidays(set: &DaySet) -> bool {
  set.holiday.is_some()
    || set.kinds.iter().any(|kind| matches!(kind, DayKind::Workday | DayKind::Off))
    || set.nth.iter().any(|nth| nth.of == NthOf::Workday)
}

/// Whether reading the schedule asks which days are public holidays.
pub fn reads_holidays(schedule: &Schedule) -> bool {
  let days = schedule
    .rules
    .iter()
    .filter_map(|rule| rule.every.as_ref())
    .flat_map(|every| &every.days);
  schedule.shift.is_some() || days.chain(&schedule.except).any(set_reads_holidays)
}
