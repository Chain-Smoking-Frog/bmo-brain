//! The promises of memories (docs/design.md, 「Schedules」): the schedule a row carries settled as it is written,
//! and how each lineage's runs, reckoned again after every change of the rows it reads.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock, PoisonError};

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
use super::nodes::{hold_brain, hold_each_brain};
use super::orgs::PERSON;
use super::versions::MemoryRow;
use super::waking::ring_state;
use super::{Fault, Held, Store, limit, now};
use crate::config::ScheduleConfig;
use crate::schedule::{
  self, Beside, Context, DayHoliday, Defaults, Due, GivenTurns, Heard, HeldBack, HeldSignal, LateRing,
  Name, Next, SourceTurn, Told, Year, beside_late, held, holiday, late_rings, machine_zone, next,
  own_turns, rang_beside_late,
};

/// How long the turns given beside a late ring stay known once the other promise shows it no more.
const GIVEN_MS: i64 = 40 * 24 * 60 * 60 * 1000;

/// The reason a promise with no turn left closes under.
pub const SCHEDULE_ENDED: &str = "schedule-ended";

/// The event of a message said in a room.
const SPOKEN: &str = "spoken";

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

  pub(super) fn defaults(&self) -> Defaults<'_> {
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Counted {
  pub last: Option<i64>,
  pub count: u32,
  /// When each signal told late rang, or of a rule with a `count` every one, by its id; for a rule that rings once, its
  /// one turn by its name.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub rang: BTreeMap<String, i64>,
  /// The turns a `near` rule gave beside late rings of the other promise, and when each rang.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub given: GivenTurns,
  /// The last turn of a `near` rule, which the other promise no longer shows once it is closed, held back or changed.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub beside: Option<Beside>,
}

#[derive(FromRow)]
struct TellingRow {
  turn: String,
  nth: i32,
  at: i64,
  missed: i32,
  told_at: Option<i64>,
  failure: Option<String>,
}

impl From<TellingRow> for Telling {
  fn from(row: TellingRow) -> Self {
    Self {
      turn: row.turn,
      nth: row.nth,
      at: row.at,
      missed: u32::try_from(row.missed).unwrap_or_default(),
      told_at: row.told_at,
      failure: row.failure,
    }
  }
}

/// The turn rung and not yet done, with the rules that gave it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Open {
  pub turn: String,
  pub rules: Vec<usize>,
  /// The `nth` of its first telling, which the repeats are counted from.
  pub first: i32,
  /// When that one was delivered.
  pub told_at: Option<i64>,
}

#[derive(FromRow, Clone)]
pub(super) struct State {
  pub seed: i64,
  pub schedule: Json<Schedule>,
  rules: Json<Vec<Rule>>,
  settled_at: i64,
  pub cursor: i64,
  read_at: i64,
  /// The signals told late and held back until their turns ring.
  late: Json<HeldBack>,
  pub told: Json<BTreeMap<usize, Counted>>,
  done: Json<BTreeMap<usize, i64>>,
  pub open: Option<Json<Open>>,
  pub next_at: Option<i64>,
  pub standing: String,
}

const STATE_COLUMNS: &str =
  "seed, schedule, rules, settled_at, cursor, read_at, late, told, done, open, next_at, standing";

#[derive(FromRow)]
struct Noted {
  id: String,
  event: String,
  subjects: Json<Vec<SubjectKey>>,
  at: i64,
  agent_key: Option<String>,
  heard_at: i64,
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
  /// Whether it waits for approval, its turns unknown until then.
  pending: bool,
  /// The last moment a turn of it stands, where it was closed as done.
  ends: Option<i64>,
  /// Its late rings, and its first turn after a moment, by whether its end is asked for, once read: a chain of promises
  /// asks for the same at every step.
  late: OnceLock<Vec<LateRing>>,
  turns: Mutex<BTreeMap<(bool, i64), SourceTurn>>,
}

/// How far a stored schedule has been read: when its rules were set, the last turn behind it, and when that was
/// written.
#[derive(Clone, Copy)]
struct Marks {
  settled_at: i64,
  cursor: i64,
  read_at: i64,
}

/// What reading one schedule asks of the database, loaded before it is read.
#[derive(Default)]
pub(super) struct Facts {
  seed: i64,
  /// None for a schedule not stored.
  marks: Option<Marks>,
  /// The agent whose brain it is.
  agent: String,
  years: BTreeMap<i32, Year>,
  signals: Vec<Noted>,
  /// The signals an earlier reading found held back, as `holders` gives them.
  late: Holders,
  pub told: BTreeMap<usize, Told>,
  /// The turns kept as they rang, by the rule's place (`Counted::rang`).
  pub rang: BTreeMap<usize, BTreeMap<String, i64>>,
  /// What each `near` rule gave beside late rings (`Counted::given`).
  pub given: BTreeMap<usize, GivenTurns>,
  /// The last turn each `near` rule rang (`Counted::beside`).
  pub beside: BTreeMap<usize, Beside>,
  done: BTreeMap<usize, i64>,
  sources: Vec<(NearSource, Source)>,
}

