//! The routes of the brains and their three tables (docs/boundary-api.md, 「Brains」), each one call of the
//! store.

use axum::Extension;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post, put};
use bmo_brain_client::{
  Brain as BrainMember, BrainsQuery, Confirmations, Consolidated, ConsolidationQuery, ConsolidationState,
  DuplicateCandidate, DuplicatesQuery, ExportQuery, Fold, Folded, Hits, Injected, Layer, LayerChange,
  LayersQuery, Learned, Learning, MemoriesQuery, Memory, MemoryMerge, MemoryMove, MemoryVersion,
  MissesQuery, NewBrain, NewLayer, NewMemory, NewNode, NewSubject, NodeLinking, OrgTopic, OrgTopicsQuery,
  Page, PairsApart, PersonaQuery, Phrasing, PhrasingQuery, Recall, RecallAsk, Recorded, Restoration,
  SearchMiss, SheetQuery, Similar, SimilarAsk, Subject, SubjectChange, SubjectsQuery, TalliesQuery, Tally,
  Tending, TypeCount, TypesQuery, UnconsolidatedEpisode, UnconsolidatedQuery, UnlinkQuery,
};
use bmo_brain_client::{BrainKind, OrgUnitQuery, RemovalCounts, Removed};
use bmo_brain_client::{
  Cursor, HolidayYear, ScheduleChange, SchedulePreview, ScheduleReading, ScheduleStatus, ScheduledMemory,
  TabledHolidays,
};
use bmo_brain_client::{Declaration, Holder, HoldersQuery, WithdrawalCounts, Withdrawn};
use bmo_brain_client::{ErrorCode, MemoryFix, PersonJoin, PersonJoined, RoomMove, RoomMoved};
use bmo_brain_client::{SharedRecallAsk, SharedRoomQuery, SharedSimilarAsk};

use super::{Answer, ApiError, Body, Brain, Caller, Key, Query};

type Created<T> = (StatusCode, Json<T>);

fn created<T>(member: T) -> Created<T> {
  (StatusCode::CREATED, Json(member))
}

fn written<T>((new, member): (bool, T)) -> Created<T> {
  let status = if new { StatusCode::CREATED } else { StatusCode::OK };
  (status, Json(member))
}

async fn brains(
  State(brain): State<Brain>,
  Query(query): Query<BrainsQuery>,
) -> Answer<Json<Page<BrainMember>>> {
  Ok(Json(brain.store.brains(&query).await?))
}

async fn org_topics(
  State(brain): State<Brain>,
  Query(query): Query<OrgTopicsQuery>,
) -> Answer<Json<Vec<OrgTopic>>> {
  Ok(Json(brain.store.org_topics(&query).await?))
}

async fn brain_add(State(brain): State<Brain>, Body(body): Body<NewBrain>) -> Answer<Created<BrainMember>> {
  Ok(created(brain.store.brain_add(&body).await?))
}

async fn brain_read(State(brain): State<Brain>, Key(id): Key<i64>) -> Answer<Json<BrainMember>> {
  Ok(Json(brain.store.brain(id).await?))
}

async fn brain_let_go(State(brain): State<Brain>, Key(id): Key<i64>) -> Answer<Json<BrainMember>> {
  Ok(Json(brain.store.brain_let_go(id).await?))
}

async fn account_removal(
  State(brain): State<Brain>,
  Key(account): Key<String>,
) -> Answer<Json<RemovalCounts>> {
  Ok(Json(RemovalCounts {
    counts: brain.store.brains_held(BrainKind::Agent, &account, None).await?,
  }))
}

async fn account_remove(State(brain): State<Brain>, Key(account): Key<String>) -> Answer<Json<Removed>> {
  Ok(Json(Removed {
    removed: brain.store.brains_let_go(BrainKind::Agent, &account, None).await?,
  }))
}

async fn org_unit_removal(
  State(brain): State<Brain>,
  Key(unit): Key<String>,
  Query(query): Query<OrgUnitQuery>,
) -> Answer<Json<RemovalCounts>> {
  Ok(Json(RemovalCounts {
    counts: brain.store.brains_held(BrainKind::Org, &query.company, Some(&unit)).await?,
  }))
}

