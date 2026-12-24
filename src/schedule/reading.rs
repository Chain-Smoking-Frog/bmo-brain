//! A settled schedule read back in English, so that whoever set it sees at once what was understood.

use bmo_brain_client::{
  AfterTurns, CountFrom, DayKind, DaySet, Edge, Every, LunarCalendar, NearSource, NthOf, On, Private,
  ReadTurn, Room, Rule, Schedule, ScheduleReading, Shift, Signal, Span, SunEvent, TimeSpec, Unit, WallTime,
};
use chrono::{Datelike, NaiveDateTime};
use chrono_tz::Tz;

use super::{Context, Invalid, Name, Next, check, next, times};

/// How many turns a reading lists.
const TURNS: usize = 5;

/// The most dates or times a sentence names one by one.
const NAMED: usize = 8;

/// The schedule in words, and its turns after `after`.
pub fn read(schedule: &Schedule, after: i64, context: &dyn Context) -> Result<ScheduleReading, Invalid> {
  let zone = check::zone(schedule.zone.as_deref().unwrap_or_default())?;
  let mut turns = Vec::new();
  let mut last = after;
  let then = loop {
    match next(schedule, last, context)? {
      Next::Due(due) if turns.len() < TURNS => {
        last = due.at;
        turns.push(ReadTurn {
          at: due.at,
          shown: shown(zone, due.at),
          unconfirmed: due.unconfirmed,
          turn: match due.name {
            Name::At(turn) => Some(turn),
            Name::Signal(_) | Name::Deadline(_) => None,
          },
        });
      }
      Next::Due(_) => break AfterTurns::More,
      Next::Waiting => break AfterTurns::Waiting,
      Next::Paused => break AfterTurns::Paused,
      Next::Ended => break AfterTurns::Ended,
      Next::Unfound => break AfterTurns::Unfound,
    }
  };

  Ok(ScheduleReading {
    words: words(schedule, after, zone),
    turns,
    then,
  })
}

/// A moment on the zone's clocks, with their offset.
pub fn shown(zone: Tz, at: i64) -> String {
  let utc = chrono::DateTime::from_timestamp_millis(at).unwrap_or_default().naive_utc();
  let offset = chrono::TimeZone::offset_from_utc_datetime(&zone, &utc);
  let local = times::local(zone, at);

  format!("{} {}", local.format("%a %Y-%m-%d %H:%M"), chrono::Offset::fix(&offset))
}

fn words(schedule: &Schedule, after: i64, zone: Tz) -> String {
  let mut said = Vec::new();
  let rules: Vec<String> = schedule.rules.iter().map(rule_words).collect();
  if !rules.is_empty() {
    said.push(capitalized(&rules.join("; and also ")));
  }

  if !schedule.also.is_empty() {
    let moments: Vec<NaiveDateTime> = schedule.also.iter().map(|also| also.0).collect();
    said.push(format!("Also at {}", moments_words(&moments)));
  }

  if !schedule.except.is_empty() {
    said.push(format!("Not on {}", days_words(&schedule.except)));
  }

  if let Some(shift) = schedule.shift {
    let to = if shift == Shift::Before { "before" } else { "after" };
    said.push(format!("A turn on a weekend or public holiday moves to the working day {to}"));
  }

  for change in &schedule.changes {
    let turn = moment(times::local(zone, change.turn));
    said.push(match change.to {
      Some(to) => format!("The turn of {turn} is moved to {}", moment(to.0)),
      None => format!("The turn of {turn} is skipped"),
    });
  }

  if !schedule.unless.is_empty() {
    let signals: Vec<String> = schedule.unless.iter().map(signal_words).collect();
    said.push(format!("A turn is skipped if {} since the one before", signals.join(" or ")));
  }

  if let Some(again) = &schedule.again {
    let until = again.until.as_ref().map(|signal| format!(" or until {}", signal_words(signal)));
    said.push(format!(
      "Told again every {} until done{}, at most {} more times",
      span_words(again.every),
      until.unwrap_or_default(),
      again.times
    ));
  }

  if let Some(condition) = &schedule.condition {
    said.push(format!("At each turn the one woken judges whether it is time: \"{condition}\""));
  }

  let over = |until: WallTime| times::instant(zone, until.0) <= after;
  if let Some(pause) = schedule.paused.filter(|pause| !pause.until.is_some_and(over)) {
    said.push(match pause.until {
      Some(until) => format!("Paused until {}", moment(until.0)),
      None => "Paused until resumed".to_owned(),
    });
  }

  match &schedule.room {
    Some(Room::Chat(room)) => said.push(format!("Wakes in room {room}")),
    Some(Room::Private(Private::Private)) => said.push(match &schedule.person {
      Some(person) => format!("Wakes in the personal chat of {person}"),
      None => "Wakes in the personal chat".to_owned(),
    }),
    None => {}
  }

  if let Some(zone) = &schedule.zone {
    said.push(format!("Times are {zone} time"));
  }

  if super::reads_holidays(schedule)
    && let Some(country) = &schedule.country
  {
    said.push(format!("Public holidays are those of {country}"));
  }

  format!("{}.", said.join(". "))
}