pub(super) fn back(span: Span) -> Span {
  Span {
    years: -span.years,
    months: -span.months,
    weeks: -span.weeks,
    days: -span.days,
    hours: -span.hours,
    minutes: -span.minutes,
  }
}

type Holders = BTreeMap<String, BTreeMap<usize, BTreeSet<String>>>;

/// The places of the rules each signal is held back for, by its id, with those by the day of whose own turn it is judged
/// there: for one handed on from two rules, what either found.
fn holders(late: &HeldBack) -> Holders {
  let mut holders = Holders::new();
  for HeldSignal(rule, id, judged_by) in late {
    let judged = holders.entry(id.clone()).or_default().entry(*rule).or_default();
    judged.extend(judged_by.iter().cloned());
  }

  holders
}

/// The signals held back by the rules that stood, handed to those that stand: to each that says what its own did save
/// its `start`, and of a rule no longer there to every new one.
fn handed_on(late: &HeldBack, stood: &[Rule], stand: &[Rule]) -> HeldBack {
  let same = |one: &Rule, other: &Rule| {
    let from = |rule: &Rule| Rule {
      start: None,
      ..rule.clone()
    };
    from(one) == from(other)
  };
  let heirs: Vec<Vec<usize>> = stood
    .iter()
    .map(|was| {
      let places = |takes: &dyn Fn(&Rule) -> bool| -> Vec<usize> {
        let places = stand.iter().enumerate().filter(|(_, rule)| takes(rule));
        places.map(|(place, _)| place).collect()
      };
      let own = places(&|rule| same(was, rule));
      if own.is_empty() {
        places(&|rule| !stood.iter().any(|was| same(was, rule)))
      } else {
        own
      }
    })
    .collect();
  let handed = late
    .iter()
    .filter_map(|HeldSignal(rule, id, judged_by)| Some((heirs.get(*rule)?, id, judged_by)));

  handed
    .flat_map(|(heirs, id, judged_by)| {
      heirs.iter().map(move |rule| HeldSignal(*rule, id.clone(), judged_by.clone()))
    })
    .collect()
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

    let turns = || self.turns.lock().unwrap_or_else(PoisonError::into_inner);
    let asked = (edge == Edge::End, after);
    let known = turns().get(&asked).copied();
    known.unwrap_or_else(|| {
      let turn = self.read_turn(edge, after);
      turns().insert(asked, turn);
      turn
    })
  }

  fn read_turn(&self, edge: Edge, after: i64) -> SourceTurn {
    if self.pending {
      return SourceTurn::Waiting;
    }

    let Some(read) = &self.schedule else { return SourceTurn::Ended };
    let lasts = if edge == Edge::End { self.lasts } else { Span::default() };
    let zone = read.zone.as_deref().and_then(|zone| zone.parse().ok()).unwrap_or(chrono_tz::Tz::UTC);
    let mut from = schedule::moved(zone, after, back(lasts));
    for _ in 0..WALK {
      match next(read, from, self.facts.as_ref()) {
        Ok(Next::Due(due)) if self.ends.is_none_or(|ends| due.at <= ends) => {
          let edge = schedule::moved(zone, due.at, lasts);
          if edge > after {
            return SourceTurn::At(edge);
          }

          from = due.at;
        }
        Ok(Next::Due(_) | Next::Ended) | Err(_) => return SourceTurn::Ended,
        Ok(Next::Waiting | Next::Paused | Next::Unfound) => return SourceTurn::Waiting,
      }
    }

    SourceTurn::Waiting
  }

  fn late_rings(&self, edge: Edge) -> Vec<LateRing> {
    let Some(read) = self.schedule.as_ref().filter(|_| edge != Edge::Done) else {
      return Vec::new();
    };
    // Only a promise keeps its rings, and those last no time.
    let read = || late_rings(read, self.facts.as_ref()).unwrap_or_default();
    self.late.get_or_init(read).clone()
  }

  /// None in a pause, which hides every turn.
  fn own_turns(&self, edge: Edge) -> Option<(i64, Vec<i64>)> {
    let read = self
      .schedule
      .as_ref()
      .filter(|read| edge != Edge::Done && read.paused.is_none() && !self.pending)?;
    Some((self.facts.marks?.settled_at, own_turns(read, self.facts.as_ref()).ok()?))
  }
}

impl Facts {
  /// The moment a signal happened, or for one from before the rules were set, when they were.
  fn happened(&self, noted: &Noted) -> i64 {
    self.marks.map_or(noted.at, |marks| noted.at.max(marks.settled_at + 1))
  }

