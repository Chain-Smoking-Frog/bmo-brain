//! The promises of memories (docs/design.md, 「Schedules」): the schedule a row carries settled as it is written,
//! and how each lineage's runs, reckoned again after every change of the rows it reads.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{
  Brain, BrainKind, Cursor, Edge, HolidayYear, Memory, MemoryMove, MemoryStatus, MemoryVersion, NearSource,
  Page, Pause, Room, Rule, RunStanding, Schedule, ScheduleAction, ScheduleChange, SchedulePreview,
  ScheduleReading, ScheduleStatus, ScheduledMemory, Signal, Span, SubjectKey, TabledDay, TabledHolidays,
  Telling,
};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};

use super::brains::brain_of;
use super::versions::MemoryRow;
use super::{Fault, Held, Store, limit, now};
use crate::config::ScheduleConfig;
use crate::schedule::{
  self, Context, DayHoliday, Defaults, Heard, Next, SourceTurn, Told, Year, holiday, machine_zone, next,
};

/// The reason a promise with no turn left closes under.
pub const SCHEDULE_ENDED: &str = "schedule-ended";

/// The most tellings a status lists.
const TELLINGS: i64 = 20;

/// The farthest a chain of `near` promises is followed.
const DEPTH: usize = 16;

/// The turns of another's walked to find the one that ends past a moment.
const WALK: usize = 1000;

/// What a schedule takes where it names no zone or country.
#[derive(Debug)]
pub(crate) struct Scheduling {
  zone: String,
  country: Option<String>,
}

impl Scheduling {
  pub(crate) fn of(config: Option<ScheduleConfig>) -> Self {
    let config = config.unwrap_or_default();
    // With neither set nor readable, a schedule that names no zone is refused.
    let zone = config.zone.or_else(machine_zone).unwrap_or_default();

    Self {
      zone,
      country: config.country,
    }
  }

  fn defaults(&self) -> Defaults<'_> {
    Defaults {
      zone: &self.zone,
      country: self.country.as_deref(),
    }
  }
}

impl Default for Scheduling {
  fn default() -> Self {
    Self::of(None)
  }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Counted {
  last: Option<i64>,
  count: u32,
}

/// The turn told and not yet done, with the rules that gave it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Open {
  turn: String,
  rules: Vec<usize>,
}

#[derive(FromRow, Clone)]
struct State {
  seed: i64,
  schedule: Json<Schedule>,
  rules: Json<Vec<Rule>>,
  settled_at: i64,
  cursor: i64,
  told: Json<BTreeMap<usize, Counted>>,
  done: Json<BTreeMap<usize, i64>>,
  open: Option<Json<Open>>,
  next_at: Option<i64>,
  standing: String,
}

const STATE_COLUMNS: &str =
  "seed, schedule, rules, settled_at, cursor, told, done, open, next_at, standing";

#[derive(FromRow)]
struct Noted {
  id: String,
  event: String,
  subjects: Json<Vec<SubjectKey>>,
  at: i64,
}

/// Another's times, as a `near` rule reads them.
#[derive(Default)]
struct Source {
  schedule: Option<Schedule>,
  facts: Box<Facts>,
  lasts: Span,
  done: Vec<i64>,
  /// Whether it may still give turns or be done.
  live: bool,
}

/// What reading one schedule asks of the database, loaded before it is read.
#[derive(Default)]
struct Facts {
  seed: i64,
  years: BTreeMap<i32, Year>,
  signals: Vec<Noted>,
  told: BTreeMap<usize, Told>,
  done: BTreeMap<usize, i64>,
  sources: Vec<(NearSource, Source)>,
}

fn back(span: Span) -> Span {
  Span {
    years: -span.years,
    months: -span.months,
    weeks: -span.weeks,
    days: -span.days,
    hours: -span.hours,
    minutes: -span.minutes,
  }
}

impl Source {
  fn turn(&self, edge: Edge, after: i64) -> SourceTurn {
    if edge == Edge::Done {
      return match self.done.iter().copied().filter(|done| *done > after).min() {
        Some(done) => SourceTurn::At(done),
        None if self.live => SourceTurn::Waiting,
        None => SourceTurn::Ended,
      };
    }

    let Some(read) = &self.schedule else { return SourceTurn::Ended };
    let lasts = if edge == Edge::End { self.lasts } else { Span::default() };
    let zone = read.zone.as_deref().and_then(|zone| zone.parse().ok()).unwrap_or(chrono_tz::Tz::UTC);
    let mut from = schedule::moved(zone, after, back(lasts));
    for _ in 0..WALK {
      match next(read, from, self.facts.as_ref()) {
        Ok(Next::Due(due)) => {
          let edge = schedule::moved(zone, due.at, lasts);
          if edge > after {
            return SourceTurn::At(edge);
          }

          from = due.at;
        }
        Ok(Next::Ended) | Err(_) => return SourceTurn::Ended,
        Ok(Next::Waiting | Next::Paused | Next::Unfound) => return SourceTurn::Waiting,
      }
    }

    SourceTurn::Waiting
  }
}

