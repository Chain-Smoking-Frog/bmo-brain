//! The times other units keep in the brain (docs/design.md, 「Schedules」), which a promise may stand before or
//! after.

use bmo_brain_client::{Anchor, AnchorBody, AnchorRemoved, Schedule, Span};
use sqlx::PgConnection;
use sqlx::types::Json;

use super::nodes::hold_each_brain;
use super::schedules::{anchors, refresh_schedule};
use super::{Fault, Held, Store, key, now};
use crate::schedule;

impl Store {
  /// An anchor written whole; one that says what stands already changes nothing.
  pub async fn anchor_put(&self, unit: &str, name: &str, body: &AnchorBody) -> Held<Anchor> {
    key("unit", unit)?;
    key("key", name)?;
    let at = now();
    let mut tx = self.begin().await?;
    let stored: Option<(Json<Schedule>, Option<Json<Span>>, i64)> = sqlx::query_as(
      "SELECT schedule, lasts, updated_at FROM schedule_anchors WHERE unit = $1 AND key = $2 FOR UPDATE",
    )
    .bind(unit)
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let defaults = self.scheduling.defaults();
    let settle =
      |at| schedule::settle(body.schedule.clone(), at, defaults).map_err(|why| Fault::BadRequest(why.0));
    let anchor = |schedule| Anchor {
      unit: unit.to_owned(),
      key: name.to_owned(),
      schedule,
      lasts: body.lasts,
    };
    // A rule without its `start` takes the moment of writing, so it is compared as written when this one was.
    if let Some((Json(schedule), lasts, written)) = stored
      && lasts.map(|lasts| lasts.0) == body.lasts
      && body.schedule.rules.iter().all(|rule| rule.after.is_none())
      && settle(written)? == schedule
    {
      return Ok(anchor(schedule));
    }

    let settled = settle(at)?;
    if settled.rules.iter().any(|rule| rule.near.is_some() || rule.on.is_some()) {
      return Err(Fault::BadRequest("An anchor's rules are times; it takes no `near` or `on`.".to_owned()));
    }

    let country = settled.country.clone().unwrap_or_default();
    let has_table: bool =
      sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM holiday_years WHERE country = $1)")
        .bind(&country)
        .fetch_one(&mut *tx)
        .await?;
    if let Some(country) = schedule::unknown_country(&settled, has_table) {
      return Err(Fault::HolidaysUnknown(format!(
        "No public holidays are known for {country}; table them, or leave holidays out of the schedule."
      )));
    }

    sqlx::query(
      "INSERT INTO schedule_anchors (unit, key, schedule, lasts, updated_at) VALUES ($1, $2, $3, $4, $5) \
       ON CONFLICT (unit, key) DO UPDATE SET schedule = $3, lasts = $4, updated_at = $5",
    )
    .bind(unit)
    .bind(name)
    .bind(Json(&settled))
    .bind(body.lasts.map(Json))
    .bind(at)
    .execute(&mut *tx)
    .await?;
    refresh_leaning(&mut tx, unit, name, at).await?;
    self.commit(tx).await?;
    Ok(anchor(settled))
  }

  pub async fn anchor_delete(&self, unit: &str, name: &str) -> Held<AnchorRemoved> {
    let mut tx = self.begin().await?;
    let removed = sqlx::query("DELETE FROM schedule_anchors WHERE unit = $1 AND key = $2")
      .bind(unit)
      .bind(name)
      .execute(&mut *tx)
      .await?
      .rows_affected()
      > 0;
    if removed {
      refresh_leaning(&mut tx, unit, name, now()).await?;
    }

    self.commit(tx).await?;
    Ok(AnchorRemoved { removed })
  }
}

/// Every running promise of any brain that stands near this anchor reckoned again.
async fn refresh_leaning(conn: &mut PgConnection, unit: &str, name: &str, at: i64) -> Held<()> {
  let running: Vec<(i64, i64, Json<Schedule>)> = sqlx::query_as(
    "SELECT brain_id, lineage_id, schedule FROM schedules WHERE standing <> 'stopped' ORDER BY lineage_id",
  )
  .fetch_all(&mut *conn)
  .await?;
  let leaning: Vec<(i64, i64)> = running
    .into_iter()
    .filter(|(_, _, schedule)| anchors(&schedule.0).any(|leaned| leaned == (unit, name)))
    .map(|(brain_id, lineage, _)| (brain_id, lineage))
    .collect();
  hold_each_brain(conn, leaning.iter().map(|(brain_id, _)| *brain_id)).await?;
  for (brain_id, lineage) in leaning {
    refresh_schedule(conn, brain_id, lineage, at).await?;
  }

  Ok(())
}
