//! The routes of the promises memories keep (docs/design.md, 「Schedules」).

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::{get, post, put};
use bmo_brain_client::{
  Cursor, HolidayYear, Page, ScheduleChange, SchedulePreview, ScheduleReading, ScheduleStatus,
  ScheduledMemory, TabledHolidays,
};

use super::{Answer, Body, Brain, Key, Query};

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

pub(super) fn routes() -> Router<Brain> {
  Router::new()
    .route("/brains/{brainId}/schedules", get(schedules))
    .route("/brains/{brainId}/memories/{memoryId}/schedule", get(schedule).patch(schedule_change))
    .route("/schedule-previews", post(schedule_preview))
    .route("/holidays/{country}/{year}", put(holidays_put))
}
