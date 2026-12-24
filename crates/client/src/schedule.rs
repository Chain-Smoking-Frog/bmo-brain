//! A promise's schedule: when the brain wakes for it. Wall-clock values are read in the zone of their rule,
//! else of the schedule. A field the grammar does not name is refused.

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::SubjectKey;

/// A date and time on a zone's clocks, written `2027-01-02T09:00`, with seconds or without.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct WallTime(pub NaiveDateTime);

impl TryFrom<String> for WallTime {
  type Error = chrono::ParseError;

  fn try_from(written: String) -> Result<Self, Self::Error> {
    NaiveDateTime::parse_from_str(&written, "%Y-%m-%dT%H:%M")
      .or_else(|_| NaiveDateTime::parse_from_str(&written, "%Y-%m-%dT%H:%M:%S%.f"))
      .map(Self)
  }
}

impl std::convert::From<WallTime> for String {
  fn from(time: WallTime) -> Self {
    time.0.format("%Y-%m-%dT%H:%M:%S").to_string()
  }
}

/// When a memory's promise falls due, and where.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Schedule {
  /// An IANA time zone; settled to the configured or the machine's zone where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub zone: Option<String>,
  /// The country whose public holidays it reads, as an ISO 3166 two-letter code.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub country: Option<String>,
  /// Where the sun rises and sets for it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub place: Option<Place>,
  /// The room it wakes in.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub room: Option<Room>,
  /// Whose personal chat a `private` room is.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub person: Option<String>,
  /// The turns are the union of the rules'.
  pub rules: Vec<Rule>,
  /// Days on which no turn of the rules falls.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub except: Vec<DaySet>,
  /// Turns added to the rules'.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub also: Vec<WallTime>,
  /// Where a turn on a weekend or a public holiday moves to.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub shift: Option<Shift>,
  /// Single turns skipped or moved.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub changes: Vec<Change>,
  /// A turn does not ring where one of these happened since the turn before it.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub unless: Vec<Signal>,
  /// Telling a turn again until it is said to be done.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub again: Option<Again>,
  /// A condition in words, judged by whoever is woken.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub condition: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub paused: Option<Pause>,
}

/// A room by its chat id, or a person's personal chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Room {
  Chat(i64),
  Private(Private),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Private {
  Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Place {
  pub lat: f64,
  pub lon: f64,
}

/// One rule: exactly one of `at`, `in`, `every`, `near` and `on`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
  /// These dates and times.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub at: Option<Vec<WallTime>>,
  /// This long from the moment of writing; stored as `at`.
  #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
  pub after: Option<Span>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub every: Option<Every>,
  /// Before or after another promise or an anchor.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub near: Option<Near>,
  /// When something happens.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub on: Option<On>,
  /// The rule's own zone.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub zone: Option<String>,
  /// No turn before this, and where `every` counts from; settled to the moment of writing for `every` and
  /// `on`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub start: Option<WallTime>,
  /// No turn after this.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub until: Option<WallTime>,
  /// At most this many turns, those `except` or a change takes out included.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub count: Option<u32>,
}

/// A length of time; negative members reach back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Span {
  pub years: i32,
  pub months: i32,
  pub weeks: i32,
  pub days: i32,
  pub hours: i32,
  pub minutes: i32,
}

/// Every `n` units. Minutes and hours are elapsed time; longer units are dates on the calendar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Every {
  #[serde(default = "one")]
  pub n: u32,
  pub unit: Unit,
  #[serde(default)]
  pub from: CountFrom,
  /// The days a turn may fall on: any one of the sets. Where none is given, the day `start` names.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub days: Vec<DaySet>,
  /// The times of such a day, for units of a day and longer. Where none is given, the time `start` names.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub times: Vec<TimeSpec>,
}

fn one() -> u32 {
  1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Unit {
  Minute,
  Hour,
  Day,
  Week,
  Month,
  Year,
}

/// What the next turn is counted from: the calendar, or when the last one was done.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CountFrom {
  #[default]
  Calendar,
  Done,
}