fn capitalized(words: &str) -> String {
  let mut letters = words.chars();
  letters
    .next()
    .map(|first| first.to_uppercase().chain(letters).collect())
    .unwrap_or_default()
}

fn moment(time: NaiveDateTime) -> String {
  time.format("%a %-d %B %Y %H:%M").to_string()
}

fn moments_words(moments: &[NaiveDateTime]) -> String {
  match (moments.len() > NAMED, moments.iter().min(), moments.iter().max()) {
    (true, Some(first), Some(last)) => {
      format!("{} listed times from {} to {}", moments.len(), moment(*first), moment(*last))
    }
    _ => joined(moments.iter().map(|time| moment(*time)).collect()),
  }
}

/// `a, b and c`.
fn joined(mut parts: Vec<String>) -> String {
  match parts.pop() {
    Some(last) if !parts.is_empty() => format!("{} and {last}", parts.join(", ")),
    last => last.unwrap_or_default(),
  }
}

fn counted(count: i64, unit: &str) -> String {
  if count == 1 { format!("1 {unit}") } else { format!("{count} {unit}s") }
}

fn ordinal(number: u32) -> String {
  let suffix = match (number % 10, number % 100) {
    (1, hundred) if hundred != 11 => "st",
    (2, hundred) if hundred != 12 => "nd",
    (3, hundred) if hundred != 13 => "rd",
    _ => "th",
  };
  format!("{number}{suffix}")
}

/// A place counted from the start, or from the end where negative: `2nd`, `last`, `2nd to last`.
fn place(number: i8) -> String {
  match number {
    -1 => "last".to_owned(),
    from_end if from_end < 0 => format!("{} to last", ordinal(u32::from(from_end.unsigned_abs()))),
    from_start => ordinal(u32::from(from_start.unsigned_abs())),
  }
}

fn span_words(span: Span) -> String {
  let parts = [
    (span.years, "year"),
    (span.months, "month"),
    (span.weeks, "week"),
    (span.days, "day"),
    (span.hours, "hour"),
    (span.minutes, "minute"),
  ];
  joined(
    parts
      .into_iter()
      .filter(|(count, _)| *count != 0)
      .map(|(count, unit)| counted(count.into(), unit))
      .collect(),
  )
}

/// `10 minutes before `, `1 day after `, or nothing where there is no offset.
fn offset_words(span: Span) -> String {
  let parts = [span.years, span.months, span.weeks, span.days, span.hours, span.minutes];
  if parts.iter().all(|part| *part == 0) {
    String::new()
  } else if parts.iter().all(|part| *part <= 0) {
    let back = Span {
      years: -span.years,
      months: -span.months,
      weeks: -span.weeks,
      days: -span.days,
      hours: -span.hours,
      minutes: -span.minutes,
    };
    format!("{} before ", span_words(back))
  } else if parts.iter().all(|part| *part >= 0) {
    format!("{} after ", span_words(span))
  } else {
    format!("offset by {} from ", span_words(span))
  }
}