impl Context for Facts {
  fn lineage(&self) -> i64 {
    self.seed
  }

  fn holiday(&self, country: &str, date: NaiveDate) -> DayHoliday {
    let unknown = DayHoliday {
      names: Vec::new(),
      confirmed: false,
    };

    holiday(country, date, self.years.get(&date.year())).unwrap_or(unknown)
  }

  fn heard(&self, signal: &Signal, from: i64) -> Vec<Heard> {
    self
      .signals
      .iter()
      .filter(|noted| noted.at >= from && noted.event == signal.event)
      .filter(|noted| signal.subjects.iter().all(|subject| noted.subjects.0.contains(subject)))
      .map(|noted| Heard {
        id: noted.id.clone(),
        at: noted.at,
      })
      .collect()
  }

  fn source_turn(&self, of: &NearSource, edge: Edge, after: i64) -> SourceTurn {
    let source = self.sources.iter().find(|(named, _)| named == of);
    source.map_or(SourceTurn::Ended, |(_, source)| source.turn(edge, after))
  }

  fn told(&self, rule: usize) -> Told {
    self.told.get(&rule).copied().unwrap_or_default()
  }

  fn done(&self, rule: usize) -> Option<i64> {
    self.done.get(&rule).copied()
  }
}

/// The events a schedule listens for.
fn events(schedule: &Schedule) -> Vec<String> {
  let on = schedule.rules.iter().filter_map(|rule| rule.on.as_ref());
  let mut events: Vec<String> = on
    .flat_map(|on| on.event.iter().cloned().chain(on.all.iter().map(|signal| signal.event.clone())))
    .chain(schedule.unless.iter().map(|signal| signal.event.clone()))
    .chain(
      schedule
        .again
        .iter()
        .filter_map(|again| again.until.as_ref())
        .map(|signal| signal.event.clone()),
    )
    .collect();
  events.sort();
  events.dedup();
  events
}

/// The memories a schedule's `near` rules name.
fn named(schedule: &Schedule) -> impl Iterator<Item = i64> {
  schedule.rules.iter().filter_map(|rule| match rule.near.as_ref()?.of {
    NearSource::Memory(id) => Some(id),
    NearSource::Anchor { .. } => None,
  })
}

async fn tabled(conn: &mut PgConnection, country: &str) -> Held<BTreeMap<i32, Year>> {
  let rows: Vec<(i32, Json<Vec<TabledDay>>)> =
    sqlx::query_as("SELECT year, days FROM holiday_years WHERE country = $1")
      .bind(country)
      .fetch_all(&mut *conn)
      .await?;
  let year = |days: Vec<TabledDay>| days.into_iter().map(|day| (day.date, day.names)).collect();

  Ok(rows.into_iter().map(|(number, days)| (number, year(days.0))).collect())
}

/// The lineage of the memory `id` names: that of the last row written over it.
async fn lineage_of(conn: &mut PgConnection, brain_id: i64, id: i64) -> Held<Option<i64>> {
  Ok(
    sqlx::query_scalar(
      "WITH RECURSIVE chain AS (SELECT id, superseded_by, lineage_id FROM memories WHERE brain_id = $1 AND id = $2 \
       UNION SELECT m.id, m.superseded_by, m.lineage_id FROM memories m JOIN chain c ON m.id = c.superseded_by) \
       SELECT lineage_id FROM chain WHERE superseded_by IS NULL LIMIT 1",
    )
    .bind(brain_id)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?,
  )
}

/// A `near` memory named by the live row that now stands for it, as a brain file, which holds those alone,
/// names it.
pub(crate) async fn name_anew(conn: &mut PgConnection, brain_id: i64, schedule: &mut Schedule) -> Held<()> {
  for rule in &mut schedule.rules {
    if let Some(near) = &mut rule.near
      && let NearSource::Memory(id) = &mut near.of
      && let Some(lineage) = lineage_of(conn, brain_id, *id).await?
      && let Some(row) = stands(conn, brain_id, lineage).await?.filter(Stands::live)
    {
      *id = row.id;
    }
  }

  Ok(())
}

/// The row of a lineage that stands for it: its live one, else its newest.
#[derive(FromRow)]
struct Stands {
  id: i64,
  status: String,
  schedule: Option<Json<Schedule>>,
  valid_to: Option<i64>,
}

impl Stands {
  fn live(&self) -> bool {
    MemoryStatus::named(&self.status).is_some_and(MemoryStatus::is_live)
  }
}

