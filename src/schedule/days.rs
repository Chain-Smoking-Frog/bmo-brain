//! Which dates a set of days takes: the calendar's, the public holidays' and the lunisolar calendars'.

use std::cell::Cell;

use bmo_brain_client::{DayKind, DaySet, Lunar, LunarCalendar, Nth, NthOf, Weekday};
use chrono::{Datelike, Days, NaiveDate};
use icu_calendar::cal::{ChineseTraditional, KoreanTraditional};
use icu_calendar::{AsCalendar, Date};

use super::Context;

/// The public holidays of one country, noting whether any answer was for a year nobody confirmed.
pub(super) struct Holidays<'a> {
  /// Who says, and of which country; none where no day is asked about.
  lookup: Option<(&'a dyn Context, &'a str)>,
  unconfirmed: Cell<bool>,
}

impl<'a> Holidays<'a> {
  pub(super) fn new(context: &'a dyn Context, country: &'a str) -> Self {
    Self {
      lookup: Some((context, country)),
      unconfirmed: Cell::new(false),
    }
  }

  pub(super) fn none() -> Self {
    Self {
      lookup: None,
      unconfirmed: Cell::new(false),
    }
  }

  /// Whether an unconfirmed answer was given since this was last asked.
  pub(super) fn take_unconfirmed(&self) -> bool {
    self.unconfirmed.replace(false)
  }

  fn names(&self, date: NaiveDate) -> Vec<String> {
    let Some((context, country)) = self.lookup else { return Vec::new() };
    let day = context.holiday(country, date);
    if !day.confirmed {
      self.unconfirmed.set(true);
    }

    day.names
  }

  fn is_holiday(&self, date: NaiveDate) -> bool {
    !self.names(date).is_empty()
  }

  /// A weekend day or a public holiday.
  pub(super) fn is_off(&self, date: NaiveDate) -> bool {
    is_weekend(date) || self.is_holiday(date)
  }
}

pub(super) fn any(sets: &[DaySet], date: NaiveDate, holidays: &Holidays) -> bool {
  sets.iter().any(|set| matches(set, date, holidays))
}

fn matches(set: &DaySet, date: NaiveDate, holidays: &Holidays) -> bool {
  (set.weekdays.is_empty() || set.weekdays.iter().any(|day| number(*day) == weekday_of(date)))
    && (set.months.is_empty() || set.months.iter().any(|month| u32::from(*month) == date.month()))
    && (set.dates.is_empty() || set.dates.contains(&date))
    && set.range.is_none_or(|range| range.from <= date && date <= range.to)
    && (set.month_days.is_empty() || set.month_days.iter().any(|day| is_month_day(date, *day)))
    && (set.year_days.is_empty()
      || set.year_days.iter().any(|day| {
        u32::from(day.month) == date.month() && u32::from(day.day).min(month_length(date)) == date.day()
      }))
    && set.lunar.as_ref().is_none_or(|lunar| is_lunar_day(date, lunar))
    && (set.nth.is_empty() || set.nth.iter().any(|nth| is_nth(date, *nth, holidays)))
    && (set.kinds.is_empty() || set.kinds.iter().any(|kind| is_kind(date, *kind, holidays)))
    && set.holiday.as_ref().is_none_or(|wanted| {
      let names = holidays.names(date);
      !names.is_empty() && (wanted.is_empty() || names.iter().any(|name| wanted.contains(name)))
    })
}

/// Monday is 0.
fn weekday_of(date: NaiveDate) -> u32 {
  date.weekday().num_days_from_monday()
}

fn number(day: Weekday) -> u32 {
  day as u32
}

fn is_weekend(date: NaiveDate) -> bool {
  weekday_of(date) >= 5
}

fn is_kind(date: NaiveDate, kind: DayKind, holidays: &Holidays) -> bool {
  match kind {
    DayKind::Weekday => !is_weekend(date),
    DayKind::Weekend => is_weekend(date),
    DayKind::Workday => !holidays.is_off(date),
    DayKind::Off => holidays.is_off(date),
  }
}

pub(super) fn month_length(date: NaiveDate) -> u32 {
  u32::from(date.num_days_in_month())
}

fn is_month_day(date: NaiveDate, day: i8) -> bool {
  let length = month_length(date);
  let wanted = if day < 0 {
    (length + 1).saturating_sub(u32::from(day.unsigned_abs()))
  } else {
    u32::from(day.unsigned_abs()).min(length)
  };

  date.day() == wanted
}

fn is_nth(date: NaiveDate, nth: Nth, holidays: &Holidays) -> bool {
  let counts = |day: NaiveDate| match nth.of {
    NthOf::Weekday => !is_weekend(day),
    NthOf::Workday => !holidays.is_off(day),
    named => weekday_of(day) == named as u32,
  };
  if !counts(date) {
    return false;
  }

  // Its place among the month's such days, from the start or from the end.
  let beyond = if nth.n > 0 { 1..date.day() } else { date.day() + 1..month_length(date) + 1 };
  let others = beyond.filter_map(|day| date.with_day(day)).filter(|day| counts(*day)).count();

  others + 1 == usize::from(nth.n.unsigned_abs())
}

struct LunarDay {
  month: u8,
  leap: bool,
  day: u8,
  month_length: u8,
}

fn lunar_day<C: AsCalendar>(date: Date<C>) -> LunarDay {
  let month = date.month().to_input();
  LunarDay {
    month: month.number(),
    leap: month.is_leap(),
    day: date.day_of_month().0,
    month_length: date.days_in_month(),
  }
}

fn is_lunar_day(date: NaiveDate, lunar: &Lunar) -> bool {
  // A chrono date's month and day always make an ISO date.
  let Ok(iso) = Date::try_new_iso(date.year(), date.month() as u8, date.day() as u8) else {
    return false;
  };
  let here = match lunar.calendar {
    LunarCalendar::Korean => lunar_day(iso.to_calendar(KoreanTraditional::new())),
    LunarCalendar::Chinese => lunar_day(iso.to_calendar(ChineseTraditional::new())),
  };

  lunar.dates.iter().any(|wanted| {
    let day = if wanted.day < 0 {
      (here.month_length + 1).saturating_sub(wanted.day.unsigned_abs())
    } else {
      wanted.day.unsigned_abs().min(here.month_length)
    };

    wanted.month == here.month && wanted.leap == here.leap && day == here.day
  })
}

/// The first date from `date`, one step of `forward` at a time, that is neither a weekend day nor a public
/// holiday; `date` itself where none stands within a month.
pub(super) fn working_day(date: NaiveDate, forward: bool, holidays: &Holidays) -> NaiveDate {
  (0..=31)
    .filter_map(|step| {
      if forward {
        date.checked_add_days(Days::new(step))
      } else {
        date.checked_sub_days(Days::new(step))
      }
    })
    .find(|day| !holidays.is_off(*day))
    .unwrap_or(date)
}