async fn org_unit_remove(
  State(brain): State<Brain>,
  Key(unit): Key<String>,
  Query(query): Query<OrgUnitQuery>,
) -> Answer<Json<Removed>> {
  Ok(Json(Removed {
    removed: brain.store.brains_let_go(BrainKind::Org, &query.company, Some(&unit)).await?,
  }))
}

/// The most bytes a room's move takes, so a room of many messages is moved in one call.
const ROOM_MOVE_MOST: usize = 16 * 1024 * 1024;

async fn room_move(State(brain): State<Brain>, Body(body): Body<RoomMove>) -> Answer<Json<RoomMoved>> {
  Ok(Json(RoomMoved {
    moved: brain.store.room_move(&body).await?,
  }))
}

async fn person_join(
  State(brain): State<Brain>,
  Body(body): Body<PersonJoin>,
) -> Answer<Json<PersonJoined>> {
  Ok(Json(PersonJoined {
    joined: brain.store.person_join(&body).await?,
  }))
}

/// A holder's whole set stood in every agent's brain: 201 where the act wrote or closed anything, 200 where
/// every declared row already stood as declared.
// A unit that calls under a key stands for its own set alone: the holder it declares or withdraws is its own name.
fn holds_own(caller: &Caller, holder: &str) -> Answer<()> {
  match caller {
    Caller::Key(unit) if unit != holder => Err(ApiError::new(
      ErrorCode::Forbidden,
      "A key declares and withdraws the holder of its own unit alone.",
    )),
    _ => Ok(()),
  }
}

async fn declare(
  State(brain): State<Brain>,
  Extension(caller): Extension<Caller>,
  Body(body): Body<Declaration>,
) -> Answer<Response> {
  holds_own(&caller, &body.held_by)?;
  let declared = brain.store.declare(&body).await?;
  let changed = declared.written > 0 || declared.closed > 0;
  let status = if changed { StatusCode::CREATED } else { StatusCode::OK };
  Ok((status, Json(declared)).into_response())
}

async fn holders(
  State(brain): State<Brain>,
  Query(query): Query<HoldersQuery>,
) -> Answer<Json<Page<Holder>>> {
  Ok(Json(brain.store.holders(&query).await?))
}

async fn holder_removal(
  State(brain): State<Brain>,
  Key(holder): Key<String>,
) -> Answer<Json<WithdrawalCounts>> {
  Ok(Json(WithdrawalCounts {
    counts: brain.store.holder_held(&holder).await?,
  }))
}

async fn holder_withdraw(
  State(brain): State<Brain>,
  Extension(caller): Extension<Caller>,
  Key(holder): Key<String>,
) -> Answer<Json<Withdrawn>> {
  holds_own(&caller, &holder)?;
  Ok(Json(Withdrawn {
    closed: brain.store.holder_withdraw(&holder).await?,
  }))
}

async fn subjects(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<SubjectsQuery>,
) -> Answer<Json<Page<Subject>>> {
  Ok(Json(brain.store.subjects(id, &query).await?))
}

async fn subject_add(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<NewSubject>,
) -> Answer<Created<Subject>> {
  Ok(written(brain.store.subject_add(id, &body).await?))
}

async fn subject(State(brain): State<Brain>, Key((id, subject)): Key<(i64, i64)>) -> Answer<Json<Subject>> {
  Ok(Json(brain.store.subject(id, subject).await?))
}

async fn subject_change(
  State(brain): State<Brain>,
  Key((id, subject)): Key<(i64, i64)>,
  Body(body): Body<SubjectChange>,
) -> Answer<Json<Subject>> {
  Ok(Json(brain.store.subject_change(id, subject, &body).await?))
}

async fn layers(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<LayersQuery>,
) -> Answer<Json<Page<Layer>>> {
  Ok(Json(brain.store.layers(id, &query).await?))
}

async fn layer_add(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<NewLayer>,
) -> Answer<Created<Layer>> {
  Ok(written(brain.store.layer_add(id, &body).await?))
}

async fn layer(State(brain): State<Brain>, Key((id, layer)): Key<(i64, i64)>) -> Answer<Json<Layer>> {
  Ok(Json(brain.store.layer(id, layer).await?))
}

async fn layer_change(
  State(brain): State<Brain>,
  Key((id, layer)): Key<(i64, i64)>,
  Body(body): Body<LayerChange>,
) -> Answer<Json<Layer>> {
  Ok(Json(brain.store.layer_change(id, layer, &body).await?))
}