async fn stands(conn: &mut PgConnection, brain_id: i64, lineage: i64) -> Held<Option<Stands>> {
  Ok(
    sqlx::query_as(
      "SELECT id, status, schedule, valid_to FROM memories WHERE brain_id = $1 AND lineage_id = $2 \
       ORDER BY status IN ('active', 'pending') DESC, id DESC LIMIT 1",
    )
    .bind(brain_id)
    .bind(lineage)
    .fetch_optional(&mut *conn)
    .await?,
  )
}

async fn state_of(conn: &mut PgConnection, lineage: i64) -> Held<Option<State>> {
  Ok(
    sqlx::query_as(&format!("SELECT {STATE_COLUMNS} FROM schedules WHERE lineage_id = $1 FOR UPDATE"))
      .bind(lineage)
      .fetch_optional(&mut *conn)
      .await?,
  )
}

/// What reading `schedule` asks of the database, the sources of its `near` rules loaded in turn; a source
/// already on the way there is left out, so a circle of promises ends.
async fn facts(
  conn: &mut PgConnection,
  brain_id: i64,
  schedule: &Schedule,
  seed: i64,
  state: Option<&State>,
  seen: &mut Vec<NearSource>,
) -> Held<Facts> {
  let mut facts = Facts {
    seed,
    ..Facts::default()
  };
  if let Some(country) = &schedule.country {
    facts.years = tabled(conn, country).await?;
  }

  if let Some(state) = state {
    let told = |counted: &Counted| Told {
      last: counted.last,
      count: counted.count,
    };
    facts.told = state.told.0.iter().map(|(rule, counted)| (*rule, told(counted))).collect();
    facts.done = state.done.0.clone();
  }

  facts.signals = sqlx::query_as(
    "SELECT id, event, subjects, at FROM schedule_signals WHERE event = ANY($1) ORDER BY at, id",
  )
  .bind(events(schedule))
  .fetch_all(&mut *conn)
  .await?;
  for rule in &schedule.rules {
    let Some(near) = &rule.near else { continue };
    let source = source(conn, brain_id, &near.of, seen).await?;
    if let Some(source) = source {
      facts.sources.push((near.of.clone(), source));
    }
  }

  Ok(facts)
}

async fn source(
  conn: &mut PgConnection,
  brain_id: i64,
  of: &NearSource,
  seen: &mut Vec<NearSource>,
) -> Held<Option<Source>> {
  let (resolved, mut found) = match of {
    NearSource::Memory(id) => {
      let Some(lineage) = lineage_of(conn, brain_id, *id).await? else { return Ok(None) };
      let Some(row) = stands(conn, brain_id, lineage).await? else { return Ok(None) };
      let state = state_of(conn, lineage).await?;
      let mut done: Vec<i64> = state.iter().flat_map(|state| state.done.0.values().copied()).collect();
      if row.status == MemoryStatus::Done.name() {
        done.extend(row.valid_to);
      }

      let found = Source {
        live: row.live(),
        schedule: row.schedule.filter(|_| row.status == MemoryStatus::Active.name()).map(|json| json.0),
        done,
        ..Source::default()
      };
      let seed = state.as_ref().map_or(lineage, |state| state.seed);
      (NearSource::Memory(lineage), (found, seed, state))
    }
    NearSource::Anchor { unit, key } => {
      let row: Option<(Json<Schedule>, Option<Json<Span>>)> =
        sqlx::query_as("SELECT schedule, lasts FROM schedule_anchors WHERE unit = $1 AND key = $2")
          .bind(unit)
          .bind(key)
          .fetch_optional(&mut *conn)
          .await?;
      let Some((schedule, lasts)) = row else { return Ok(None) };
      let found = Source {
        live: true,
        schedule: Some(schedule.0),
        lasts: lasts.map(|json| json.0).unwrap_or_default(),
        ..Source::default()
      };
      (of.clone(), (found, 0, None))
    }
  };

  let (mut source, seed, state) = (std::mem::take(&mut found.0), found.1, found.2);
  if seen.len() >= DEPTH || seen.contains(&resolved) {
    return Ok(None);
  }

  if let Some(schedule) = &source.schedule {
    seen.push(resolved);
    let read = Box::pin(facts(conn, brain_id, schedule, seed, state.as_ref(), seen)).await?;
    seen.pop();
    source.facts = Box::new(read);
  }

  Ok(Some(source))
}

fn standing_of(next: &Next) -> (RunStanding, Option<i64>, Option<String>) {
  match next {
    Next::Due(due) => (RunStanding::Due, Some(due.at), Some(due.name.key())),
    Next::Waiting => (RunStanding::Waiting, None, None),
    Next::Paused => (RunStanding::Paused, None, None),
    Next::Ended => (RunStanding::Ended, None, None),
    Next::Unfound => (RunStanding::Unfound, None, None),
  }
}