  /// Whether an earlier reading found a signal held back for `rule`, or with none named, for any.
  fn is_held(&self, rule: Option<usize>, noted: &Noted) -> bool {
    let holders = self.late.get(&noted.id);
    holders.is_some_and(|holders| rule.is_none_or(|rule| holders.contains_key(&rule)))
  }

  /// The signals by the day of whose own turn that reading judged it for `rule`.
  fn judged_by(&self, rule: Option<usize>, noted: &Noted) -> BTreeSet<String> {
    let judged = rule.and_then(|rule| self.late.get(&noted.id)?.get(&rule));
    judged.cloned().unwrap_or_default()
  }

  /// Whether the moment a signal happened was read past before it was told.
  fn is_late(&self, noted: &Noted) -> bool {
    self
      .marks
      .is_some_and(|marks| self.happened(noted) <= marks.cursor && noted.heard_at > marks.read_at)
  }

  /// When a signal told late was told; none for one told in time. It stays late for `rule` while it is held back for
  /// it.
  fn earliest(&self, rule: Option<usize>, noted: &Noted) -> Option<i64> {
    (self.is_late(noted) || self.is_held(rule, noted)).then_some(noted.heard_at)
  }

  /// The moment a signal counts from: when it happened, or for one told late, when it was told, until a later reading
  /// has passed that.
  fn moment(&self, noted: &Noted) -> i64 {
    if self.is_late(noted) { noted.heard_at } else { self.happened(noted) }
  }

  /// `moment`, but for one from before the rules were set, when it really happened.
  fn came(&self, noted: &Noted) -> i64 {
    if self.is_late(noted) { noted.heard_at } else { noted.at }
  }

  /// The last turn of each `near` rule marked where the other promise's stood for a signal told late: as it rings, for
  /// what is held back then, and as it is read again, since that one may show it only once it rang itself.
  fn mark_late(&mut self, schedule: &Schedule) -> Held<()> {
    let mut late = Vec::new();
    for (rule, beside) in &self.beside {
      if !beside.late
        && rang_beside_late(schedule, *rule, beside.at, self).map_err(|why| Fault::Failed(why.0))?
      {
        late.push(*rule);
      }
    }
    for rule in late {
      self.beside.entry(rule).and_modify(|beside| beside.late = true);
    }

    Ok(())
  }

  /// Keeps when `due` rang where a later reading would not find it: a signal's told late, every turn of a rule with a
  /// `count`, the one of a rule that rings once, and of a rule near another promise the last and those beside late
  /// rings.
  pub fn keep(&mut self, schedule: &Schedule, due: &Due) -> Held<()> {
    let rule = |place: usize| schedule.rules.get(place);
    let counted = |place: usize| rule(place).is_some_and(|rule| rule.count.is_some());
    let once = |place: usize| rule(place).and_then(|rule| rule.on.as_ref()).is_some_and(|on| !on.each);
    let late = |(rule, id): &&(usize, String)| {
      let mut noted = self.signals.iter().filter(|noted| noted.id == *id);
      counted(*rule) || noted.any(|noted| self.earliest(Some(*rule), noted).is_some())
    };
    let signals = due.signals.iter().filter(late).cloned();
    let deadlines = due.deadlines.iter().filter(|(rule, _)| counted(*rule));
    let deadlines = deadlines.map(|(rule, by)| (*rule, Name::Deadline(*by).key()));
    let once = due.rules.iter().filter(|rule| once(**rule)).map(|rule| (*rule, due.name.key()));
    let kept: Vec<_> = signals.chain(deadlines).chain(once).collect();
    for (rule, name) in kept {
      self.rang.entry(rule).or_default().insert(name, due.at);
    }
    for near in (0..schedule.rules.len()).filter(|near| rule(*near).is_some_and(|rule| rule.near.is_some()))
    {
      let turns = beside_late(schedule, near, self).map_err(|why| Fault::Failed(why.0))?;
      let moved = |turn: i64| schedule.changes.iter().any(|change| change.turn == turn);
      let rung = turns.into_iter().filter(|turn| {
        !turn.rung && turn.at == Some(due.at) && (due.rules.contains(&near) || moved(turn.turn))
      });
      for turn in rung {
        let given = self.given.entry(near).or_default().entry(turn.found).or_default();
        given.insert(turn.turn, Some(due.at));
      }
    }
    for near in due.rules.iter().filter(|near| rule(**near).is_some_and(|rule| rule.near.is_some())) {
      self.beside.insert(
        *near,
        Beside {
          at: due.at,
          late: false,
        },
      );
    }

    self.mark_late(schedule)
  }