async fn memories(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<MemoriesQuery>,
) -> Answer<Json<Page<Memory>>> {
  Ok(Json(brain.store.memories(id, &query).await?))
}

async fn memory_add(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<NewMemory>,
) -> Answer<Created<Memory>> {
  Ok(created(brain.store.memory_add(id, &body).await?))
}

async fn memory(State(brain): State<Brain>, Key((id, memory)): Key<(i64, i64)>) -> Answer<Json<Memory>> {
  Ok(Json(brain.store.memory(id, memory).await?))
}

async fn node_add(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<NewNode>,
) -> Answer<Created<Memory>> {
  Ok(created(brain.store.node_add(id, &body).await?))
}

async fn phrasings(
  State(brain): State<Brain>,
  Key((id, node)): Key<(i64, i64)>,
) -> Answer<Json<Vec<String>>> {
  Ok(Json(brain.store.phrasings(id, node).await?))
}

async fn phrasing_add(
  State(brain): State<Brain>,
  Key((id, node)): Key<(i64, i64)>,
  Body(body): Body<Phrasing>,
) -> Answer<Json<Vec<String>>> {
  Ok(Json(brain.store.phrasing_add(id, node, &body).await?))
}

async fn phrasing_remove(
  State(brain): State<Brain>,
  Key((id, node)): Key<(i64, i64)>,
  Query(query): Query<PhrasingQuery>,
) -> Answer<Json<Vec<String>>> {
  Ok(Json(brain.store.phrasing_remove(id, node, &query).await?))
}

async fn node_link(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
  Body(body): Body<NodeLinking>,
) -> Answer<Json<Memory>> {
  Ok(Json(brain.store.node_link(id, memory, &body).await?))
}

async fn node_unlink(
  State(brain): State<Brain>,
  Key((id, memory, node)): Key<(i64, i64, i64)>,
  Query(query): Query<UnlinkQuery>,
) -> Answer<Json<Memory>> {
  Ok(Json(brain.store.node_unlink(id, memory, node, &query).await?))
}

async fn memory_version(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
  Body(body): Body<MemoryVersion>,
) -> Answer<Created<Memory>> {
  Ok(created(brain.store.memory_version(id, memory, &body).await?))
}

async fn memory_merge(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<MemoryMerge>,
) -> Answer<Created<Memory>> {
  Ok(created(brain.store.memory_merge(id, &body).await?))
}

async fn memory_move(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
  Body(body): Body<MemoryMove>,
) -> Answer<Json<Memory>> {
  Ok(Json(brain.store.memory_move(id, memory, &body).await?))
}

async fn memory_restore(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
  Body(body): Body<Restoration>,
) -> Answer<Created<Memory>> {
  Ok(created(brain.store.memory_restore(id, memory, &body).await?))
}

async fn lineage(
  State(brain): State<Brain>,
  Key((id, lineage)): Key<(i64, i64)>,
) -> Answer<Json<Vec<Memory>>> {
  Ok(Json(brain.store.lineage(id, lineage).await?))
}

async fn hits(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<Hits>,
) -> Answer<Created<Recorded>> {
  let recorded_count = brain.store.hits_record(id, &body).await?;
  Ok(created(Recorded { recorded_count }))
}

async fn memory_fix(
  State(brain): State<Brain>,
  Key((id, memory)): Key<(i64, i64)>,
  Body(body): Body<MemoryFix>,
) -> Answer<Json<Memory>> {
  Ok(Json(brain.store.memory_fix(id, memory, &body).await?))
}

// A fix is what keeps a writer's tool off a row, so no token or key a tool calls with lifts it: a key that
// reaches here holds what `callers::asked` asks of this route, which is the console's own.
async fn memory_unfix(
  State(brain): State<Brain>,
  Extension(caller): Extension<Caller>,
  Key((id, memory)): Key<(i64, i64)>,
) -> Answer<Json<Memory>> {
  if caller == Caller::Service {
    return Err(ApiError::new(
      ErrorCode::Forbidden,
      "A person at the console alone lifts a memory's fix.",
    ));
  }
  Ok(Json(brain.store.memory_unfix(id, memory).await?))
}

async fn confirmations(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<Confirmations>,
) -> Answer<Created<Recorded>> {
  let recorded_count = brain.store.confirmations_record(id, &body).await?;
  Ok(created(Recorded { recorded_count }))
}