fn name_of(standing: RunStanding) -> &'static str {
  match standing {
    RunStanding::Due => "due",
    RunStanding::Waiting => "waiting",
    RunStanding::Paused => "paused",
    RunStanding::Ended => "ended",
    RunStanding::Unfound => "unfound",
    RunStanding::Stopped => "stopped",
  }
}

fn standing_named(name: &str) -> RunStanding {
  match name {
    "due" => RunStanding::Due,
    "waiting" => RunStanding::Waiting,
    "paused" => RunStanding::Paused,
    "ended" => RunStanding::Ended,
    "unfound" => RunStanding::Unfound,
    _ => RunStanding::Stopped,
  }
}

/// One lineage's state made what its rows now say: running where its live row is an active one carrying a
/// schedule, stopped otherwise. A schedule that changed, or one starting again, is read from `at`; one that
/// stands as it was goes on from where it was, its counts kept while its rules are.
async fn reckon(conn: &mut PgConnection, brain_id: i64, lineage: i64, at: i64) -> Held<()> {
  let row = stands(conn, brain_id, lineage).await?.filter(Stands::live);
  let state = state_of(conn, lineage).await?;
  let Some((status, Json(schedule))) = row.and_then(|row| Some((row.status, row.schedule?))) else {
    sqlx::query(
      "UPDATE schedules SET standing = 'stopped', next_at = NULL, next_turn = NULL, open = NULL \
       WHERE lineage_id = $1",
    )
    .bind(lineage)
    .execute(&mut *conn)
    .await?;
    return Ok(());
  };

  let kept = state.as_ref().filter(|state| state.rules.0 == schedule.rules);
  let resumed = state
    .as_ref()
    .filter(|state| state.standing != name_of(RunStanding::Stopped) && state.schedule.0 == schedule);
  let started = State {
    seed: state.as_ref().map_or(lineage, |state| state.seed),
    rules: Json(schedule.rules.clone()),
    settled_at: kept.map_or(at, |state| state.settled_at),
    cursor: resumed.map_or(at, |state| state.cursor),
    told: kept.map_or_else(Json::default, |state| state.told.clone()),
    done: kept.map_or_else(Json::default, |state| state.done.clone()),
    open: kept.and_then(|state| state.open.clone()),
    schedule: Json(schedule.clone()),
    next_at: None,
    standing: String::new(),
  };
  let (standing, next_at, turn) = if status == MemoryStatus::Active.name() {
    let read = facts(conn, brain_id, &schedule, started.seed, Some(&started), &mut Vec::new()).await?;
    let found = next(&schedule, started.cursor, &read).map_err(|why| Fault::BadRequest(why.0))?;
    standing_of(&found)
  } else {
    (RunStanding::Stopped, None, None)
  };

  sqlx::query(
    "INSERT INTO schedules (lineage_id, brain_id, seed, schedule, rules, settled_at, cursor, told, done, open, \
     next_turn, next_at, standing) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
     ON CONFLICT (lineage_id) DO UPDATE SET schedule = $4, rules = $5, settled_at = $6, cursor = $7, told = $8, \
     done = $9, open = $10, next_turn = $11, next_at = $12, standing = $13",
  )
  .bind(lineage)
  .bind(brain_id)
  .bind(started.seed)
  .bind(&started.schedule)
  .bind(&started.rules)
  .bind(started.settled_at)
  .bind(started.cursor)
  .bind(&started.told)
  .bind(&started.done)
  .bind(&started.open)
  .bind(turn)
  .bind(next_at)
  .bind(name_of(standing))
  .execute(&mut *conn)
  .await?;
  Ok(())
}

/// The lineages of a brain whose running schedules stand before or after a memory of `lineage`.
async fn leaning_on(conn: &mut PgConnection, brain_id: i64, lineage: i64) -> Held<Vec<i64>> {
  let near: Vec<(i64, Json<Schedule>)> = sqlx::query_as(
    "SELECT lineage_id, schedule FROM schedules WHERE brain_id = $1 AND standing <> 'stopped' \
     AND jsonb_path_exists(schedule, '$.rules[*].near.of.memory') ORDER BY lineage_id",
  )
  .bind(brain_id)
  .fetch_all(&mut *conn)
  .await?;
  let mut found = Vec::new();
  for (leaning, schedule) in near {
    for id in named(&schedule.0) {
      if lineage_of(conn, brain_id, id).await? == Some(lineage) {
        found.push(leaning);
        break;
      }
    }
  }

  Ok(found)
}