/// The days that meet every member given; a member's list means any of its values.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DaySet {
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub weekdays: Vec<Weekday>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub kinds: Vec<DayKind>,
  /// A public holiday, of one of these names where any is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub holiday: Option<Vec<String>>,
  /// Days of the month; -1 is the last. A day the month lacks is its last.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub month_days: Vec<i8>,
  /// Such as the second Tuesday, or the last working day of the month.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub nth: Vec<Nth>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub months: Vec<u8>,
  /// Days of every year; a day the month lacks is its last.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub year_days: Vec<MonthDay>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub lunar: Option<Lunar>,
  /// These dates alone.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub dates: Vec<NaiveDate>,
  /// Within these dates, both included.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub range: Option<DateRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Weekday {
  Monday,
  Tuesday,
  Wednesday,
  Thursday,
  Friday,
  Saturday,
  Sunday,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DayKind {
  /// Monday to Friday.
  Weekday,
  /// Saturday and Sunday.
  Weekend,
  /// Monday to Friday that is no public holiday.
  Workday,
  /// A weekend day or a public holiday.
  Off,
}

/// The `n`th such day of the month, 1 to 5; -1 is the last, -2 the one before it. A month that has no such
/// day has no turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Nth {
  pub n: i8,
  pub of: NthOf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NthOf {
  Monday,
  Tuesday,
  Wednesday,
  Thursday,
  Friday,
  Saturday,
  Sunday,
  Weekday,
  Workday,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MonthDay {
  pub month: u8,
  pub day: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lunar {
  pub calendar: LunarCalendar,
  pub dates: Vec<LunarDate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LunarCalendar {
  Korean,
  Chinese,
}

/// A day of a lunar month: -1 is the last, and a 30th the month lacks is its last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LunarDate {
  pub month: u8,
  pub day: i8,
  /// The day of the leap month of that number, not of the month itself.
  #[serde(default)]
  pub leap: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DateRange {
  pub from: NaiveDate,
  pub to: NaiveDate,
}

/// One or several times of a day. A window whose `to` is before its `from` runs past midnight and belongs to
/// the day it starts on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum TimeSpec {
  At(NaiveTime),
  /// Every so many minutes from `from` to `to`.
  Each {
    from: NaiveTime,
    to: NaiveTime,
    minutes: u32,
  },
  /// Some moment from `from` until `to`, one for each day.
  Any {
    from: NaiveTime,
    to: NaiveTime,
  },
  /// Sunrise or sunset at the schedule's place, `offset` minutes after it, or before where negative.
  Sun {
    event: SunEvent,
    #[serde(default)]
    offset: i32,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SunEvent {
  Rise,
  Set,
}

/// `offset` from another's `edge`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Near {
  pub of: NearSource,
  #[serde(default)]
  pub edge: Edge,
  #[serde(default)]
  pub offset: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum NearSource {
  /// Another promise, by its memory's id.
  Memory(i64),
  /// A time another unit keeps in the brain.
  Anchor { unit: String, key: String },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Edge {
  #[default]
  Start,
  End,
  Done,
}

/// Something that happens: an event about these subjects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Signal {
  pub event: String,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub subjects: Vec<SubjectKey>,
}

/// A turn on `event` with its `subjects`, or once every one of `all` has happened.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct On {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub event: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub subjects: Vec<SubjectKey>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub all: Vec<Signal>,
  #[serde(default)]
  pub offset: Span,
  /// A turn at this moment where it has not happened by then.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub by: Option<WallTime>,
  /// A turn each time it happens, not the first time alone; not with `all`.
  #[serde(default)]
  pub each: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Shift {
  /// To the working day before.
  Before,
  /// To the working day after.
  After,
}

/// One turn, named by the moment it had before it was moved, skipped or moved to `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Change {
  /// In milliseconds since the epoch.
  pub turn: i64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub to: Option<WallTime>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Again {
  pub every: Span,
  /// The most tellings after the first.
  pub times: u32,
  /// What stops them, besides being said to be done.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub until: Option<Signal>,
}

/// Held back until `until`, or until resumed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pause {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub until: Option<WallTime>,
}

/// A schedule read back: what it says in words, and the turns ahead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleReading {
  /// The schedule in English.
  pub words: String,
  /// The next turns, five at most.
  pub turns: Vec<ReadTurn>,
  /// What stands after them.
  pub then: AfterTurns,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReadTurn {
  /// When it rings, in milliseconds since the epoch.
  pub at: i64,
  /// The same on the schedule's clocks, with their offset: `Fri 2027-01-02 09:00 +09:00`.
  pub shown: String,
  /// Whether it rests on a year of public holidays nobody confirmed.
  #[serde(default)]
  pub unconfirmed: bool,
  /// What a skip or a move names it by: the moment its rule gives it. None where it cannot be moved.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub turn: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AfterTurns {
  /// Further turns.
  More,
  /// Something has to happen first.
  Waiting,
  Paused,
  /// No turn: the ones listed are the last.
  Ended,
  /// None found as far as is looked, though it has not ended.
  Unfound,
}

/// What a stored schedule is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RunStanding {
  /// A turn is to come.
  Due,
  /// Something has to happen first.
  Waiting,
  Paused,
  /// No turn will come.
  Ended,
  /// None found as far as is looked, though it has not ended.
  Unfound,
  /// Its memory is not an active one that carries it, so it does not ring.
  Stopped,
}

/// One promise as a brain lists it, ordered by the next turn, those with none last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledMemory {
  pub memory_id: i64,
  pub lineage_id: i64,
  pub text: String,
  pub schedule: Schedule,
  pub next_at: Option<i64>,
  pub standing: RunStanding,
}

/// One telling of one turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Telling {
  /// The turn's fixed name: `at:<ms>`, `signal:<id>` or `deadline:<ms>`.
  pub turn: String,
  /// 0 for the first telling of the turn, each repeat the next.
  pub nth: i32,
  pub at: i64,
  /// The turns passed over while the brain could not tell them, counted with this one.
  pub missed: u32,
  /// When it was delivered; none while it is owed, or where it was let go of.
  pub told_at: Option<i64>,
  /// Why the last attempt to deliver it failed.
  pub failure: Option<String>,
}