async fn types(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<TypesQuery>,
) -> Answer<Json<Page<TypeCount>>> {
  Ok(Json(brain.store.types(id, &query).await?))
}

async fn tallies(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<TalliesQuery>,
) -> Answer<Json<Vec<Tally>>> {
  Ok(Json(brain.store.tallies(id, &query).await?))
}

async fn recall(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<RecallAsk>,
) -> Answer<Json<Recall>> {
  Ok(Json(brain.store.recall(id, &body).await?))
}

async fn fold(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<Fold>,
) -> Answer<Json<Folded>> {
  let cleared_count = brain.store.fold(id, &body).await?;
  Ok(Json(Folded { cleared_count }))
}

async fn learn(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<Learning>,
) -> Answer<Created<Learned>> {
  Ok(created(brain.store.learn(id, &body).await?))
}

async fn similar(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<SimilarAsk>,
) -> Answer<Json<Similar>> {
  Ok(Json(brain.store.similar(id, &body).await?))
}

async fn shared_memories(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<MemoriesQuery>,
  Query(room): Query<SharedRoomQuery>,
) -> Answer<Json<Page<Memory>>> {
  Ok(Json(brain.store.shared_memories(id, &query, room.room.as_deref()).await?))
}

async fn shared_recall(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<SharedRecallAsk>,
) -> Answer<Json<Recall>> {
  Ok(Json(brain.store.shared_recall(id, body.reader_brain_id, &body.ask).await?))
}

async fn shared_similar(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<SharedSimilarAsk>,
) -> Answer<Json<Vec<Memory>>> {
  Ok(Json(brain.store.shared_similar(id, &body.ask, body.room.as_deref()).await?))
}

async fn unconsolidated(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<UnconsolidatedQuery>,
) -> Answer<Json<Vec<UnconsolidatedEpisode>>> {
  Ok(Json(brain.store.unconsolidated(id, query.limit).await?))
}

async fn consolidation(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<ConsolidationQuery>,
) -> Answer<Json<ConsolidationState>> {
  Ok(Json(brain.store.consolidation(id, query.since).await?))
}

async fn duplicates(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<DuplicatesQuery>,
) -> Answer<Json<Vec<DuplicateCandidate>>> {
  Ok(Json(brain.store.duplicates(id, query.limit).await?))
}

async fn duplicates_apart(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<PairsApart>,
) -> Answer<Json<Recorded>> {
  let recorded_count = brain.store.judge_apart(id, &body.pairs).await?;
  Ok(Json(Recorded { recorded_count }))
}

async fn tend(State(brain): State<Brain>, Key(id): Key<i64>) -> Answer<Json<Tending>> {
  Ok(Json(crate::tending::start(&brain.store, id).await?))
}

async fn tending(State(brain): State<Brain>, Key(id): Key<i64>) -> Answer<Json<Tending>> {
  Ok(Json(crate::tending::state(&brain.store, id).await?))
}

async fn misses(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<MissesQuery>,
) -> Answer<Json<Page<SearchMiss>>> {
  Ok(Json(brain.store.misses(id, &query).await?))
}

async fn consolidated(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Body(body): Body<Consolidated>,
) -> Answer<Json<Recorded>> {
  let recorded_count = brain.store.consolidated(id, &body.episode_ids).await?;
  Ok(Json(Recorded { recorded_count }))
}

async fn persona(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<PersonaQuery>,
) -> Answer<Response> {
  let text = brain.store.persona(id, &layer_names(query.layers.as_deref())).await?;
  Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response())
}

async fn sheet(
  State(brain): State<Brain>,
  Key((id, subject_id)): Key<(i64, i64)>,
  Query(query): Query<SheetQuery>,
) -> Answer<Response> {
  let text = brain.store.sheet(id, subject_id, query.room_id, query.limit).await?;
  Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response())
}

/// The layer names a comma-separated query names, trimmed, the empty ones left out.
fn layer_names(query: Option<&str>) -> Vec<String> {
  query
    .unwrap_or_default()
    .split(',')
    .map(str::trim)
    .filter(|name| !name.is_empty())
    .map(str::to_owned)
    .collect()
}

async fn export(
  State(brain): State<Brain>,
  Key(id): Key<i64>,
  Query(query): Query<ExportQuery>,
) -> Answer<Response> {
  let bytes = brain.store.export(id, &layer_names(query.layers.as_deref())).await?;
  Ok(([(header::CONTENT_TYPE, "application/vnd.sqlite3")], bytes).into_response())
}