/// Every write of a row ends here: its lineage reckoned again, and those of the promises that lean on it.
pub(crate) async fn refresh_schedule(
  conn: &mut PgConnection,
  brain_id: i64,
  lineage: i64,
  at: i64,
) -> Held<()> {
  let mut due = vec![lineage];
  let mut seen = BTreeSet::new();
  while let Some(lineage) = due.pop() {
    if seen.insert(lineage) {
      reckon(conn, brain_id, lineage, at).await?;
      due.extend(leaning_on(conn, brain_id, lineage).await?);
    }
  }

  Ok(())
}

/// The state and tellings of one lineage handed to another, which a merge and its undoing do.
pub(crate) async fn hand_on_schedule(conn: &mut PgConnection, from: i64, to: i64) -> Held<()> {
  for table in ["schedules", "schedule_tellings"] {
    sqlx::query(&format!("UPDATE {table} SET lineage_id = $2 WHERE lineage_id = $1"))
      .bind(from)
      .bind(to)
      .execute(&mut *conn)
      .await?;
  }

  Ok(())
}

/// The room subjects keyed `from` among these, keyed `to`.
fn rekey_rooms(subjects: &mut [SubjectKey], from: &str, to: &str) {
  for subject in subjects.iter_mut().filter(|subject| subject.kind == "room" && subject.key == from) {
    to.clone_into(&mut subject.key);
  }
}

fn moved_room(mut schedule: Schedule, from: i64, to: i64) -> Schedule {
  if schedule.room == Some(Room::Chat(from)) {
    schedule.room = Some(Room::Chat(to));
  }

  let (from, to) = (from.to_string(), to.to_string());
  let on = schedule.rules.iter_mut().filter_map(|rule| rule.on.as_mut());
  for on in on {
    rekey_rooms(&mut on.subjects, &from, &to);
    on.all.iter_mut().for_each(|signal| rekey_rooms(&mut signal.subjects, &from, &to));
  }

  let again = schedule.again.iter_mut().filter_map(|again| again.until.as_mut());
  for signal in schedule.unless.iter_mut().chain(again) {
    rekey_rooms(&mut signal.subjects, &from, &to);
  }

  schedule
}

/// A room's new number written into the schedules that name it, and into the signals still kept of it.
pub(crate) async fn move_scheduled_room(conn: &mut PgConnection, from: i64, to: i64) -> Held<()> {
  let held: Vec<(i64, Json<Schedule>)> =
    sqlx::query_as("SELECT id, schedule FROM memories WHERE schedule IS NOT NULL ORDER BY id FOR UPDATE")
      .fetch_all(&mut *conn)
      .await?;
  for (id, Json(schedule)) in held {
    let moved = moved_room(schedule.clone(), from, to);
    if moved != schedule {
      sqlx::query("UPDATE memories SET schedule = $2 WHERE id = $1")
        .bind(id)
        .bind(Json(&moved))
        .execute(&mut *conn)
        .await?;
    }
  }

  let running: Vec<(i64, Json<Schedule>)> =
    sqlx::query_as("SELECT lineage_id, schedule FROM schedules ORDER BY lineage_id FOR UPDATE")
      .fetch_all(&mut *conn)
      .await?;
  for (lineage, Json(schedule)) in running {
    let moved = moved_room(schedule.clone(), from, to);
    if moved != schedule {
      sqlx::query("UPDATE schedules SET schedule = $2, rules = $3 WHERE lineage_id = $1")
        .bind(lineage)
        .bind(Json(&moved))
        .bind(Json(&moved.rules))
        .execute(&mut *conn)
        .await?;
    }
  }

  let signals: Vec<(String, Json<Vec<SubjectKey>>)> =
    sqlx::query_as("SELECT id, subjects FROM schedule_signals ORDER BY id FOR UPDATE")
      .fetch_all(&mut *conn)
      .await?;
  let (from, to) = (from.to_string(), to.to_string());
  for (id, Json(mut subjects)) in signals {
    let was = subjects.clone();
    rekey_rooms(&mut subjects, &from, &to);
    if subjects != was {
      sqlx::query("UPDATE schedule_signals SET subjects = $2 WHERE id = $1")
        .bind(id)
        .bind(Json(subjects))
        .execute(&mut *conn)
        .await?;
    }
  }

  Ok(())
}

