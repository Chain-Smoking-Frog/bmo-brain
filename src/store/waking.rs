//! The promises as their moments come (docs/design.md, 「Schedules」): a turn that fell due written as a telling
//! owed, told again while it is not done, delivered or put off, and a promise with nothing left closed.

use std::collections::BTreeSet;

use bmo_brain_client::{Edge, MemoryMove, MemoryStatus, NearSource, Schedule, ScheduleReading};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};

use super::nodes::hold_brain;
use super::schedules::{
  Open, SCHEDULE_ENDED, State, facts, leaning_on, lineage_of, refresh_schedule, state_of,
};
use super::{Held, Store};
use crate::schedule::{self, Context, Next, held, next};

/// A turn this late is told as late, and a chain counts from when it is told.
pub const LATE_MS: i64 = 60 * 1000;

/// The most turns passed over that are counted one by one.
pub const MOST_MISSED: u32 = 10_000;

const HOUR_MS: i64 = 60 * 60 * 1000;

/// The first and the longest wait before a telling is tried again.
const RETRY_MS: i64 = 5 * 1000;
const RETRY_MOST_MS: i64 = 10 * 60 * 1000;

/// A schedule with a turn due, unless it still owes a telling: a receiver long away is then told once.
const DUE: &str = "standing = 'due' AND NOT EXISTS (SELECT 1 FROM schedule_tellings t \
                   WHERE t.lineage_id = s.lineage_id AND t.state = 'owed')";

/// The owed tellings of memories that may be told.
const OWED: &str = "FROM schedule_tellings t JOIN schedules s ON s.lineage_id = t.lineage_id \
                    JOIN memories m ON m.lineage_id = t.lineage_id AND m.status = 'active' \
                    AND m.schedule IS NOT NULL JOIN brains b ON b.id = s.brain_id \
                    WHERE t.state = 'owed' AND s.standing <> 'stopped'";

/// One telling owed, with what its words are made of.
#[derive(Debug, FromRow)]
pub struct Owed {
  pub lineage_id: i64,
  pub turn: String,
  pub nth: i32,
  /// When it fell due.
  pub at: i64,
  pub missed: i32,
  pub unconfirmed: bool,
  pub brain_id: i64,
  pub agent_key: String,
  /// The lineage the promise began under, which a merge keeps.
  pub seed: i64,
  pub memory_id: i64,
  pub text: String,
  #[sqlx(json)]
  pub schedule: Schedule,
  /// Which repeat of its turn this is, 0 for the first telling.
  pub repeat: i32,
}