fn rule_words(rule: &Rule) -> String {
  let mut words = if let Some(at) = &rule.at {
    let moments: Vec<NaiveDateTime> = at.iter().map(|at| at.0).collect();
    format!("once at {}", moments_words(&moments))
  } else if let Some(every) = &rule.every {
    every_words(every, rule.start.map(|start| start.0))
  } else if let Some(near) = &rule.near {
    let edge = match near.edge {
      Edge::Start => "the start",
      Edge::End => "the end",
      Edge::Done => "the completion",
    };
    let of = match &near.of {
      NearSource::Memory(id) => format!("promise #{id}"),
      NearSource::Anchor { unit, key } => format!("{unit} {key}"),
    };
    let offset = offset_words(near.offset);
    let when = if offset.is_empty() { "at " } else { &offset };
    format!("{when}{edge} of {of}")
  } else if let Some(on) = &rule.on {
    on_words(on)
  } else {
    String::new()
  };

  if let Some(zone) = &rule.zone {
    words.push_str(&format!(" ({zone} time)"));
  }

  if let Some(start) = rule.start.filter(|_| rule.every.is_some()) {
    words.push_str(&format!(", starting {}", moment(start.0)));
  }

  if let Some(until) = rule.until {
    words.push_str(&format!(", until {}", moment(until.0)));
  }

  if let Some(count) = rule.count {
    words.push_str(&format!(", {} in all", counted(count.into(), "time")));
  }

  words
}

fn every_words(every: &Every, start: Option<NaiveDateTime>) -> String {
  let unit = match every.unit {
    Unit::Minute => "minute",
    Unit::Hour => "hour",
    Unit::Day => "day",
    Unit::Week => "week",
    Unit::Month => "month",
    Unit::Year => "year",
  };
  let mut words = match every.n {
    1 => format!("every {unit}"),
    n => format!("every {n} {unit}s"),
  };
  if every.from == CountFrom::Done {
    words.push_str(" after the last one was done");
  }

  if !every.days.is_empty() {
    words.push_str(&format!(" on {}", days_words(&every.days)));
  } else if let Some(start) = start.filter(|_| every.from == CountFrom::Calendar) {
    // The day a rule without days takes is the one it starts on, which is said so that it can be corrected.
    match every.unit {
      Unit::Week => words.push_str(&format!(" on {}", start.format("%A"))),
      Unit::Month => words.push_str(&format!(" on the {} of the month", ordinal(start.day()))),
      Unit::Year => words.push_str(&format!(" on {}", start.format("%-d %B"))),
      Unit::Day | Unit::Minute | Unit::Hour => {}
    }
  }

  let dated = !matches!(every.unit, Unit::Minute | Unit::Hour);
  if !every.times.is_empty() {
    words.push_str(&format!(" {}", joined(every.times.iter().map(time_words).collect())));
  } else if let Some(start) = start.filter(|_| dated && every.from == CountFrom::Calendar) {
    words.push_str(&format!(" at {}", start.format("%H:%M")));
  }

  words
}

fn time_words(spec: &TimeSpec) -> String {
  match *spec {
    TimeSpec::At(time) => format!("at {}", time.format("%H:%M")),
    TimeSpec::Each { from, to, minutes } => format!(
      "every {} from {} to {}",
      counted(minutes.into(), "minute"),
      from.format("%H:%M"),
      to.format("%H:%M")
    ),
    TimeSpec::Any { from, to } => {
      format!("at a time drawn between {} and {}", from.format("%H:%M"), to.format("%H:%M"))
    }
    TimeSpec::Sun { event, offset } => {
      let sun = if event == SunEvent::Rise { "sunrise" } else { "sunset" };
      match offset {
        0 => format!("at {sun}"),
        late if late > 0 => format!("{} after {sun}", counted(late.into(), "minute")),
        early => format!("{} before {sun}", counted(early.unsigned_abs().into(), "minute")),
      }
    }
  }
}