impl Store {
  /// A schedule as a row of `brain` takes it: settled by the brain's defaults and refused where it cannot be
  /// kept. `own` is the lineage it is written over, whose rules it keeps where they say what theirs did.
  pub(crate) async fn settled(
    &self,
    conn: &mut PgConnection,
    brain: &Brain,
    incoming: &Schedule,
    own: Option<i64>,
    at: i64,
  ) -> Held<Schedule> {
    if brain.kind == BrainKind::Org {
      return Err(Fault::BadRequest("An organisation's memory makes no promise.".to_owned()));
    }

    let defaults = self.scheduling.defaults();
    let settle =
      |at| schedule::settle(incoming.clone(), at, defaults).map_err(|why| Fault::BadRequest(why.0));
    let mut settled = settle(at)?;
    // A rule without its `start` takes the moment of writing, so it is compared as written when the standing
    // one was; an `in` counts from now whatever it said before.
    if let Some(own) = own
      && incoming.rules.iter().all(|rule| rule.after.is_none())
      && let Some(state) = state_of(conn, own).await?
      && settle(state.settled_at)?.rules == state.rules.0
    {
      settled.rules = state.rules.0;
    }

    let country = settled.country.clone().unwrap_or_default();
    let has_table = !tabled(conn, &country).await?.is_empty();
    if let Some(country) = schedule::unknown_country(&settled, has_table) {
      return Err(Fault::HolidaysUnknown(format!(
        "No public holidays are known for {country}; table them, or leave holidays out of the schedule."
      )));
    }

    self.leans_rightly(conn, brain.id, &settled, own).await?;
    Ok(settled)
  }

  /// Every memory a `near` rule names stands in the brain, and none of them leans back on `own`.
  async fn leans_rightly(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    schedule: &Schedule,
    own: Option<i64>,
  ) -> Held<()> {
    let mut leaned = Vec::new();
    for id in named(schedule) {
      let lineage = lineage_of(conn, brain_id, id).await?.ok_or_else(|| {
        Fault::BadRequest(format!("`near` names memory {id}, which brain {brain_id} does not hold."))
      })?;
      leaned.push(lineage);
    }

    let mut seen = BTreeSet::new();
    while let Some(lineage) = leaned.pop() {
      if Some(lineage) == own {
        return Err(Fault::BadRequest("`near` leans back on the promise itself.".to_owned()));
      }

      if !seen.insert(lineage) {
        continue;
      }

      if let Some(Json(other)) = stands(conn, brain_id, lineage).await?.and_then(|row| row.schedule) {
        for id in named(&other) {
          leaned.extend(lineage_of(conn, brain_id, id).await?);
        }
      }
    }

    Ok(())
  }

  /// The schedule read after `at` or where its lineage has got to, whichever is later.
  async fn reading_of(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    lineage: i64,
    schedule: &Schedule,
    at: i64,
  ) -> Held<ScheduleReading> {
    let state = state_of(conn, lineage).await?;
    let seed = state.as_ref().map_or(lineage, |state| state.seed);
    let from = state.as_ref().map_or(at, |state| state.cursor.max(at));
    let read = facts(conn, brain_id, schedule, seed, state.as_ref(), &mut Vec::new()).await?;

    schedule::read(schedule, from, &read).map_err(|why| Fault::BadRequest(why.0))
  }

  /// A written member's schedule read back to its writer.
  pub(crate) async fn read_back(&self, conn: &mut PgConnection, memory: &mut Memory) -> Held<()> {
    if let Some(schedule) = &memory.schedule
      && memory.status.is_live()
    {
      let reading = self.reading_of(conn, memory.brain_id, memory.lineage_id, schedule, now()).await?;
      memory.reading = Some(reading);
    }

    Ok(())
  }

  /// A brain's promises that have a live memory, the next to ring first; `after` names the memory the page
  /// before ended on.
  pub async fn schedules(&self, brain_id: i64, cursor: &Cursor) -> Held<Page<ScheduledMemory>> {
    #[derive(FromRow)]
    struct Row {
      memory_id: i64,
      lineage_id: i64,
      text: String,
      schedule: Json<Schedule>,
      next_at: Option<i64>,
      standing: String,
    }

    let limit = limit(cursor.limit)?;
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let rows: Vec<Row> = sqlx::query_as(
      "WITH listed AS (SELECT m.id AS memory_id, s.lineage_id, m.text, m.schedule, s.next_at, s.standing, \
         COALESCE(s.next_at, 9223372036854775807) AS place FROM schedules s JOIN memories m \
         ON m.lineage_id = s.lineage_id AND m.brain_id = s.brain_id AND m.status IN ('active', 'pending') \
         AND m.schedule IS NOT NULL WHERE s.brain_id = $1) \
       SELECT memory_id, lineage_id, text, schedule, next_at, standing FROM listed \
       WHERE $2::bigint IS NULL OR (place, lineage_id) > \
         (SELECT place, lineage_id FROM listed WHERE memory_id = $2) \
       ORDER BY place, lineage_id LIMIT $3",
    )
    .bind(brain_id)
    .bind(cursor.after)
    .bind(limit + 1)
    .fetch_all(&mut *conn)
    .await?;
    let most = usize::try_from(limit).unwrap_or(usize::MAX);
    let more = rows.len() > most;
    let items = rows
      .into_iter()
      .take(most)
      .map(|row| ScheduledMemory {
        memory_id: row.memory_id,
        lineage_id: row.lineage_id,
        text: row.text,
        schedule: row.schedule.0,
        next_at: row.next_at,
        standing: standing_named(&row.standing),
      })
      .collect();

    Ok(Page { items, more })
  }