  /// What `keep` kept of the rule at `rule`, less the signals that are themselves no longer kept.
  pub fn kept(&self, schedule: &Schedule, rule: usize) -> BTreeMap<String, i64> {
    let mut kept = self.rang(rule);
    if schedule.rules.get(rule).and_then(|rule| rule.on.as_ref()).is_some_and(|on| on.each) {
      kept.retain(|id, _| Name::is_deadline(id) || self.signals.iter().any(|noted| noted.id == *id));
    }

    kept
  }

  /// What the `near` rule at `rule` gave beside late rings, as they stand at `at`, less those the other promise has not
  /// shown for so long that none of their turns can still come.
  pub fn given_now(&self, schedule: &Schedule, rule: usize, at: i64) -> GivenTurns {
    let turns = beside_late(schedule, rule, self).unwrap_or_default();
    let mut given = self.given(rule);
    given.retain(|found, _| *found > at - GIVEN_MS || turns.iter().any(|turn| turn.found == *found));
    for turn in turns {
      given.entry(turn.found).or_default().entry(turn.turn).or_insert(None);
    }
    given
  }

  /// When the last of the signals that count from `until` or earlier was heard.
  pub fn heard_by(&self, until: i64) -> Option<i64> {
    let behind = self
      .signals
      .iter()
      .filter(|noted| self.earliest(None, noted).unwrap_or_else(|| self.happened(noted)) <= until);
    behind.map(|noted| noted.heard_at).max()
  }

  /// The signals matching `signal` that `takes` lets in, as `rule` reads them, oldest first.
  fn matching(&self, rule: Option<usize>, signal: &Signal, takes: impl Fn(&Noted) -> bool) -> Vec<Heard> {
    // Speech asked of nobody in particular is somebody else's than the agent's own.
    let anyone = signal.event == SPOKEN && signal.subjects.iter().all(|subject| subject.kind != PERSON);
    let mut heard: Vec<Heard> = self
      .signals
      .iter()
      .filter(|noted| noted.event == signal.event && takes(noted))
      .filter(|noted| !(anyone && noted.agent_key.as_deref() == Some(self.agent.as_str())))
      .filter(|noted| signal.subjects.iter().all(|subject| noted.subjects.0.contains(subject)))
      .map(|noted| Heard {
        id: noted.id.clone(),
        at: self.moment(noted),
        happened: self.happened(noted),
        came: self.came(noted),
        earliest: self.earliest(rule, noted),
        held: self.is_held(rule, noted),
        judged_by: self.judged_by(rule, noted),
        heard_at: noted.heard_at,
        unread: self.marks.is_some_and(|marks| noted.heard_at > marks.read_at).then_some(noted.heard_at),
      })
      .collect();
    heard.sort_by_key(|heard| heard.at);
    heard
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
    self.matching(None, signal, |noted| noted.at >= from)
  }

  fn awaited(&self, rule: usize, signal: &Signal, start: i64) -> Vec<Heard> {
    let rule = Some(rule);
    self.matching(rule, signal, |noted| noted.at >= start || self.is_held(rule, noted))
  }

  fn source_turn(&self, of: &NearSource, edge: Edge, after: i64) -> SourceTurn {
    let source = self.sources.iter().find(|(named, _)| named == of);
    source.map_or(SourceTurn::Ended, |(_, source)| source.turn(edge, after))
  }

  fn late_rings(&self, of: &NearSource, edge: Edge) -> Vec<LateRing> {
    let source = self.sources.iter().find(|(named, _)| named == of);
    source.map_or_else(Vec::new, |(_, source)| source.late_rings(edge))
  }

  fn own_turns(&self, of: &NearSource, edge: Edge) -> Option<(i64, Vec<i64>)> {
    self.sources.iter().find(|(named, _)| named == of)?.1.own_turns(edge)
  }

  fn told(&self, rule: usize) -> Told {
    self.told.get(&rule).copied().unwrap_or_default()
  }

  fn rang(&self, rule: usize) -> BTreeMap<String, i64> {
    self.rang.get(&rule).cloned().unwrap_or_default()
  }

  fn given(&self, rule: usize) -> GivenTurns {
    self.given.get(&rule).cloned().unwrap_or_default()
  }

  fn beside(&self, rule: usize) -> Option<Beside> {
    self.beside.get(&rule).copied()
  }

  fn cursor(&self) -> Option<i64> {
    self.marks.map(|marks| marks.cursor)
  }

  fn done(&self, rule: usize) -> Option<i64> {
    self.done.get(&rule).copied()
  }
}

