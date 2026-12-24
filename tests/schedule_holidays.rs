//! Public holidays by country: the days made up for lost ones, a year somebody tabled, and a country nothing
//! answers for.

use bmo_brain::schedule::{Year, holiday, knows, unknown_country};
use chrono::Datelike;
use serde_json::json;

use crate::support::schedule::{date, settled};

fn of(country: &str, year: i32) -> Vec<String> {
  let start = date(&format!("{year}-01-01"));
  let days = start.iter_days().take_while(|day| day.year() == year);
  let holidays = days.filter(|day| !holiday(country, *day, None).expect("a country").names.is_empty());
  holidays.map(|day| day.format("%m-%d").to_string()).collect()
}

/// The dates of the almanacs announced for those years (the Korea AeroSpace Administration's for 2027).
#[test]
fn koreas_holidays_and_their_substitutes() {
  let held_2026 = [
    "01-01", "02-16", "02-17", "02-18", "03-01", "03-02", "05-01", "05-05", "05-24", "05-25", "06-03",
    "06-06", "07-17", "08-15", "08-17", "09-24", "09-25", "09-26", "10-03", "10-05", "10-09", "12-25",
  ];
  let held_2027 = [
    "01-01", "02-06", "02-07", "02-08", "02-09", "03-01", "05-01", "05-03", "05-05", "05-13", "06-06",
    "07-17", "07-19", "08-15", "08-16", "09-14", "09-15", "09-16", "10-03", "10-04", "10-09", "10-11",
    "12-25", "12-27",
  ];

  assert_eq!(of("KR", 2026), held_2026);
  assert_eq!(of("KR", 2027), held_2027);
  // Chuseok and Foundation Day on one Tuesday give one day back.
  assert!(of("KR", 2028).windows(4).any(|days| days == ["10-02", "10-03", "10-04", "10-05"]));
}

#[test]
fn a_holiday_on_a_weekend_is_observed_as_each_country_does() {
  // New Year's Day 2028 is a Saturday, observed the Friday before, in 2027.
  assert_eq!(of("US", 2027).last().map(String::as_str), Some("12-31"));
  // A Sunday's holiday moves past the holidays after it, and a day between two is one.
  let japan = of("JP", 2026);
  assert!(["05-06", "09-22"].iter().all(|day| japan.iter().any(|held| held == day)), "{japan:?}");
}

#[test]
fn a_year_nobody_checked_is_marked_and_a_tabled_year_stands_in_its_place() {
  let new_year = date("2031-01-01");
  assert!(!holiday("KR", new_year, None).expect("a country").confirmed);

  let tabled: Year = [(date("2031-03-03"), vec!["temporary".to_owned()])].into();
  let answer = holiday("KR", new_year, Some(&tabled)).expect("a tabled year");
  assert!(answer.confirmed && answer.names.is_empty());
  assert!(holiday("FR", new_year, Some(&tabled)).is_some());
  assert_eq!(holiday("FR", new_year, None), None);
}

#[test]
fn a_country_nothing_answers_for_is_named_to_be_refused() {
  let read = json!({ "unit": "day", "days": [{ "kinds": ["workday"] }] });
  let french = settled(json!({ "country": "fr", "rules": [{ "every": read }] }));

  assert!(!knows("FR"));
  assert_eq!(unknown_country(&french, false), Some("FR"));
  assert_eq!(unknown_country(&french, true), None);
}