  /// The live row standing for the memory named, with its schedule.
  async fn promised(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    id: i64,
    for_update: bool,
  ) -> Held<(MemoryRow, Schedule)> {
    brain_of(conn, brain_id).await?;
    let none = || Fault::NotFound(format!("Brain {brain_id} has no live promise at memory {id}."));
    let lineage = lineage_of(conn, brain_id, id).await?.ok_or_else(none)?;
    let row = stands(conn, brain_id, lineage).await?.filter(Stands::live).ok_or_else(none)?;
    let row = self.row_of(conn, brain_id, row.id, for_update).await?;
    let schedule = row.schedule.as_ref().ok_or_else(none)?.0.clone();

    Ok((row, schedule))
  }

  async fn status_in(&self, conn: &mut PgConnection, brain_id: i64, id: i64) -> Held<ScheduleStatus> {
    let (row, schedule) = self.promised(conn, brain_id, id, false).await?;
    let reading = self.reading_of(conn, brain_id, row.lineage_id, &schedule, now()).await?;
    let state = state_of(conn, row.lineage_id).await?;
    let tellings: Vec<(String, i32, i64, Option<i64>)> = sqlx::query_as(
      "SELECT turn, nth, at, told_at FROM schedule_tellings WHERE lineage_id = $1 \
       ORDER BY at DESC, nth DESC LIMIT $2",
    )
    .bind(row.lineage_id)
    .bind(TELLINGS)
    .fetch_all(&mut *conn)
    .await?;

    Ok(ScheduleStatus {
      memory_id: row.id,
      lineage_id: row.lineage_id,
      schedule,
      next_at: state.as_ref().and_then(|state| state.next_at),
      standing: state.map_or(RunStanding::Stopped, |state| standing_named(&state.standing)),
      reading,
      tellings: tellings
        .into_iter()
        .map(|(turn, nth, at, told_at)| Telling {
          turn,
          nth,
          at,
          told_at,
        })
        .collect(),
    })
  }

  /// One memory's promise and what it is doing.
  pub async fn schedule_status(&self, brain_id: i64, id: i64) -> Held<ScheduleStatus> {
    let mut tx = self.begin().await?;
    let status = self.status_in(&mut tx, brain_id, id).await?;
    self.commit(tx).await?;
    Ok(status)
  }

  /// A promise changed: its schedule written as a new version, or its open turn marked done.
  pub async fn schedule_change(
    &self,
    brain_id: i64,
    id: i64,
    body: &ScheduleChange,
  ) -> Held<ScheduleStatus> {
    super::brains::given("actorName", &body.actor_name)?;
    let at = now();
    let mut tx = self.begin().await?;
    let (row, mut schedule) = self.promised(&mut tx, brain_id, id, true).await?;
    let written = match body.action {
      ScheduleAction::Done => {
        self.mark_done(&mut tx, &row, &schedule, &body.actor_name, at).await?;
        None
      }
      ScheduleAction::Skip | ScheduleAction::Move => {
        let to = match body.action {
          ScheduleAction::Move => {
            Some(body.to.ok_or_else(|| Fault::BadRequest("A move names `to`.".to_owned()))?)
          }
          _ => None,
        };
        let turn = match body.turn {
          Some(turn) => turn,
          None => self
            .reading_of(&mut tx, brain_id, row.lineage_id, &schedule, at)
            .await?
            .turns
            .iter()
            .find_map(|turn| turn.turn)
            .ok_or_else(|| Fault::Conflict("No turn ahead can be skipped or moved.".to_owned()))?,
        };
        schedule.changes.retain(|change| change.turn != turn);
        schedule.changes.push(bmo_brain_client::Change { turn, to });
        Some(schedule)
      }
      ScheduleAction::Pause => {
        schedule.paused = Some(Pause { until: body.until });
        Some(schedule)
      }
      ScheduleAction::Resume => {
        schedule.paused = None;
        Some(schedule)
      }
    };

    let id = match written {
      Some(schedule) => {
        let version = MemoryVersion {
          schedule: Some(Some(schedule)),
          actor_name: body.actor_name.clone(),
          ..MemoryVersion::default()
        };
        self.version_in(&mut tx, brain_id, row.id, &version, at, false, &[], &[]).await?.id
      }
      None => row.id,
    };
    // A promise marked done with nothing left to ring is closed, and then has no status but this last one.
    let status = self.status_in(&mut tx, brain_id, id).await?;
    if body.action == ScheduleAction::Done && status.standing == RunStanding::Ended {
      let closing = MemoryMove {
        status: MemoryStatus::Done,
        at: Some(at),
        actor_name: body.actor_name.clone(),
        reason: Some(SCHEDULE_ENDED.to_owned()),
        text: None,
        standing: None,
      };
      self.move_in(&mut tx, brain_id, id, &closing).await?;
      let status = ScheduleStatus {
        standing: RunStanding::Stopped,
        next_at: None,
        ..status
      };
      self.commit(tx).await?;
      return Ok(status);
    }

    self.commit(tx).await?;
    Ok(status)
  }