/// Something that happened, as a unit tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Occurrence {
  /// Names it, so one told twice counts once.
  pub id: String,
  pub event: String,
  #[serde(default)]
  pub subjects: Vec<SubjectKey>,
  /// When it happened, in milliseconds since the epoch.
  pub at: i64,
  /// The agent that did it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub agent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignalTaken {
  /// False where one of its id was taken before.
  pub new: bool,
}

/// A time a unit keeps in the brain, as it writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnchorBody {
  /// Its moments; no `near` or `on` rule.
  pub schedule: Schedule,
  /// How long each lasts, which its `end` is read by.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub lasts: Option<Span>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
  pub unit: String,
  pub key: String,
  pub schedule: Schedule,
  pub lasts: Option<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnchorRemoved {
  /// False where none stood.
  pub removed: bool,
}

/// A memory's promise with what it is doing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleStatus {
  /// The live memory carrying it: a change writes a new version, so this is the number to go on with.
  pub memory_id: i64,
  pub lineage_id: i64,
  pub schedule: Schedule,
  pub next_at: Option<i64>,
  pub standing: RunStanding,
  pub reading: ScheduleReading,
  /// The latest tellings, newest first.
  pub tellings: Vec<Telling>,
}

/// A change to one memory's promise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleChange {
  pub action: ScheduleAction,
  pub actor_name: String,
  /// The turn a skip or a move acts on, as a reading names it; the next one where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub turn: Option<i64>,
  /// When the turn moved rings, on the schedule's clocks.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub to: Option<WallTime>,
  /// Until when a pause holds; until resumed where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub until: Option<WallTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleAction {
  Skip,
  Move,
  Pause,
  Resume,
  /// The turn told is done.
  Done,
}

/// A schedule to read without storing it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePreview {
  pub schedule: Schedule,
  /// The brain whose memories a `near` rule names.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub brain_id: Option<i64>,
}

/// One holiday's date and names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabledDay {
  pub date: NaiveDate,
  pub names: Vec<String>,
}

/// The whole of one year's public holidays, which stands in place of what the brain computes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabledHolidays {
  pub days: Vec<TabledDay>,
}

/// A year's public holidays as tabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HolidayYear {
  pub country: String,
  pub year: i32,
  pub days: Vec<TabledDay>,
}