/// The events a schedule listens for.
pub(super) fn events(schedule: &Schedule) -> Vec<String> {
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

/// Each signal the schedule listens for, by the subjects the database can tell apart; a person's are matched
/// once their keys are known.
fn matchers(schedule: &Schedule) -> Vec<Signal> {
  let on = schedule.rules.iter().filter_map(|rule| rule.on.as_ref()).flat_map(|on| {
    let single = on.event.iter().map(|event| Signal {
      event: event.clone(),
      subjects: on.subjects.clone(),
    });
    single.chain(on.all.iter().cloned())
  });
  let again = schedule.again.iter().filter_map(|again| again.until.as_ref());
  on.chain(schedule.unless.iter().cloned())
    .chain(again.cloned())
    .map(|mut signal| {
      signal.subjects.retain(|subject| subject.kind != PERSON);
      signal
    })
    .collect()
}

/// A signal's person named by every key the brain knows that person by.
async fn named_by_every_key(conn: &mut PgConnection, brain_id: i64, signals: &mut [Noted]) -> Held<()> {
  let keys: Vec<(String, String)> = sqlx::query_as(
    "SELECT s.key, k.key FROM subjects s JOIN subject_keys k ON k.subject_id = s.id \
     WHERE s.brain_id = $1 AND s.type = $2",
  )
  .bind(brain_id)
  .bind(PERSON)
  .fetch_all(&mut *conn)
  .await?;
  for noted in signals {
    let said: Vec<String> =
      noted.subjects.0.iter().filter(|s| s.kind == PERSON).map(|s| s.key.clone()).collect();
    for said in said {
      let own = keys.iter().filter(|(own, other)| *own == said || *other == said).map(|(own, _)| own);
      for own in own {
        let others = keys.iter().filter(|(key, _)| key == own).map(|(_, other)| other);
        noted.subjects.0.extend(std::iter::once(own).chain(others).map(|key| SubjectKey {
          kind: PERSON.to_owned(),
          key: key.clone(),
        }));
      }
    }
  }

  Ok(())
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
pub(super) async fn lineage_of(conn: &mut PgConnection, brain_id: i64, id: i64) -> Held<Option<i64>> {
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

/// Every anchor a `near` rule names stands, unless the lineage written over leaned on it already.
async fn anchored(conn: &mut PgConnection, schedule: &Schedule, own: Option<i64>) -> Held<()> {
  let mut had = Vec::new();
  if let Some(own) = own
    && let Some(state) = state_of(conn, own).await?
  {
    had = anchors(&state.schedule.0)
      .map(|(unit, key)| (unit.to_owned(), key.to_owned()))
      .collect();
  }

  for (unit, key) in anchors(schedule) {
    let stands: bool =
      sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM schedule_anchors WHERE unit = $1 AND key = $2)")
        .bind(unit)
        .bind(key)
        .fetch_one(&mut *conn)
        .await?;
    if !stands && !had.iter().any(|(had_unit, had_key)| had_unit == unit && had_key == key) {
      return Err(Fault::BadRequest(format!("`near` names anchor {unit}/{key}, which does not stand.")));
    }
  }

  Ok(())
}

/// Whether a memory `schedule` stands near leads back to the lineage `own`, by the schedules as they stand.
pub(super) async fn leans_back(
  conn: &mut PgConnection,
  brain_id: i64,
  schedule: &Schedule,
  own: i64,
) -> Held<bool> {
  let mut leaned: Vec<i64> = named(schedule).collect();
  let mut seen = BTreeSet::new();
  while let Some(id) = leaned.pop() {
    let Some(lineage) = lineage_of(conn, brain_id, id).await? else { continue };
    if lineage == own {
      return Ok(true);
    }

    if seen.insert(lineage)
      && let Some(Json(other)) = stands(conn, brain_id, lineage).await?.and_then(|row| row.schedule)
    {
      leaned.extend(named(&other));
    }
  }

  Ok(false)
}

/// The lineages a schedule's `near` rules name.
async fn followed(conn: &mut PgConnection, brain_id: i64, schedule: &Schedule) -> Held<BTreeSet<i64>> {
  let mut found = BTreeSet::new();
  for id in named(schedule) {
    found.extend(lineage_of(conn, brain_id, id).await?);
  }

  Ok(found)
}

/// Whether a promise with the schedule `own` would be moved by a brain file's, `given`, whose rules near a memory
/// that stands elsewhere here came to these rows, none where there is no row: one of them is none it stands near
/// already, or a live one it stands near is no longer named.
pub(super) async fn moves(
  conn: &mut PgConnection,
  brain_id: i64,
  own: &Schedule,
  given: Option<&Schedule>,
  elsewhere: &[Option<i64>],
) -> Held<bool> {
  if elsewhere.is_empty() {
    return Ok(false);
  }

  let mut follows = followed(conn, brain_id, own).await?;
  for row in elsewhere {
    let Some(id) = row else { return Ok(true) };
    let lineage = lineage_of(conn, brain_id, *id).await?;
    if lineage.is_none_or(|lineage| !follows.contains(&lineage)) {
      return Ok(true);
    }
  }

  if let Some(given) = given {
    for lineage in followed(conn, brain_id, given).await? {
      follows.remove(&lineage);
    }
  }

  for lineage in follows {
    let row = stands(conn, brain_id, lineage).await?;
    if row.is_some_and(|row| row.status == MemoryStatus::Active.name()) {
      return Ok(true);
    }
  }

  Ok(false)
}

/// The anchors a schedule's `near` rules name, by unit and key.
pub(super) fn anchors(schedule: &Schedule) -> impl Iterator<Item = (&str, &str)> {
  schedule.rules.iter().filter_map(|rule| match &rule.near.as_ref()?.of {
    NearSource::Anchor { unit, key } => Some((unit.as_str(), key.as_str())),
    NearSource::Memory(_) => None,
  })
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

pub(super) async fn state_of(conn: &mut PgConnection, lineage: i64) -> Held<Option<State>> {
  Ok(
    sqlx::query_as(&format!("SELECT {STATE_COLUMNS} FROM schedules WHERE lineage_id = $1 FOR UPDATE"))
      .bind(lineage)
      .fetch_optional(&mut *conn)
      .await?,
  )
}

/// What reading `schedule` asks of the database, the sources of its `near` rules loaded in turn; a source
/// already on the way there is left out, so a circle of promises ends.
pub(super) async fn facts(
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
    facts.rang = state.told.0.iter().map(|(rule, counted)| (*rule, counted.rang.clone())).collect();
    facts.given = state.told.0.iter().map(|(rule, counted)| (*rule, counted.given.clone())).collect();
    facts.beside = state
      .told
      .0
      .iter()
      .filter_map(|(rule, counted)| Some((*rule, counted.beside?)))
      .collect();
    facts.done = state.done.0.clone();
    facts.late = holders(&state.late.0);
  }

  facts.marks = state.map(|state| Marks {
    settled_at: state.settled_at,
    cursor: state.cursor,
    read_at: state.read_at,
  });
  let matchers = matchers(schedule);
  if !matchers.is_empty() {
    facts.agent = brain_of(conn, brain_id).await?.agent_key;
    facts.signals = sqlx::query_as(
      "SELECT id, event, subjects, at, agent_key, heard_at FROM schedule_signals WHERE event = ANY($2) AND EXISTS \
       (SELECT 1 FROM jsonb_array_elements($1) m WHERE event = m->>'event' AND subjects @> COALESCE(m->'subjects', '[]')) \
       ORDER BY at, id",
    )
    .bind(Json(&matchers))
    .bind(events(schedule))
    .fetch_all(&mut *conn)
    .await?;
    named_by_every_key(conn, brain_id, &mut facts.signals).await?;
  }

  for rule in &schedule.rules {
    let Some(near) = &rule.near else { continue };
    let source = source(conn, brain_id, &near.of, seen).await?;
    if let Some(source) = source {
      facts.sources.push((near.of.clone(), source));
    }
  }

  facts.mark_late(schedule)?;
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
      let ends = row.valid_to.filter(|_| row.status == MemoryStatus::Done.name());
      done.extend(ends);

      let found = Source {
        live: row.live(),
        pending: row.status == MemoryStatus::Pending.name(),
        schedule: row
          .schedule
          .filter(|_| row.status == MemoryStatus::Active.name() || ends.is_some())
          .map(|json| json.0),
        done,
        ends,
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

/// One lineage's state stopped: no turn or repeat of it falls due, and the tellings it owed are dropped.
async fn stop(conn: &mut PgConnection, lineage: i64) -> Held<()> {
  for stopping in [
    "UPDATE schedules SET standing = 'stopped', next_at = NULL, next_turn = NULL, open = NULL, again_at = NULL, \
     late = '[]' WHERE lineage_id = $1",
    "UPDATE schedule_tellings SET state = 'dropped' WHERE lineage_id = $1 AND state = 'owed'",
  ] {
    sqlx::query(stopping).bind(lineage).execute(&mut *conn).await?;
  }

  Ok(())
}

/// The signals the schedule that stood still holds back at `at`. A turn it had before then is spent, whatever passed it
/// over, unless a ring of its own is owed yet; one at that very moment may be of a signal told just now.
async fn still_held(conn: &mut PgConnection, brain_id: i64, state: &State, at: i64) -> Held<HeldBack> {
  let schedule = &state.schedule.0;
  let read = facts(conn, brain_id, schedule, state.seed, Some(state), &mut Vec::new()).await?;
  let unrung = state.next_at.is_some_and(|due| due <= at);
  let after = if unrung { state.cursor } else { at - 1 };
  held(schedule, after, state.cursor.max(at), &read).map_err(|why| Fault::Failed(why.0))
}

/// One lineage's state made what its rows now say: running where its live row is an active one carrying a
/// schedule, stopped otherwise. A schedule that changed, or one starting again, is read from `at`, or from where it
/// was already read to; one that stands as it was goes on from where it was, its counts kept while its rules are.
async fn reckon(conn: &mut PgConnection, brain_id: i64, lineage: i64, at: i64) -> Held<()> {
  let row = stands(conn, brain_id, lineage).await?.filter(Stands::live);
  let mut state = state_of(conn, lineage).await?;
  let Some((status, Json(schedule))) = row.and_then(|row| Some((row.status, row.schedule?))) else {
    return stop(conn, lineage).await;
  };

  // What fell due under the schedule that stood rings before the new one is read.
  if let Some(standing) = &state
    && standing.schedule.0 != schedule
    && standing.next_at.is_some_and(|due| due <= at)
    && ring_state(conn, brain_id, lineage, standing, at).await?
  {
    state = state_of(conn, lineage).await?;
  }

  let kept = state.as_ref().filter(|state| state.rules.0 == schedule.rules);
  let resumed = state
    .as_ref()
    .filter(|state| state.standing != name_of(RunStanding::Stopped) && state.schedule.0 == schedule);
  // `at` may be older than the last reading, which held the brain first: what that one read is not read again.
  let cursor = state.as_ref().map_or(at, |state| state.cursor.max(at));
  let read_at = state.as_ref().map_or(at, |state| state.read_at.max(at));
  let mut late = match &state {
    Some(state)
      if state.standing != name_of(RunStanding::Stopped)
        && (state.schedule.0 != schedule || !state.late.0.is_empty()) =>
    {
      still_held(conn, brain_id, state, at).await?
    }
    _ => HeldBack::new(),
  };
  if let Some(state) = &state
    && kept.is_none()
  {
    late = handed_on(&late, &state.rules.0, &schedule.rules);
  }
  let mut started = State {
    seed: state.as_ref().map_or(lineage, |state| state.seed),
    rules: Json(schedule.rules.clone()),
    settled_at: kept.map_or(cursor, |state| state.settled_at),
    cursor: resumed.map_or(cursor, |state| state.cursor),
    read_at: resumed.map_or(read_at, |state| state.read_at),
    late: Json(late),
    told: kept.map_or_else(Json::default, |state| state.told.clone()),
    done: kept.map_or_else(Json::default, |state| state.done.clone()),
    open: kept.and_then(|state| state.open.clone()),
    schedule: Json(schedule.clone()),
    next_at: None,
    standing: String::new(),
  };
  if let Some(state) = &state
    && kept.is_none()
  {
    for (place, rule) in schedule.rules.iter().enumerate().filter(|(_, rule)| rule.near.is_some()) {
      let was = state.rules.0.iter().position(|was| was.near == rule.near && was.zone == rule.zone);
      if let Some(counted) = was.and_then(|was| state.told.0.get(&was)) {
        started.told.0.entry(place).or_default().given = counted.given.clone();
      }
    }
  }
  let (standing, next_at, turn) = if status == MemoryStatus::Active.name() {
    let mut read = facts(conn, brain_id, &schedule, started.seed, Some(&started), &mut Vec::new()).await?;
    let refused = |why: schedule::Invalid| Fault::BadRequest(why.0);
    started.late = Json(held(&schedule, started.cursor, started.cursor, &read).map_err(refused)?);
    read.late = holders(&started.late.0);
    for (rule, counted) in &mut started.told.0 {
      counted.beside = read.beside.get(rule).copied();
    }
    for near in (0..schedule.rules.len()).filter(|near| schedule.rules[*near].near.is_some()) {
      let given = read.given_now(&schedule, near, started.cursor);
      read.given.insert(near, given.clone());
      if !given.is_empty() || started.told.0.contains_key(&near) {
        started.told.0.entry(near).or_default().given = given;
      }
    }
    let found = next(&schedule, started.cursor, &read).map_err(refused)?;
    standing_of(&found)
  } else {
    (RunStanding::Stopped, None, None)
  };

  sqlx::query(
    "INSERT INTO schedules (lineage_id, brain_id, seed, schedule, rules, settled_at, cursor, told, done, open, \
     next_turn, next_at, standing, read_at, late) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
     ON CONFLICT (lineage_id) DO UPDATE SET schedule = $4, rules = $5, settled_at = $6, cursor = $7, told = $8, \
     done = $9, open = $10, next_turn = $11, next_at = $12, standing = $13, read_at = $14, late = $15",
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
  .bind(started.read_at)
  .bind(&started.late)
  .execute(&mut *conn)
  .await?;
  if standing == RunStanding::Stopped {
    return stop(conn, lineage).await;
  }

  // A paused promise or one whose turn is gone is told no more.
  if started.open.is_none() || standing == RunStanding::Paused {
    sqlx::query("UPDATE schedules SET again_at = NULL WHERE lineage_id = $1")
      .bind(lineage)
      .execute(&mut *conn)
      .await?;
  }

  Ok(())
}

/// The lineages of a brain whose running schedules stand before or after a memory of `lineage`.
pub(super) async fn leaning_on(conn: &mut PgConnection, brain_id: i64, lineage: i64) -> Held<Vec<i64>> {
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

/// The brain and the lineage of each running promise of any brain whose schedule `reads` takes.
async fn running(conn: &mut PgConnection, reads: impl Fn(&Schedule) -> bool) -> Held<Vec<(i64, i64)>> {
  let running: Vec<(i64, i64, Json<Schedule>)> = sqlx::query_as(
    "SELECT brain_id, lineage_id, schedule FROM schedules WHERE standing <> 'stopped' ORDER BY lineage_id",
  )
  .fetch_all(&mut *conn)
  .await?;
  let taken = running.into_iter().filter(|(_, _, schedule)| reads(&schedule.0));

  Ok(taken.map(|(brain_id, lineage, _)| (brain_id, lineage)).collect())
}

/// Every running promise whose schedule `reads` takes, as `running` answers them, its brain held first. They are
/// listed anew once the brains are held, since one may have been written meanwhile; no other brain is taken then,
/// which would break the order of the ids.
pub(super) async fn hold_reading(
  conn: &mut PgConnection,
  reads: impl Fn(&Schedule) -> bool,
) -> Held<Vec<(i64, i64)>> {
  let held: BTreeSet<i64> =
    running(conn, &reads).await?.into_iter().map(|(brain_id, _)| brain_id).collect();
  hold_each_brain(conn, held.iter().copied()).await?;
  let listed = running(conn, &reads).await?;

  Ok(listed.into_iter().filter(|(brain_id, _)| held.contains(brain_id)).collect())
}

/// Every running promise whose schedule `reads` takes reckoned again, once `hold_reading` holds its brain.
pub(super) async fn refresh_reading(
  conn: &mut PgConnection,
  at: i64,
  reads: impl Fn(&Schedule) -> bool,
) -> Held<()> {
  for (brain_id, lineage) in hold_reading(conn, reads).await? {
    refresh_schedule(conn, brain_id, lineage, at).await?;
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
    let settled = self.carried(conn, brain, incoming, own, at).await?;
    anchored(conn, &settled, own).await?;
    Ok(settled)
  }

  /// A schedule a brain file brings: as `settled`, but an anchor this install does not have yet is waited for.
  pub(super) async fn carried(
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
    for id in named(schedule) {
      if lineage_of(conn, brain_id, id).await?.is_none() {
        return Err(Fault::BadRequest(format!(
          "`near` names memory {id}, which brain {brain_id} does not hold."
        )));
      }
    }

    if let Some(own) = own
      && leans_back(conn, brain_id, schedule, own).await?
    {
      return Err(Fault::BadRequest("`near` leans back on the promise itself.".to_owned()));
    }

    Ok(())
  }

  /// The schedule read after `at` or where its lineage has got to, whichever is later.
  pub(super) async fn reading_of(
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
    let tellings: Vec<TellingRow> = sqlx::query_as(
      "SELECT turn, nth, at, missed, told_at, failure FROM schedule_tellings WHERE lineage_id = $1 \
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
      tellings: tellings.into_iter().map(Telling::from).collect(),
    })
  }

  /// One memory's promise and what it is doing.
  pub async fn schedule_status(&self, brain_id: i64, id: i64) -> Held<ScheduleStatus> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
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
    hold_brain(&mut tx, brain_id).await?;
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
    let chain = || -> Vec<usize> {
      let places = schedule.rules.iter().enumerate();
      places.filter(|(_, rule)| chained(rule)).map(|(place, _)| place).collect()
    };
    let rules = open.clone().unwrap_or_else(chain);
    let Some(state) = state.filter(|_| open.is_some() || !rules.is_empty()) else {
      return Err(Fault::Conflict(format!(
        "No turn of memory {} is open for {actor} to mark done.",
        row.id
      )));
    };

    let mut done = state.done.0;
    done.extend(rules.into_iter().map(|rule| (rule, at)));
    sqlx::query("UPDATE schedules SET done = $2, open = NULL, again_at = NULL WHERE lineage_id = $1")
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
      Some(id) => {
        hold_brain(&mut tx, id).await?;
        brain_of(&mut tx, id).await?
      }
      None => Brain {
        id: 0,
        kind: BrainKind::Agent,
        account_key: String::new(),
        agent_key: String::new(),
        name: String::new(),
        created_at: at,
        listed: false,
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
    refresh_reading(&mut tx, at, |schedule| schedule.country.as_ref() == Some(&country)).await?;
    self.commit(tx).await?;
    Ok(HolidayYear {
      country,
      year,
      days: body.days.clone(),
    })
  }
}