/// The turns due under `state` written as one telling and the schedule moved past them; false where none is
/// due or one is still owed. A signal among them may have been heard after `at`, while the brain was waited for:
/// the ring then counts as of when it was heard, so the signal is not read as told late and rung again.
pub(super) async fn ring_state(
  conn: &mut PgConnection,
  brain_id: i64,
  lineage: i64,
  state: &State,
  mut at: i64,
) -> Held<bool> {
  let owed: bool = sqlx::query_scalar(
    "SELECT EXISTS (SELECT 1 FROM schedule_tellings WHERE lineage_id = $1 AND state = 'owed')",
  )
  .bind(lineage)
  .fetch_one(&mut *conn)
  .await?;
  if owed {
    return Ok(false);
  }

  let schedule = &state.schedule.0;
  let mut read = facts(conn, brain_id, schedule, state.seed, Some(state), &mut Vec::new()).await?;
  let mut after = state.cursor;
  let mut passed = 0;
  let mut rules = BTreeSet::new();
  let mut last = None;
  while let Next::Due(due) = next(schedule, after, &read).map_err(|why| super::Fault::Failed(why.0))? {
    if due.at > at {
      break;
    }

    // What a chain counts its next turn from, were this one told now.
    let told = if at - due.at > LATE_MS { at } else { due.at };
    for rule in &due.rules {
      let mut counted = read.told(*rule);
      counted.last = Some(told);
      read.told.insert(*rule, counted);
    }
    read.keep(schedule, &due)?;
    rules.extend(due.rules.iter().copied());
    after = due.at;
    at = read.heard_by(after).map_or(at, |heard| heard.max(at));
    passed += 1;
    last = Some(due);
    // Past the most counted, the walk leaps to the last hour for the latest turn.
    if passed == MOST_MISSED {
      after = after.max(at - HOUR_MS);
    }
  }

  let Some(last) = last else { return Ok(false) };
  let turn = last.name.key();
  let nth: i32 = sqlx::query_scalar(
    "INSERT INTO schedule_tellings (lineage_id, turn, nth, at, state, missed, unconfirmed) \
     SELECT $1, $2, COALESCE(MAX(nth) + 1, 0), $3, 'owed', $4, $5 FROM schedule_tellings \
     WHERE lineage_id = $1 AND turn = $2 RETURNING nth",
  )
  .bind(lineage)
  .bind(&turn)
  .bind(last.at)
  .bind(i32::try_from((passed - 1).min(MOST_MISSED)).unwrap_or(i32::MAX))
  .bind(last.unconfirmed)
  .fetch_one(&mut *conn)
  .await?;
  let late = held(schedule, last.at, last.at, &read).map_err(|why| super::Fault::Failed(why.0))?;
  let mut told = state.told.0.clone();
  for rule in &rules {
    let counted = told.entry(*rule).or_default();
    counted.last = read.told(*rule).last;
    counted.count += 1;
    counted.rang = read.kept(schedule, *rule);
    counted.beside = read.beside.get(rule).copied();
  }
  for (rule, given) in &read.given {
    if !given.is_empty() {
      told.entry(*rule).or_default().given = given.clone();
    }
  }
  let open = Open {
    turn,
    rules: rules.into_iter().collect(),
    first: nth,
    told_at: None,
  };
  sqlx::query(
    "UPDATE schedules SET cursor = $2, told = $3, open = $4, again_at = NULL, read_at = $5, late = $6 \
     WHERE lineage_id = $1",
  )
  .bind(lineage)
  .bind(last.at)
  .bind(Json(told))
  .bind(Json(open))
  .bind(at)
  .bind(Json(late))
  .execute(&mut *conn)
  .await?;
  Ok(true)
}

impl Store {
  /// Every turn due at `at` written as owed, every repeat due with it, and every promise with nothing left
  /// closed. One lineage that fails holds no other back.
  pub async fn ring(&self, at: i64) -> Held<()> {
    let due: Vec<(i64, i64)> = sqlx::query_as(&format!(
      "SELECT brain_id, lineage_id FROM schedules s WHERE next_at <= $1 AND {DUE} ORDER BY next_at, lineage_id"
    ))
    .bind(at)
    .fetch_all(&self.pool)
    .await?;
    let mut failed = Ok(());
    for (brain_id, lineage) in due {
      failed = failed.and(self.ring_one(brain_id, lineage, at).await);
    }

    let again: Vec<(i64, i64)> =
      sqlx::query_as("SELECT brain_id, lineage_id FROM schedules WHERE again_at <= $1 ORDER BY again_at")
        .bind(at)
        .fetch_all(&self.pool)
        .await?;
    for (brain_id, lineage) in again {
      failed = failed.and(self.ring_again(brain_id, lineage).await);
    }

    failed.and(self.close_ended(at).await)
  }

  async fn ring_one(&self, brain_id: i64, lineage: i64, at: i64) -> Held<()> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let Some(state) = state_of(&mut tx, lineage).await? else { return Ok(()) };
    if state.next_at.is_none_or(|due| due > at) {
      return Ok(());
    }

