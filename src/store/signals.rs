//! What other units say happened (docs/design.md, 「Schedules」): taken once by its id, the promises that listen
//! for it reckoned again, and let go of once none reads it.

use std::collections::BTreeMap;

use bmo_brain_client::{Occurrence, Schedule, SignalTaken};
use chrono_tz::Tz;
use sqlx::types::Json;

use super::brains::given;
use super::nodes::hold_each_brain;
use super::schedules::{events, refresh_schedule};
use super::{Fault, Held, Store, now};
use crate::schedule;

/// The most subjects one signal names.
const SUBJECTS_MOST: usize = 50;

/// Room kept for the zone a `start` is read in.
const ZONE_REACH_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// The earliest a signal of each event may have happened and still be read by this running schedule.
fn floors(read: &Schedule, cursor: i64) -> impl Iterator<Item = (String, i64)> {
  let zone = read.zone.as_deref().and_then(|zone| zone.parse().ok()).unwrap_or(Tz::UTC);
  events(read).into_iter().map(move |event| {
    let on = read.rules.iter().filter_map(|rule| Some((rule, rule.on.as_ref()?)));
    let floor = on
      .filter(|(_, on)| {
        on.event.as_ref() == Some(&event) || on.all.iter().any(|signal| signal.event == event)
      })
      .map(|(rule, on)| {
        if on.each {
          schedule::moved(zone, cursor, super::schedules::back(on.offset))
        } else {
          rule.start.map_or(i64::MIN, |start| schedule::instant(zone, start.0) - ZONE_REACH_MS)
        }
      })
      .fold(cursor, i64::min);
    (event, floor)
  })
}

impl Store {
  /// A signal kept and heard; one of an id already taken changes nothing.
  pub async fn take_signal(&self, body: &Occurrence) -> Held<SignalTaken> {
    given("id", &body.id)?;
    given("event", &body.event)?;
    if body.subjects.len() > SUBJECTS_MOST {
      return Err(Fault::BadRequest(format!("subjects names more than {SUBJECTS_MOST}.")));
    }

    let at = now();
    let mut tx = self.begin().await?;
    let taken = sqlx::query(
      "INSERT INTO schedule_signals (id, event, subjects, at, heard_at, agent_key) VALUES ($1, $2, $3, $4, $5, $6) \
       ON CONFLICT (id) DO NOTHING",
    )
    .bind(&body.id)
    .bind(&body.event)
    .bind(Json(&body.subjects))
    .bind(body.at)
    .bind(at)
    .bind(&body.agent)
    .execute(&mut *tx)
    .await?;
    if taken.rows_affected() == 0 {
      return Ok(SignalTaken { new: false });
    }

    let running: Vec<(i64, i64, Json<Schedule>)> = sqlx::query_as(
      "SELECT brain_id, lineage_id, schedule FROM schedules WHERE standing <> 'stopped' ORDER BY lineage_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let listening: Vec<(i64, i64)> = running
      .into_iter()
      .filter(|(_, _, schedule)| events(&schedule.0).contains(&body.event))
      .map(|(brain_id, lineage, _)| (brain_id, lineage))
      .collect();
    hold_each_brain(&mut tx, listening.iter().map(|(brain_id, _)| *brain_id)).await?;
    for (brain_id, lineage) in listening {
      refresh_schedule(&mut tx, brain_id, lineage, at).await?;
    }

    self.commit(tx).await?;
    Ok(SignalTaken { new: true })
  }

  /// The signals taken before `cut` that no running schedule reads any more let go of.
  pub async fn prune_signals(&self, cut: i64) -> Held<()> {
    let running: Vec<(Json<Schedule>, i64)> =
      sqlx::query_as("SELECT schedule, cursor FROM schedules WHERE standing <> 'stopped'")
        .fetch_all(&self.pool)
        .await?;
    let mut read: BTreeMap<String, i64> = BTreeMap::new();
    for (schedule, cursor) in running {
      for (event, floor) in floors(&schedule.0, cursor) {
        let earliest = read.entry(event).or_insert(floor);
        *earliest = floor.min(*earliest);
      }
    }

    let (events, floors): (Vec<String>, Vec<i64>) = read.into_iter().unzip();
    sqlx::query(
      "DELETE FROM schedule_signals s WHERE s.heard_at < $1 AND NOT EXISTS \
       (SELECT 1 FROM UNNEST($2::text[], $3::bigint[]) AS read (event, floor) \
       WHERE read.event = s.event AND s.at >= read.floor)",
    )
    .bind(cut)
    .bind(events)
    .bind(floors)
    .execute(&self.pool)
    .await?;
    Ok(())
  }
}
