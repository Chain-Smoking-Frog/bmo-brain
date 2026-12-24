//! Public holidays by country. Each country's file under `holidays/` names its holidays, the years somebody
//! checked and how a day lost to a weekend or to another holiday is made up. A year somebody tabled stands in
//! place of the file's, and a country with neither has no answer.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use bmo_brain_client::{DaySet, Schedule};
use chrono::{Datelike, Days, NaiveDate, Weekday};
use serde::Deserialize;

use super::days::{self, Holidays};
use super::{DayHoliday, reads_holidays};

/// One year's holidays by date.
pub type Year = BTreeMap<NaiveDate, Vec<String>>;

/// The name of a day made up for a holiday.
const SUBSTITUTE: &str = "substitute";

/// The name of a day that is a holiday for standing between two.
const BRIDGE: &str = "citizens-holiday";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Country {
  confirmed: Vec<i32>,
  substitute: Substitute,
  #[serde(default)]
  bridge: bool,
  holiday: Vec<Holiday>,
}

/// Where a lost day is made up: on the next working day, or the working day nearest the weekend's.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Substitute {
  Next,
  Nearest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Holiday {
  name: String,
  days: DaySet,
  /// The first year it is one.
  since: Option<i32>,
  /// What loses it, to be made up.
  #[serde(default)]
  substituted: Vec<Lost>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Lost {
  Saturday,
  Sunday,
  /// Another holiday on the same working day.
  Overlap,
}

static COUNTRIES: LazyLock<HashMap<&str, Country>> = LazyLock::new(|| {
  let files = [
    ("KR", include_str!("holidays/kr.toml")),
    ("US", include_str!("holidays/us.toml")),
    ("JP", include_str!("holidays/jp.toml")),
  ];
  let read = |(code, text)| (code, toml::from_str(text).expect("a holiday file of the repository"));

  files.into_iter().map(read).collect()
});

type Computed = HashMap<(&'static str, i32), Arc<Year>>;

static COMPUTED: LazyLock<Mutex<Computed>> = LazyLock::new(Mutex::default);

/// Whether a file lists the country's holidays.
pub fn knows(country: &str) -> bool {
  COUNTRIES.contains_key(country)
}

/// The country a schedule reads the holidays of and nothing answers for, which refuses it as it is written.
pub fn unknown_country(schedule: &Schedule, tabled: bool) -> Option<&str> {
  let country = schedule.country.as_deref()?;
  (!tabled && !knows(country) && reads_holidays(schedule)).then_some(country)
}

/// The holidays `date` is in `country`: as its year was tabled, else as the country's file computes it, marked
/// unconfirmed in a year nobody checked. None where neither stands.
pub fn holiday(country: &str, date: NaiveDate, tabled: Option<&Year>) -> Option<DayHoliday> {
  let answer = |year: &Year, confirmed| DayHoliday {
    names: year.get(&date).cloned().unwrap_or_default(),
    confirmed,
  };
  if let Some(tabled) = tabled {
    return Some(answer(tabled, true));
  }

  let (code, file) = COUNTRIES.get_key_value(country)?;
  let mut computed = COMPUTED.lock().unwrap_or_else(PoisonError::into_inner);
  let year = computed
    .entry((code, date.year()))
    .or_insert_with(|| Arc::new(compute(file, date.year())));

  Some(answer(year, file.confirmed.contains(&date.year())))
}

/// The holidays of `year`, those made up from its neighbours' among them.
fn compute(country: &Country, year: i32) -> Year {
  // No holiday of these files is named by a working day, so matching them asks no holidays.
  let holidays = Holidays::none();
  let mut named: BTreeMap<NaiveDate, Vec<&Holiday>> = BTreeMap::new();
  let first = NaiveDate::from_ymd_opt(year - 1, 12, 1);
  let last = NaiveDate::from_ymd_opt(year + 1, 1, 31);
  let (Some(first), Some(last)) = (first, last) else { return Year::new() };
  for date in first.iter_days().take_while(|date| *date <= last) {
    let found: Vec<&Holiday> = country
      .holiday
      .iter()
      .filter(|holiday| holiday.since.is_none_or(|since| date.year() >= since))
      .filter(|holiday| days::any(std::slice::from_ref(&holiday.days), date, &holidays))
      .collect();
    if !found.is_empty() {
      named.insert(date, found);
    }
  }

  let mut all: Year = named
    .iter()
    .map(|(date, found)| (*date, found.iter().map(|holiday| holiday.name.clone()).collect()))
    .collect();
  for (date, found) in &named {
    for _ in 0..lost(*date, found) {
      if let Some(day) = made_up(country.substitute, *date, &all) {
        all.entry(day).or_default().push(SUBSTITUTE.to_owned());
      }
    }
  }

  if country.bridge {
    let between: Vec<NaiveDate> = named
      .keys()
      .filter_map(|date| {
        let middle = date.succ_opt()?;
        let after = middle.succ_opt()?;
        (!all.contains_key(&middle) && named.contains_key(&after)).then_some(middle)
      })
      .collect();
    for day in between {
      all.entry(day).or_default().push(BRIDGE.to_owned());
    }
  }

  all.retain(|date, _| date.year() == year);
  all
}

/// How many days are to be made up for the holidays of one date.
fn lost(date: NaiveDate, found: &[&Holiday]) -> usize {
  let losing = |by: Lost| found.iter().filter(|holiday| holiday.substituted.contains(&by)).count();
  match date.weekday() {
    Weekday::Sat => losing(Lost::Saturday),
    Weekday::Sun => losing(Lost::Sunday),
    _ if losing(Lost::Overlap) > 0 => found.len() - 1,
    _ => 0,
  }
}

fn made_up(substitute: Substitute, lost: NaiveDate, taken: &Year) -> Option<NaiveDate> {
  match substitute {
    Substitute::Nearest if lost.weekday() == Weekday::Sat => lost.pred_opt(),
    Substitute::Nearest => lost.succ_opt(),
    Substitute::Next => (1..=31)
      .filter_map(|step| lost.checked_add_days(Days::new(step)))
      .find(|day| !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) && !taken.contains_key(day)),
  }
}
