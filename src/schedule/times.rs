//! Wall-clock time in a zone and the times of a day. A time the clocks jump over moves forward by the jump; a
//! time they pass twice is its first passing.

use bmo_brain_client::{Place, Span, SunEvent, TimeSpec};
use chrono::{
  DateTime, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeDelta, TimeZone, Timelike,
};
use chrono_tz::Tz;
use sha2::{Digest, Sha256};
use sunrise::{Coordinates, SolarDay, SolarEvent};

pub(super) const MINUTE_MS: i64 = 60_000;
pub(super) const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

/// The IANA name of the zone this machine is set to.
pub fn machine_zone() -> Option<String> {
  iana_time_zone::get_timezone().ok()
}

/// The moment `local` is in `zone`, in milliseconds since the epoch.
pub fn instant(zone: Tz, local: NaiveDateTime) -> i64 {
  match zone.from_local_datetime(&local).earliest() {
    Some(found) => found.timestamp_millis(),
    None => {
      // Read by the offset that held before the jump, which lands as far past it as the time was into it.
      let before = zone.offset_from_utc_datetime(&(local - TimeDelta::days(1))).fix();
      (local - TimeDelta::seconds(i64::from(before.local_minus_utc())))
        .and_utc()
        .timestamp_millis()
    }
  }
}

/// What the clocks of `zone` show at `at`.
pub fn local(zone: Tz, at: i64) -> NaiveDateTime {
  DateTime::from_timestamp_millis(at)
    .unwrap_or_default()
    .with_timezone(&zone)
    .naive_local()
}

/// `date` moved by whole months, to the month's end where the month lacks the day.
pub(super) fn add_months(date: NaiveDate, months: i64) -> Option<NaiveDate> {
  let distance = Months::new(u32::try_from(months.unsigned_abs()).ok()?);
  if months < 0 {
    date.checked_sub_months(distance)
  } else {
    date.checked_add_months(distance)
  }
}

pub(super) fn add_days(date: NaiveDate, days: i64) -> Option<NaiveDate> {
  let distance = Days::new(days.unsigned_abs());
  if days < 0 { date.checked_sub_days(distance) } else { date.checked_add_days(distance) }
}

/// `at` moved by `span`: its dates on the zone's calendar, then its hours and minutes as elapsed time.
pub(super) fn moved(zone: Tz, at: i64, span: Span) -> i64 {
  let months = i64::from(span.years) * 12 + i64::from(span.months);
  let days = i64::from(span.weeks) * 7 + i64::from(span.days);
  let elapsed = (i64::from(span.hours) * 60 + i64::from(span.minutes)) * MINUTE_MS;
  if months == 0 && days == 0 {
    return at.saturating_add(elapsed);
  }

  let from = local(zone, at);
  let date = add_months(from.date(), months)
    .and_then(|date| add_days(date, days))
    .unwrap_or(from.date());

  instant(zone, date.and_time(from.time())).saturating_add(elapsed)
}

/// What a time of day is read against, besides its date.
#[derive(Clone, Copy)]
pub(super) struct DayClock<'a> {
  pub zone: Tz,
  pub place: Option<Place>,
  /// What tells one `any` window's choice from another's.
  pub seed: &'a str,
}

/// The moments `spec` names for `date`. A window past midnight runs into the next date.
pub(super) fn of_day(spec: &TimeSpec, date: NaiveDate, clock: DayClock) -> Vec<i64> {
  let at = |time: NaiveTime, past: i64| {
    let day = date.and_time(time) + TimeDelta::minutes(past);
    instant(clock.zone, day)
  };
  match *spec {
    TimeSpec::At(time) => vec![at(time, 0)],
    TimeSpec::Each { from, to, minutes } => (0..=window(from, to))
      .step_by(usize::try_from(minutes.max(1)).unwrap_or(1))
      .map(|past| at(from, past))
      .collect(),
    TimeSpec::Any { from, to } => {
      let hash = Sha256::digest(format!("{}/{date}/{from}/{to}", clock.seed));
      let drawn = hash.iter().take(8).fold(0u64, |sum, byte| (sum << 8) | u64::from(*byte));
      let width = window(from, to).unsigned_abs().max(1);
      vec![at(from, i64::try_from(drawn % width).unwrap_or(0))]
    }
    TimeSpec::Sun { event, offset } => sun(event, date, clock)
      .map(|found| found + i64::from(offset) * MINUTE_MS)
      .into_iter()
      .collect(),
  }
}

/// The minutes from `from` to `to`, past midnight where `to` is not after it.
fn window(from: NaiveTime, to: NaiveTime) -> i64 {
  let minute = |time: NaiveTime| i64::from(time.num_seconds_from_midnight()) / 60;
  (minute(to) - minute(from)).rem_euclid(24 * 60)
}

/// The sunrise or sunset that falls on `date` in the clock's zone; none where the sun does not cross the
/// horizon that day.
fn sun(event: SunEvent, date: NaiveDate, clock: DayClock) -> Option<i64> {
  let place = clock.place?;
  let coordinates = Coordinates::new(place.lat, place.lon)?;
  let event = match event {
    SunEvent::Rise => SolarEvent::Sunrise,
    SunEvent::Set => SolarEvent::Sunset,
  };
  // The library's day is the sun's at that longitude, which a zone far from it dates a day apart.
  [0, -1, 1]
    .into_iter()
    .filter_map(|apart| SolarDay::new(coordinates, add_days(date, apart)?).event_time(event))
    .map(|found| found.timestamp_millis())
    .find(|found| local(clock.zone, *found).date() == date)
}
