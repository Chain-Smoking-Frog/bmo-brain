//! The routes of the promises memories keep, and of what other units tell the brain for them (docs/design.md,
//! 「Schedules」).

use axum::Extension;
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::{get, post, put};
use bmo_brain_client::{
  Anchor, AnchorBody, AnchorRemoved, Cursor, ErrorCode, HolidayYear, Occurrence, Page, ScheduleChange,
  SchedulePreview, ScheduleReading, ScheduleStatus, ScheduledMemory, SignalTaken, TabledHolidays,
};

use super::{Answer, ApiError, Body, Brain, Caller, Key, Query};

async fn schedules(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<Cursor>,
) -> Answer<Json<Page<ScheduledMemory>>> {
  Ok(Json(brain.store.schedules(id, &query).await?))
}

async fn schedule(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
) -> Answer<Json<ScheduleStatus>> {
  Ok(Json(brain.store.schedule_status(id, memory).await?))
}

async fn schedule_change(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
  Body(body): Body<ScheduleChange>,
) -> Answer<Json<ScheduleStatus>> {
  Ok(Json(brain.store.schedule_change(id, memory, &body).await?))
}

async fn schedule_preview(
  State(brain): State<Brain>,
  Body(body): Body<SchedulePreview>,
) -> Answer<Json<ScheduleReading>> {
  Ok(Json(brain.store.schedule_preview(&body).await?))
}

async fn holidays_put(
  State(brain): State<Brain>,
  Key((country, year)): Key<(String, i32)>,
  Body(body): Body<TabledHolidays>,
) -> Answer<Json<HolidayYear>> {
  Ok(Json(brain.store.holidays_put(&country, year, &body).await?))
}

async fn signal(State(brain): State<Brain>, Body(body): Body<Occurrence>) -> Answer<Json<SignalTaken>> {
  Ok(Json(brain.store.take_signal(&body).await?))
}

// A unit that calls under a key writes the anchors under its own name alone.
fn writes_own(caller: &Caller, unit: &str) -> Answer<()> {
  match caller {
    Caller::Key(own) if own != unit => Err(ApiError::new(
      ErrorCode::Forbidden,
      "A key writes and removes the anchors of its own unit alone.",
    )),
    _ => Ok(()),
  }
}

async fn anchor_put(
  State(brain): State<Brain>,
  Extension(caller): Extension<Caller>,
  Key((unit, key)): Key<(String, String)>,
  Body(body): Body<AnchorBody>,
) -> Answer<Json<Anchor>> {
  writes_own(&caller, &unit)?;
  Ok(Json(brain.store.anchor_put(&unit, &key, &body).await?))
}

async fn anchor_delete(
  State(brain): State<Brain>,
  Extension(caller): Extension<Caller>,
  Key((unit, key)): Key<(String, String)>,
) -> Answer<Json<AnchorRemoved>> {
  writes_own(&caller, &unit)?;
  Ok(Json(brain.store.anchor_delete(&unit, &key).await?))
}

pub(super) fn routes() -> Router<Brain> {
  Router::new()
    .route("/brains/{brainId}/schedules", get(schedules))
    .route("/brains/{brainId}/memories/{memoryId}/schedule", get(schedule).patch(schedule_change))
    .route("/schedule-previews", post(schedule_preview))
    .route("/signals", post(signal))
    .route("/anchors/{unit}/{key}", put(anchor_put).delete(anchor_delete))
    .route("/holidays/{country}/{year}", put(holidays_put))
}