    ring_state(&mut tx, brain_id, lineage, &state, at).await?;
    refresh_schedule(&mut tx, brain_id, lineage, at).await?;
    self.commit(tx).await
  }

  /// The open turn told once more, unless it is done with: paused, stopped, or its `until` heard.
  async fn ring_again(&self, brain_id: i64, lineage: i64) -> Held<()> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let Some(state) = state_of(&mut tx, lineage).await? else { return Ok(()) };
    let again_at: Option<i64> = sqlx::query_scalar("SELECT again_at FROM schedules WHERE lineage_id = $1")
      .bind(lineage)
      .fetch_one(&mut *tx)
      .await?;
    let schedule = &state.schedule.0;
    let open = state.open.as_ref().map(|open| &open.0);
    let until = schedule.again.as_ref().and_then(|again| again.until.as_ref());
    let heard = match (until, open.and_then(|open| open.told_at)) {
      (Some(until), Some(since)) => {
        let read = facts(&mut tx, brain_id, schedule, state.seed, Some(&state), &mut Vec::new()).await?;
        !read.heard(until, since).is_empty()
      }
      _ => false,
    };
    let goes_on = !heard && state.standing != "paused" && state.standing != "stopped";
    if let (Some(open), Some(again_at), true) = (open, again_at, goes_on) {
      sqlx::query(
        "INSERT INTO schedule_tellings (lineage_id, turn, nth, at, state) \
         SELECT $1, $2, MAX(nth) + 1, $3, 'owed' FROM schedule_tellings WHERE lineage_id = $1 AND turn = $2",
      )
      .bind(lineage)
      .bind(&open.turn)
      .bind(again_at)
      .execute(&mut *tx)
      .await?;
    }

    sqlx::query("UPDATE schedules SET again_at = NULL WHERE lineage_id = $1")
      .bind(lineage)
      .execute(&mut *tx)
      .await?;
    self.commit(tx).await
  }

  /// Every promise whose last turn was told and that has nothing left is closed as done, save a fixed one and
  /// one another waits on to be done.
  async fn close_ended(&self, at: i64) -> Held<()> {
    const ENDED: &str = "FROM schedules s JOIN memories m ON m.lineage_id = s.lineage_id \
      AND m.status = 'active' AND NOT m.fixed AND m.held_by IS NULL \
      WHERE s.standing = 'ended' AND s.again_at IS NULL \
      AND EXISTS (SELECT 1 FROM schedule_tellings t WHERE t.lineage_id = s.lineage_id AND t.state = 'told' \
        AND t.at >= s.cursor) \
      AND NOT EXISTS (SELECT 1 FROM schedule_tellings t WHERE t.lineage_id = s.lineage_id AND t.state = 'owed')";
    let ended: Vec<(i64, i64, i64)> =
      sqlx::query_as(&format!("SELECT s.brain_id, s.lineage_id, m.id {ENDED} ORDER BY s.lineage_id"))
        .fetch_all(&self.pool)
        .await?;
    for (brain_id, lineage, memory) in ended {
      let mut tx = self.begin().await?;
      hold_brain(&mut tx, brain_id).await?;
      if awaited_done(&mut tx, brain_id, lineage).await? {
        continue;
      }

      // The memory first and its schedule after, as every writer of a row holds them.
      self.row_of(&mut tx, brain_id, memory, true).await?;
      state_of(&mut tx, lineage).await?;
      let still: bool = sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 {ENDED} AND m.id = $1)"))
        .bind(memory)
        .fetch_one(&mut *tx)
        .await?;
      if still {
        let closing = MemoryMove {
          status: MemoryStatus::Done,
          at: Some(at),
          actor_name: "bmo-brain".to_owned(),
          reason: Some(SCHEDULE_ENDED.to_owned()),
          text: None,
          standing: None,
        };
        self.move_in(&mut tx, brain_id, memory, &closing).await?;
        self.commit(tx).await?;
      }
    }

    Ok(())
  }

  /// When the next turn or repeat falls due.
  pub async fn next_ring(&self) -> Held<Option<i64>> {
    Ok(
      sqlx::query_scalar(&format!(
        "SELECT LEAST((SELECT MIN(next_at) FROM schedules s WHERE {DUE}), \
         (SELECT MIN(again_at) FROM schedules))"
      ))
      .fetch_one(&self.pool)
      .await?,
    )
  }

  /// The tellings to try at `at`, the oldest first.
  pub async fn owed_tellings(&self, at: i64) -> Held<Vec<Owed>> {
    Ok(
      sqlx::query_as(&format!(
        "SELECT t.lineage_id, t.turn, t.nth, t.at, t.missed, t.unconfirmed, s.brain_id, b.agent_key, s.seed, \
         m.id AS memory_id, m.text, m.schedule, \
         CASE WHEN s.open->>'turn' = t.turn THEN t.nth - (s.open->>'first')::int ELSE 0 END AS repeat \
         {OWED} AND t.retry_at <= $1 ORDER BY t.at, t.lineage_id"
      ))
      .bind(at)
      .fetch_all(&self.pool)
      .await?,
    )
  }

  /// Whether a telling listed before is owed yet: its memory may have been held back or closed since.
  pub async fn still_owed(&self, owed: &Owed) -> Held<bool> {
    Ok(
      sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 {OWED} AND t.lineage_id = $1 AND t.turn = $2 AND t.nth = $3)"
      ))
      .bind(owed.lineage_id)
      .bind(&owed.turn)
      .bind(owed.nth)
      .fetch_one(&self.pool)
      .await?,
    )
  }

  /// When the next telling put off is to be tried.
  pub async fn next_retry(&self) -> Held<Option<i64>> {
    Ok(
      sqlx::query_scalar(&format!("SELECT MIN(t.retry_at) {OWED}"))
        .fetch_one(&self.pool)
        .await?,
    )
  }

  /// What an owed telling's promise says after `at`.
  pub async fn told_reading(&self, owed: &Owed, at: i64) -> Held<ScheduleReading> {
    let mut conn = self.connection().await?;
    self.reading_of(&mut conn, owed.brain_id, owed.lineage_id, &owed.schedule, at).await
  }

  /// A telling delivered at `at`, and the next repeat of its turn set where the schedule asks one.
  pub async fn delivered(&self, owed: &Owed, at: i64) -> Held<()> {
    let mut tx = self.begin().await?;
    let state = state_of(&mut tx, owed.lineage_id).await?;
    let told = sqlx::query(
      "UPDATE schedule_tellings SET state = 'told', told_at = $4, failure = NULL \
       WHERE lineage_id = $1 AND turn = $2 AND nth = $3 AND state = 'owed'",
    )
    .bind(owed.lineage_id)
    .bind(&owed.turn)
    .bind(owed.nth)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let open = state.as_ref().and_then(|state| state.open.as_ref()).map(|open| open.0.clone());
    if let (Some(mut open), Some(state)) = (open, state)
      && told.rows_affected() == 1
      && open.turn == owed.turn
      && let Some(again) = &state.schedule.0.again
      && u32::try_from(owed.nth - open.first).is_ok_and(|told| told < again.times)
      && state.standing != "paused"
    {
      let zone = state.schedule.0.zone.as_deref().and_then(|zone| zone.parse().ok());
      let again_at = schedule::moved(zone.unwrap_or(chrono_tz::Tz::UTC), at, again.every);
      open.told_at.get_or_insert(at);
      sqlx::query("UPDATE schedules SET open = $2, again_at = $3 WHERE lineage_id = $1")
        .bind(owed.lineage_id)
        .bind(Json(open))
        .bind(again_at)
        .execute(&mut *tx)
        .await?;
    }

    self.commit(tx).await
  }

  /// A telling that did not get through, tried again later with why kept.
  pub async fn undelivered(&self, owed: &Owed, at: i64, why: &str) -> Held<()> {
    let mut tx = self.begin().await?;
    sqlx::query(
      "UPDATE schedule_tellings SET attempts = attempts + 1, failure = $4, \
       retry_at = $5 + LEAST($6 * (1 << LEAST(attempts, 20)), $7) \
       WHERE lineage_id = $1 AND turn = $2 AND nth = $3 AND state = 'owed'",
    )
    .bind(owed.lineage_id)
    .bind(&owed.turn)
    .bind(owed.nth)
    .bind(why)
    .bind(at)
    .bind(RETRY_MS)
    .bind(RETRY_MOST_MS)
    .execute(&mut *tx)
    .await?;
    self.commit(tx).await
  }
}

/// Whether a running promise stands after `lineage` is done.
async fn awaited_done(conn: &mut PgConnection, brain_id: i64, lineage: i64) -> Held<bool> {
  for leaning in leaning_on(conn, brain_id, lineage).await? {
    let Some(state) = state_of(conn, leaning).await? else { continue };
    for near in state.schedule.0.rules.iter().filter_map(|rule| rule.near.as_ref()) {
      if let NearSource::Memory(id) = near.of
        && near.edge == Edge::Done
        && lineage_of(conn, brain_id, id).await? == Some(lineage)
        && state.standing != "ended"
      {
        return Ok(true);
      }
    }
  }

  Ok(false)
}