async fn inject(State(brain): State<Brain>, Key(id): Key<i64>, body: Bytes) -> Answer<Created<Injected>> {
  Ok(created(brain.store.inject(id, body.to_vec()).await?))
}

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

/// The brain routes.
pub fn routes() -> Router<Brain> {
  Router::new()
    .route("/brains", get(brains).post(brain_add))
    .route("/org-topics", get(org_topics))
    .route("/brains/{brainId}", get(brain_read).delete(brain_let_go))
    .route("/accounts/{accountKey}/removal", get(account_removal))
    .route("/accounts/{accountKey}", delete(account_remove))
    .route("/org-units/{unitKey}/removal", get(org_unit_removal))
    .route("/org-units/{unitKey}", delete(org_unit_remove))
    .route("/room-moves", post(room_move).layer(DefaultBodyLimit::max(ROOM_MOVE_MOST)))
    .route("/person-joins", post(person_join))
    .route("/declarations", get(holders).post(declare))
    .route("/holders/{holderKey}/removal", get(holder_removal))
    .route("/holders/{holderKey}", delete(holder_withdraw))
    .route("/brains/{brainId}/subjects", get(subjects).post(subject_add))
    .route("/brains/{brainId}/subjects/{subjectId}", get(subject).patch(subject_change))
    .route("/brains/{brainId}/subjects/{subjectId}/sheet", get(sheet))
    .route("/brains/{brainId}/layers", get(layers).post(layer_add))
    .route("/brains/{brainId}/layers/{layerId}", get(layer).patch(layer_change))
    .route("/brains/{brainId}/memories", get(memories).post(memory_add))
    .route("/brains/{brainId}/memories/{memoryId}", get(memory).patch(memory_move))
    .route("/brains/{brainId}/memories/{memoryId}/versions", post(memory_version))
    .route("/brains/{brainId}/memories/{memoryId}/restorations", post(memory_restore))
    .route("/brains/{brainId}/memories/{memoryId}/fixed", put(memory_fix).delete(memory_unfix))
    .route("/brains/{brainId}/schedules", get(schedules))
    .route("/brains/{brainId}/memories/{memoryId}/schedule", get(schedule).patch(schedule_change))
    .route("/schedule-previews", post(schedule_preview))
    .route("/holidays/{country}/{year}", put(holidays_put))
    .route("/brains/{brainId}/merges", post(memory_merge))
    .route("/brains/{brainId}/nodes", post(node_add))
    .route(
      "/brains/{brainId}/nodes/{nodeId}/phrasings",
      get(phrasings).post(phrasing_add).delete(phrasing_remove),
    )
    .route("/brains/{brainId}/memories/{memoryId}/nodes", post(node_link))
    .route("/brains/{brainId}/memories/{memoryId}/nodes/{nodeId}", delete(node_unlink))
    .route("/brains/{brainId}/lineages/{lineageId}", get(lineage))
    .route("/brains/{brainId}/hits", post(hits))
    .route("/brains/{brainId}/confirmations", post(confirmations))
    .route("/brains/{brainId}/types", get(types))
    .route("/brains/{brainId}/tallies", get(tallies))
    .route("/brains/{brainId}/recall", post(recall))
    .route("/brains/{brainId}/folds", post(fold))
    .route("/brains/{brainId}/learnings", post(learn))
    .route("/brains/{brainId}/similar", post(similar))
    .route("/brains/{brainId}/shared/memories", get(shared_memories))
    .route("/brains/{brainId}/shared/recall", post(shared_recall))
    .route("/brains/{brainId}/shared/similar", post(shared_similar))
    .route("/brains/{brainId}/unconsolidated", get(unconsolidated))
    .route("/brains/{brainId}/consolidation", get(consolidation))
    .route("/brains/{brainId}/consolidated", post(consolidated))
    .route("/brains/{brainId}/duplicates", get(duplicates))
    .route("/brains/{brainId}/duplicates/apart", post(duplicates_apart))
    .route("/brains/{brainId}/tending", get(tending).post(tend))
    .route("/brains/{brainId}/misses", get(misses))
    .route("/brains/{brainId}/persona", get(persona))
    .route("/brains/{brainId}/export", get(export))
    .route("/brains/{brainId}/injections", post(inject))
}