  /// The open turn's rules marked done, or where none is open the rules counted from being done.
  async fn mark_done(
    &self,
    conn: &mut PgConnection,
    row: &MemoryRow,
    schedule: &Schedule,
    actor: &str,
    at: i64,
  ) -> Held<()> {
    let state = state_of(conn, row.lineage_id).await?;
    let open = state.as_ref().and_then(|state| state.open.as_ref()).map(|open| open.0.rules.clone());
    let chained = |rule: &Rule| {
      rule.every.as_ref().is_some_and(|every| every.from == bmo_brain_client::CountFrom::Done)
    };
    let rules = open.unwrap_or_else(|| {
      schedule
        .rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| chained(rule))
        .map(|(place, _)| place)
        .collect()
    });
    let Some(state) = state.filter(|_| !rules.is_empty()) else {
      return Err(Fault::Conflict(format!(
        "No turn of memory {} is open for {actor} to mark done.",
        row.id
      )));
    };

    let mut done = state.done.0;
    done.extend(rules.into_iter().map(|rule| (rule, at)));
    sqlx::query("UPDATE schedules SET done = $2, open = NULL WHERE lineage_id = $1")
      .bind(row.lineage_id)
      .bind(Json(done))
      .execute(&mut *conn)
      .await?;
    refresh_schedule(conn, row.brain_id, row.lineage_id, at).await
  }

  /// A schedule settled and read without being stored.
  pub async fn schedule_preview(&self, body: &SchedulePreview) -> Held<ScheduleReading> {
    let at = now();
    let mut tx = self.begin().await?;
    let brain = match body.brain_id {
      Some(id) => brain_of(&mut tx, id).await?,
      None => Brain {
        id: 0,
        kind: BrainKind::Agent,
        account_key: String::new(),
        agent_key: String::new(),
        name: String::new(),
        created_at: at,
      },
    };
    let settled = self.settled(&mut tx, &brain, &body.schedule, None, at).await?;
    let read = facts(&mut tx, brain.id, &settled, 0, None, &mut Vec::new()).await?;

    schedule::read(&settled, at, &read).map_err(|why| Fault::BadRequest(why.0))
  }

  /// One year of a country's public holidays tabled, and every schedule that reads them reckoned again.
  pub async fn holidays_put(&self, country: &str, year: i32, body: &TabledHolidays) -> Held<HolidayYear> {
    let country = country.to_ascii_uppercase();
    if country.len() != 2 || !country.bytes().all(|byte| byte.is_ascii_uppercase()) {
      return Err(Fault::BadRequest("The country is a two-letter ISO 3166 code.".to_owned()));
    }

    if !(1900..=2200).contains(&year) {
      return Err(Fault::BadRequest(format!("year is {year}; it is 1900 to 2200.")));
    }

    let mut dates = BTreeSet::new();
    for day in &body.days {
      if day.date.year() != year || !dates.insert(day.date) {
        return Err(Fault::BadRequest(format!("{} is no date of {year} named once.", day.date)));
      }

      if day.names.is_empty() || day.names.iter().any(|name| name.trim().is_empty()) {
        return Err(Fault::BadRequest(format!("{} names no holiday.", day.date)));
      }
    }

    let at = now();
    let mut tx = self.begin().await?;
    sqlx::query(
      "INSERT INTO holiday_years (country, year, days, updated_at) VALUES ($1, $2, $3, $4) \
       ON CONFLICT (country, year) DO UPDATE SET days = $3, updated_at = $4",
    )
    .bind(&country)
    .bind(year)
    .bind(Json(&body.days))
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let reading: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT brain_id, lineage_id FROM schedules WHERE standing <> 'stopped' AND schedule->>'country' = $1 \
       ORDER BY lineage_id",
    )
    .bind(&country)
    .fetch_all(&mut *tx)
    .await?;
    for (brain_id, lineage) in reading {
      refresh_schedule(&mut tx, brain_id, lineage, at).await?;
    }

    self.commit(tx).await?;
    Ok(HolidayYear {
      country,
      year,
      days: body.days.clone(),
    })
  }
}