fn signal_words(signal: &Signal) -> String {
  let subjects: Vec<String> = signal
    .subjects
    .iter()
    .map(|subject| format!("{} {}", subject.kind, subject.key))
    .collect();
  let about = if subjects.is_empty() { String::new() } else { format!(" ({})", subjects.join(", ")) };
  format!("`{}`{about} happens", signal.event)
}

fn on_words(on: &On) -> String {
  let happening = match &on.event {
    Some(event) => signal_words(&Signal {
      event: event.clone(),
      subjects: on.subjects.clone(),
    }),
    None => format!("all of these have happened: {}", joined(on.all.iter().map(signal_words).collect())),
  };
  let when = if on.each { "each time" } else { "the first time" };
  let mut words = format!("{}{when} {happening}", offset_words(on.offset));
  if let Some(by) = on.by {
    words.push_str(&format!(", or at {} if it has not by then", moment(by.0)));
  }

  words
}

fn days_words(sets: &[DaySet]) -> String {
  sets.iter().map(set_words).collect::<Vec<_>>().join(", or ")
}

fn set_words(set: &DaySet) -> String {
  let mut parts = Vec::new();
  if !set.weekdays.is_empty() {
    let names = set.weekdays.iter().map(|day| format!("{day:?}s")).collect();
    parts.push(joined(names));
  }

  parts.extend(set.kinds.iter().map(|kind| {
    match kind {
      DayKind::Weekday => "weekdays (Monday to Friday)",
      DayKind::Weekend => "weekends",
      DayKind::Workday => "working days",
      DayKind::Off => "days off (weekends and public holidays)",
    }
    .to_owned()
  }));
  if let Some(names) = &set.holiday {
    parts.push(if names.is_empty() {
      "public holidays".to_owned()
    } else {
      format!("the public holidays {}", joined(names.clone()))
    });
  }

  if !set.nth.is_empty() {
    let places = set.nth.iter().map(|nth| {
      let of = match nth.of {
        NthOf::Weekday => "weekday".to_owned(),
        NthOf::Workday => "working day".to_owned(),
        named => format!("{named:?}"),
      };
      format!("the {} {of} of the month", place(nth.n))
    });
    parts.push(joined(places.collect()));
  }

  if !set.month_days.is_empty() {
    let days = set.month_days.iter().map(|day| format!("the {} day", place(*day))).collect();
    parts.push(format!("{} of the month", joined(days)));
  }

  if !set.months.is_empty() {
    let months = set.months.iter().filter_map(|month| chrono::Month::try_from(*month).ok());
    parts.push(format!("days in {}", joined(months.map(|month| month.name().to_owned()).collect())));
  }

  if !set.year_days.is_empty() {
    let days = set.year_days.iter().filter_map(|day| {
      let month = chrono::Month::try_from(day.month).ok()?;
      Some(format!("{} {}", day.day, month.name()))
    });
    parts.push(joined(days.collect()));
  }

  if let Some(lunar) = &set.lunar {
    let calendar = if lunar.calendar == LunarCalendar::Korean { "Korean" } else { "Chinese" };
    let dates = lunar.dates.iter().map(|date| {
      let leap = if date.leap { "leap " } else { "" };
      format!("the {} day of {leap}month {}", place(date.day), date.month)
    });
    parts.push(format!("{} of the {calendar} lunar calendar", joined(dates.collect())));
  }

  if !set.dates.is_empty() {
    let dates: Vec<String> = set.dates.iter().map(|date| date.format("%-d %B %Y").to_string()).collect();
    parts.push(match (dates.len() > NAMED, dates.first(), dates.last()) {
      (true, Some(first), Some(last)) => format!("{} listed dates from {first} to {last}", dates.len()),
      _ => joined(dates),
    });
  }

  if let Some(range) = set.range {
    parts.push(format!(
      "days from {} to {}",
      range.from.format("%-d %B %Y"),
      range.to.format("%-d %B %Y")
    ));
  }

  // A set takes the days that meet every part of it.
  parts.join(" that are also ")
}
