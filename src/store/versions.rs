//! A brain's memories, each row one version (docs/design.md, 「Memories」, 「Versions」, 「Writing」 and
//! 「Use」): listed, written, superseded and moved.

use std::collections::BTreeMap;

use bmo_brain_client::{
  Labels, MemoriesQuery, Memory, MemoryFix, MemoryMerge, MemoryMove, MemoryStatus, MemoryVersion,
  NewMemory, NodeLink, Page, Restoration, Schedule, SubjectKey, SubjectRef,
};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};

use super::brains::{brain_of, event_scope, given};
use super::conflicts::{ORDER_TYPES, reopen, reopen_as};
use super::filter::{Filter, order, push_page};
use super::layers::layer_of;
use super::misses::Asked;
use super::nodes::{
  Link, hold_brain, inherit, link, links_by_row, node_text, not_always, succeed, unlinked,
};
use super::orgs::{
  About, Given, Marks, PROPOSAL, about_row, heads_only, judged, people_among, person_rule, proposes,
};
use super::rows::{NewRow, insert_row, keyed_row, link_subjects, subject_ids_of};
use super::schedules::{hand_on_schedule, refresh_schedule};
use super::sheets::{SHEET, written_type};
use super::subjects::{subject_found_or_made, subjects_of};
use super::vectors::{Asking, Query, fuse};
use super::{Fault, Held, Store, TEXT_MOST, limit, now, publish, rows_of, text};

pub(crate) const MEMORY_COLUMNS: &str = "id, brain_id, key, type, text, layer_id, position, status, lineage_id, \
  superseded_by, superseded_at, valid_from, valid_to, recall_condition, release_condition, importance, hits, \
  hit_times, last_hit_at, last_confirmed_at, consolidated_at, actor_name, reason, labels, locked, internal_only, \
  shared, held_by, fixed, node, schedule, pending_by, created_at";

#[derive(FromRow, Clone)]
pub(crate) struct MemoryRow {
  pub id: i64,
  pub brain_id: i64,
  pub key: Option<String>,
  #[sqlx(rename = "type")]
  pub kind: String,
  pub text: String,
  pub layer_id: Option<i64>,
  pub position: i64,
  pub status: String,
  pub lineage_id: i64,
  pub superseded_by: Option<i64>,
  pub superseded_at: Option<i64>,
  pub valid_from: i64,
  pub valid_to: Option<i64>,
  pub recall_condition: Option<String>,
  pub release_condition: Option<String>,
  pub importance: i16,
  pub hits: i64,
  pub hit_times: Vec<i64>,
  pub last_hit_at: Option<i64>,
  pub last_confirmed_at: Option<i64>,
  pub consolidated_at: Option<i64>,
  pub actor_name: String,
  pub reason: Option<String>,
  pub labels: Json<Labels>,
  pub locked: bool,
  pub internal_only: bool,
  pub shared: bool,
  pub held_by: Option<String>,
  pub fixed: bool,
  pub node: bool,
  pub schedule: Option<Json<Schedule>>,
  pub pending_by: Option<String>,
  pub created_at: i64,
}

impl MemoryRow {
  pub(crate) fn status(&self) -> Held<MemoryStatus> {
    MemoryStatus::named(&self.status)
      .ok_or_else(|| Fault::Failed(format!("Row {} holds no known status: {}.", self.id, self.status)))
  }

  /// Whether the row is an order held back, waiting for a person's approval; a proposal is not.
  pub(super) fn held_back(&self) -> bool {
    self.status == MemoryStatus::Pending.name() && self.pending_by.is_some()
  }

  /// Why the row was held back while it was live; none for a row that was not.
  pub(super) fn hold_reason(&self) -> Option<&str> {
    self.pending_by.as_ref().and(self.reason.as_deref())
  }

  pub(crate) fn member(
    self,
    subjects: Vec<SubjectRef>,
    supersedes: Vec<i64>,
    nodes: Vec<NodeLink>,
  ) -> Held<Memory> {
    let status = self.status()?;
    Ok(Memory {
      id: self.id,
      brain_id: self.brain_id,
      key: self.key,
      kind: self.kind,
      text: self.text,
      layer_id: self.layer_id,
      position: self.position,
      subjects,
      status,
      lineage_id: self.lineage_id,
      superseded_by: self.superseded_by,
      supersedes,
      superseded_at: self.superseded_at,
      valid_from: self.valid_from,
      valid_to: self.valid_to,
      recall_condition: self.recall_condition,
      release_condition: self.release_condition,
      importance: i64::from(self.importance),
      use_count: self.hits,
      last_used_at: self.last_hit_at,
      last_confirmed_at: self.last_confirmed_at,
      consolidated_at: self.consolidated_at,
      actor_name: self.actor_name,
      reason: self.reason,
      pending_by: self.pending_by,
      labels: self.labels.0,
      locked: self.locked,
      internal_only: self.internal_only,
      shared: self.shared,
      held_by: self.held_by,
      fixed: self.fixed,
      node: self.node,
      nodes,
      schedule: self.schedule.map(|schedule| schedule.0),
      reading: None,
      created_at: self.created_at,
    })
  }
}

#[derive(FromRow)]
struct LinkRow {
  memory_id: i64,
  id: i64,
  #[sqlx(rename = "type")]
  kind: String,
  key: String,
}

/// The subjects of each of these rows, by row id.
pub(crate) async fn subjects_by_row(
  conn: &mut PgConnection,
  ids: &[i64],
) -> Held<BTreeMap<i64, Vec<SubjectRef>>> {
  let links: Vec<LinkRow> = sqlx::query_as(
    "SELECT ms.memory_id, s.id, s.type, s.key FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
     WHERE ms.memory_id = ANY($1) ORDER BY ms.memory_id, s.id",
  )
  .bind(ids)
  .fetch_all(&mut *conn)
  .await?;
  let mut by_row: BTreeMap<i64, Vec<SubjectRef>> = BTreeMap::new();
  for link in links {
    by_row.entry(link.memory_id).or_default().push(SubjectRef {
      id: link.id,
      kind: link.kind,
      key: link.key,
    });
  }
  Ok(by_row)
}

impl Store {
  /// These rows of the database as the members they are.
  pub(super) async fn members_of(&self, conn: &mut PgConnection, ids: &[i64]) -> Held<Vec<Memory>> {
    if ids.is_empty() {
      return Ok(Vec::new());
    }
    let rows = rows_of(conn, ids).await?;
    self.members(conn, rows).await
  }

  /// Rows as members, each with its subjects and the rows it replaced.
  pub(crate) async fn members(&self, conn: &mut PgConnection, rows: Vec<MemoryRow>) -> Held<Vec<Memory>> {
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let mut subjects = subjects_by_row(conn, &ids).await?;
    let replaced: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT superseded_by, id FROM memories WHERE superseded_by = ANY($1) ORDER BY superseded_by, id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut supersedes: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for (by, id) in replaced {
      supersedes.entry(by).or_default().push(id);
    }
    let mut nodes = links_by_row(conn, &ids).await?;
    rows
      .into_iter()
      .map(|row| {
        let mine = subjects.remove(&row.id).unwrap_or_default();
        let replaced = supersedes.remove(&row.id).unwrap_or_default();
        let tied = nodes.remove(&row.id).unwrap_or_default();
        row.member(mine, replaced, tied)
      })
      .collect()
  }

  pub(crate) async fn row_of(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    id: i64,
    for_update: bool,
  ) -> Held<MemoryRow> {
    let lock = if for_update { " FOR UPDATE" } else { "" };
    sqlx::query_as(&format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND id = $2{lock}"))
      .bind(brain_id)
      .bind(id)
      .fetch_optional(&mut *conn)
      .await?
      .ok_or_else(|| Fault::NotFound(format!("Brain {brain_id} has no memory {id}.")))
  }

  pub(crate) async fn member_of(&self, conn: &mut PgConnection, brain_id: i64, id: i64) -> Held<Memory> {
    let row = self.row_of(conn, brain_id, id, false).await?;
    Ok(self.members(conn, vec![row]).await?.remove(0))
  }

  /// A page of a brain's memories, under the filters and in the order the query names. A read by key,
  /// subject, type or words records a use of each live row it answers, unless the query says not to.
  pub async fn memories(&self, brain_id: i64, query: &MemoriesQuery) -> Held<Page<Memory>> {
    self.memories_in(brain_id, query, Filter::of(query)?).await
  }

  /// A page of the rows this brain shares in `room`, under the query's filters, recording nothing.
  pub async fn shared_memories(
    &self,
    brain_id: i64,
    query: &MemoriesQuery,
    room: Option<&str>,
  ) -> Held<Page<Memory>> {
    if query.as_of.is_some() {
      return Err(Fault::BadRequest("A shared reading takes no asOf.".to_owned()));
    }
    let query = MemoriesQuery {
      record: Some(false),
      ..query.clone()
    };
    let mut filter = Filter::of(&query)?;
    filter.sharing = Some(room.unwrap_or("").to_owned());
    let mut page = self.memories_in(brain_id, &query, filter).await?;
    // A node's words may come from a row that is not shared.
    // Nor is a promise, which names a room and a person.
    for memory in &mut page.items {
      memory.nodes.clear();
      memory.schedule = None;
    }
    Ok(page)
  }

  async fn memories_in(&self, brain_id: i64, query: &MemoriesQuery, filter: Filter) -> Held<Page<Memory>> {
    let limit = limit(query.limit)?;
    let (field, descending) = order(query.order.as_deref())?;
    // A first page by words with no past moment is also searched by meaning: its words embedded before anything
    // of the brain is held.
    let by_meaning = match &query.q {
      Some(words) if query.after.is_none() && query.as_of.is_none() => {
        self.query_vector(words, Asking::Search).await
      }
      _ => None,
    };
    let mut conn = self.begin().await?;
    brain_of(&mut conn, brain_id).await?;
    let mut sql =
      QueryBuilder::<Postgres>::new(format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = "));
    sql.push_bind(brain_id);
    filter.push(&mut sql);
    push_page(&mut sql, brain_id, (field, descending), query.after);
    sql.push(" LIMIT ").push_bind(limit + 1);
    let mut rows: Vec<MemoryRow> = sql.build_query_as().fetch_all(&mut *conn).await?;
    let most = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut more = rows.len() > most;
    rows.truncate(most);
    if let Some(meaning) = &by_meaning {
      (rows, more) = self.with_meaning(&mut conn, brain_id, meaning, &filter, rows, more, most).await?;
    }
    if query.record.unwrap_or(true) && filter.is_explicit() {
      let live: Vec<i64> = rows
        .iter()
        .filter(|row| row.status().is_ok_and(MemoryStatus::is_live))
        .map(|row| row.id)
        .collect();
      if !live.is_empty() {
        let at = now();
        self.hit(&mut conn, brain_id, &live, None, at).await?;
        // The page answers the rows as the read left them, in the order it read them.
        let used: Vec<MemoryRow> = sqlx::query_as(&format!(
          "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND id = ANY($2)"
        ))
        .bind(brain_id)
        .bind(&live)
        .fetch_all(&mut *conn)
        .await?;
        let mut by_id: BTreeMap<i64, MemoryRow> = used.into_iter().map(|row| (row.id, row)).collect();
        for row in rows.iter_mut() {
          if let Some(used) = by_id.remove(&row.id) {
            *row = used;
          }
        }
      }
    }
    let members = self.members(&mut conn, rows).await?;
    // A first page by words that records uses is an ask by words: counted, and kept as a miss where it found
    // nothing.
    if let Some(words) = &query.q
      && query.after.is_none()
      && query.record.unwrap_or(true)
    {
      self.count_ask(&mut conn, brain_id, Asked::Memories, words, !members.is_empty()).await?;
    }
    self.commit(conn).await?;
    Ok(Page {
      items: members,
      more,
    })
  }

  /// The rows nearest the words in meaning that pass every other filter, fused with a page of word matches by
  /// Reciprocal Rank Fusion, the page cut at its limit, and whether more stand.
  #[allow(clippy::too_many_arguments)]
  async fn with_meaning(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    meaning: &Query,
    filter: &Filter,
    rows: Vec<MemoryRow>,
    more: bool,
    most: usize,
  ) -> Held<(Vec<MemoryRow>, bool)> {
    let kept = usize::try_from(self.rules.vector_candidates.max(0)).unwrap_or(0);
    let near = self.nearest_live(conn, brain_id, std::slice::from_ref(&meaning.unit), kept).await?;
    let ids: Vec<i64> = near.iter().map(|(id, _)| *id).collect();
    let mut others = filter.clone();
    others.words = None;
    let mut sql =
      QueryBuilder::<Postgres>::new(format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = "));
    sql.push_bind(brain_id).push(" AND id = ANY(").push_bind(ids).push(")");
    others.push(&mut sql);
    let found: Vec<MemoryRow> = sql.build_query_as().fetch_all(&mut *conn).await?;
    let mut found: BTreeMap<i64, MemoryRow> = found.into_iter().map(|row| (row.id, row)).collect();
    // The word matches stand in the list's own order, each its own rank.
    let word_list: Vec<(i64, f64)> =
      rows.iter().enumerate().map(|(place, row)| (row.id, -(place as f64))).collect();
    let mut vector_list: Vec<(i64, f64)> = Vec::new();
    for (id, cosine) in &near {
      if vector_list.len() >= kept {
        break;
      }
      if found.contains_key(id) {
        vector_list.push((*id, *cosine));
      }
    }
    let fused = fuse(&[&word_list, &vector_list], self.rules.rrf_k);
    let mut union: Vec<MemoryRow> = rows;
    for (id, _) in &vector_list {
      if !word_list.iter().any(|(word, _)| word == id)
        && let Some(row) = found.remove(id)
      {
        union.push(row);
      }
    }
    union.sort_by(|a, b| {
      let (x, y) = (fused.get(&a.id).copied().unwrap_or(0.0), fused.get(&b.id).copied().unwrap_or(0.0));
      y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal).then(a.id.cmp(&b.id))
    });
    let more = more || union.len() > most;
    union.truncate(most);
    Ok((union, more))
  }

  /// One memory.
  pub async fn memory(&self, brain_id: i64, id: i64) -> Held<Memory> {
    self.member_of(&mut *self.connection().await?, brain_id, id).await
  }

  /// Every version of a lineage, oldest first.
  pub async fn lineage(&self, brain_id: i64, lineage_id: i64) -> Held<Vec<Memory>> {
    let mut conn = self.connection().await?;
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND lineage_id = $2 ORDER BY id"
    ))
    .bind(brain_id)
    .bind(lineage_id)
    .fetch_all(&mut *conn)
    .await?;
    if rows.is_empty() {
      return Err(Fault::NotFound(format!("Brain {brain_id} has no lineage {lineage_id}.")));
    }
    self.members(&mut conn, rows).await
  }

  /// A memory written as a first version.
  pub async fn memory_add(&self, brain_id: i64, body: &NewMemory) -> Held<Memory> {
    let mut tx = self.begin().await?;
    if body.schedule.is_some() {
      hold_brain(&mut tx, brain_id).await?;
    }
    let memory = self.add_in(&mut tx, brain_id, body, now()).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A memory written as a first version, within a transaction.
  pub(crate) async fn add_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    body: &NewMemory,
    at: i64,
  ) -> Held<Memory> {
    self.write_in(tx, brain_id, body, at, None, None, &[]).await
  }

  /// A memory written as a first version, or, behind the live row named or the live row holding its key where
  /// it began earlier than that row, written already superseded by it (docs/design.md, 「Versions」). Only a
  /// declaration writes a row `held_by` (「What a holder leaves」); every other writer gives nothing there.
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn write_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    body: &NewMemory,
    at: i64,
    behind: Option<i64>,
    held_by: Option<&str>,
    links: &[Link],
  ) -> Held<Memory> {
    written_type(&body.kind)?;
    text("text", &body.text, TEXT_MOST)?;
    conditions(body.recall_condition.as_deref(), body.release_condition.as_deref())?;
    given("actorName", &body.actor_name)?;
    if let Some(key) = &body.key {
      super::key("key", key)?;
    }
    let importance = importance(body.importance)?;
    let status = body.status.unwrap_or(MemoryStatus::Active);
    if !status.is_live() {
      return Err(Fault::BadRequest(format!(
        "status is {}; a first version is active or pending.",
        status.name()
      )));
    }
    let brain = brain_of(&mut *tx, brain_id).await?;
    let marks = Marks::set(
      &brain,
      Given {
        locked: body.locked,
        internal_only: body.internal_only,
        shared: body.shared,
      },
      Marks::FIRST,
    )?;
    if let Some(layer) = body.layer_id {
      layer_of(&mut *tx, brain_id, layer).await?;
    }
    let valid_from = body.valid_from.unwrap_or(at);
    let mut behind = behind;
    if let Some(key) = &body.key {
      let holder = keyed_row(&mut *tx, brain_id, key, false).await?.map(|row| (row.id, row.valid_from));
      match holder {
        Some((id, _)) if behind == Some(id) => {}
        Some((id, since)) if behind.is_none() && valid_from < since => behind = Some(id),
        Some((id, _)) => {
          return Err(Fault::Conflict(format!(
            "Memory {id} holds the key {key:?}; write a version of it instead."
          )));
        }
        None => {}
      }
    }
    // The live row a row written behind takes its place behind: its lineage and the moment it began.
    let live: Option<(i64, i64, i64)> = match behind {
      Some(id) => Some(
        sqlx::query_as(
          "SELECT id, lineage_id, valid_from FROM memories WHERE brain_id = $1 AND id = $2 \
           AND status IN ('active', 'pending')",
        )
        .bind(brain_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
          Fault::Conflict(format!("Memory {id} is not live; nothing is written behind it."))
        })?,
      ),
      None => None,
    };
    let schedule = match &body.schedule {
      Some(_) if live.is_some() => {
        return Err(Fault::Conflict("A row written behind the live one makes no promise.".to_owned()));
      }
      Some(schedule) => Some(self.settled(&mut *tx, &brain, schedule, None, at).await?),
      None => None,
    };
    let status = if live.is_some() { MemoryStatus::Superseded } else { status };
    let subject_ids = resolve_subjects(&mut *tx, brain_id, &body.subject_ids, &body.subjects, at).await?;
    let about = About {
      people: people_among(&mut *tx, &subject_ids).await?,
      shared: marks.shared,
    };
    person_rule(&brain, &about)?;
    let fixed = body.fixed.unwrap_or(false);
    if fixed {
      heads_only(&brain, judged(body.standing, &[&about]), "fix")?;
    }
    // A member's word in an org brain is a proposal, whatever type it names (docs/design.md, 「Org brains」).
    let kind = if proposes(&brain, judged(body.standing, &[&about])) {
      PROPOSAL
    } else {
      body.kind.as_str()
    };
    let position = match body.position {
      Some(position) => position,
      None => next_position(&mut *tx, brain_id, body.layer_id).await?,
    };
    let id = insert_row(
      &mut *tx,
      NewRow {
        brain_id,
        key: body.key.as_deref(),
        kind,
        text: &body.text,
        layer_id: body.layer_id,
        position,
        status: status.name(),
        lineage_id: live.map(|(_, lineage, _)| lineage),
        valid_from,
        recall_condition: body.recall_condition.as_deref(),
        release_condition: body.release_condition.as_deref(),
        importance,
        actor_name: &body.actor_name,
        labels: Some(&body.labels),
        created_at: at,
        marks,
        held_by,
        fixed,
        schedule: schedule.as_ref(),
        ..Default::default()
      },
    )
    .await?;
    if let Some((live_id, _, since)) = live {
      sqlx::query(
        "UPDATE memories SET superseded_by = $2, valid_to = $3, superseded_at = $4, reason = $5 WHERE id = $1",
      )
      .bind(id)
      .bind(live_id)
      .bind(since)
      .bind(at)
      .bind(EARLIER_THAN_LIVE)
      .execute(&mut *tx)
      .await?;
    }
    link_subjects(&mut *tx, id, &subject_ids).await?;
    link(&mut *tx, id, links).await?;
    let mut memory = self.member_of(&mut *tx, brain_id, id).await?;
    if memory.schedule.is_some() {
      refresh_schedule(&mut *tx, brain_id, memory.lineage_id, at).await?;
    }
    publish(&mut *tx, "memory.written", Some(&event_scope(brain_id)), &memory).await?;
    self.read_back(&mut *tx, &mut memory).await?;
    Ok(memory)
  }

  /// A new version of a memory, superseding the version named.
  pub async fn memory_version(&self, brain_id: i64, id: i64, body: &MemoryVersion) -> Held<Memory> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let memory = self.version_in(&mut tx, brain_id, id, body, now(), false, &[], &[]).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A new version written over the version named, within a transaction; `fixed` where the version itself is
  /// written fixed, which no version takes from the row before it.
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn version_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    id: i64,
    body: &MemoryVersion,
    at: i64,
    fixed: bool,
    added: &[Link],
    dropped: &[String],
  ) -> Held<Memory> {
    given("actorName", &body.actor_name)?;
    if let Some(words) = &body.text {
      text("text", words, TEXT_MOST)?;
    }
    if let Some(Some(words)) = &body.recall_condition {
      text("recallCondition", words, super::CONDITION_MOST)?;
    }
    if let Some(Some(words)) = &body.release_condition {
      text("releaseCondition", words, super::CONDITION_MOST)?;
    }
    if let Some(kind) = &body.kind {
      written_type(kind)?;
    }
    let importance = body.importance.map(Some).map(importance).transpose()?;
    let brain = brain_of(&mut *tx, brain_id).await?;
    let old = self.row_of(&mut *tx, brain_id, id, true).await?;
    let status = old.status()?;
    if !status.is_live() {
      return Err(Fault::Conflict(format!(
        "Memory {id} is {}; a version is written over a live one.",
        status.name()
      )));
    }
    super::held::held(&old, "version")?;
    super::held::fixed(&old, "version")?;
    not_always(&old)?;
    if old.held_back() {
      if body.kind.as_ref().is_some_and(|kind| !ORDER_TYPES.contains(&kind.as_str())) {
        return Err(Fault::Conflict(format!(
          "Memory {id} is held back; its version stays a {}.",
          ORDER_TYPES.join(" or a ")
        )));
      }
      if fixed {
        return Err(held_back_unfixed(id));
      }
    }
    if old.node {
      if body.kind.as_ref().is_some_and(|kind| *kind != old.kind) {
        return Err(Fault::Conflict(format!("Node {id} keeps its type.")));
      }
      if let Some(words) = &body.text {
        node_text("text", words)?;
      }
    }
    let marks = Marks::set(
      &brain,
      Given {
        locked: body.locked,
        internal_only: body.internal_only,
        shared: body.shared,
      },
      Marks::of(&old),
    )?;
    if body.kind.is_none() {
      written_type(&old.kind)?;
    }
    let layer_id = match body.layer_id {
      Some(layer) => layer,
      None => old.layer_id,
    };
    if let Some(layer) = layer_id {
      layer_of(&mut *tx, brain_id, layer).await?;
    }
    let position = match body.position {
      Some(position) => position,
      None if layer_id != old.layer_id => next_position(&mut *tx, brain_id, layer_id).await?,
      None => old.position,
    };
    let subject_ids = match (&body.subject_ids, &body.subjects) {
      (None, None) => subject_ids_of(&mut *tx, &[id]).await?,
      (ids, keys) => {
        resolve_subjects(
          &mut *tx,
          brain_id,
          ids.as_deref().unwrap_or(&[]),
          keys.as_deref().unwrap_or(&[]),
          at,
        )
        .await?
      }
    };
    let was = about_row(&mut *tx, &old).await?;
    let about = About {
      people: people_among(&mut *tx, &subject_ids).await?,
      shared: marks.shared,
    };
    heads_only(&brain, judged(body.standing, &[&was, &about]), "version")?;
    person_rule(&brain, &about)?;
    let valid_from = body.valid_from.unwrap_or(at);
    let recall_condition = body.recall_condition.clone().unwrap_or_else(|| old.recall_condition.clone());
    let release_condition = body.release_condition.clone().unwrap_or_else(|| old.release_condition.clone());
    let schedule = match &body.schedule {
      None => old.schedule.as_ref().map(|schedule| schedule.0.clone()),
      Some(None) => None,
      Some(Some(_)) if old.node => {
        return Err(Fault::Conflict(format!("Node {id} makes no promise.")));
      }
      Some(Some(schedule)) => {
        Some(self.settled(&mut *tx, &brain, schedule, Some(old.lineage_id), at).await?)
      }
    };
    sqlx::query("UPDATE memories SET status = 'superseded', valid_to = $2 WHERE id = $1")
      .bind(id)
      .bind(valid_from)
      .execute(&mut *tx)
      .await?;
    let new_id = insert_row(
      &mut *tx,
      NewRow {
        brain_id,
        key: old.key.as_deref(),
        kind: body.kind.as_ref().unwrap_or(&old.kind),
        text: body.text.as_ref().unwrap_or(&old.text),
        layer_id,
        position,
        status: status.name(),
        lineage_id: Some(old.lineage_id),
        valid_from,
        recall_condition: recall_condition.as_deref(),
        release_condition: release_condition.as_deref(),
        importance: importance.unwrap_or(old.importance),
        hits: old.hits,
        hit_times: &old.hit_times,
        last_hit_at: old.last_hit_at,
        last_confirmed_at: old.last_confirmed_at,
        actor_name: &body.actor_name,
        labels: Some(body.labels.as_ref().unwrap_or(&old.labels.0)),
        created_at: at,
        marks,
        fixed,
        node: old.node,
        schedule: schedule.as_ref(),
        reason: old.hold_reason(),
        pending_by: old.pending_by.as_deref(),
        ..Default::default()
      },
    )
    .await?;
    sqlx::query("UPDATE memories SET superseded_by = $2, superseded_at = $3 WHERE id = $1")
      .bind(id)
      .bind(new_id)
      .bind(at)
      .execute(&mut *tx)
      .await?;
    link_subjects(&mut *tx, new_id, &subject_ids).await?;
    reopen_as(&mut *tx, &[id], new_id).await?;
    if old.node {
      succeed(&mut *tx, &[id], new_id).await?;
    } else {
      link(&mut *tx, new_id, added).await?;
      inherit(&mut *tx, &[id], new_id, dropped).await?;
    }
    // A row whose schedule was just cleared, or that leans on nothing, still moves the promises near it.
    refresh_schedule(&mut *tx, brain_id, old.lineage_id, at).await?;
    let superseded = self.member_of(&mut *tx, brain_id, id).await?;
    publish(&mut *tx, "memory.moved", Some(&event_scope(brain_id)), &superseded).await?;
    let mut memory = self.member_of(&mut *tx, brain_id, new_id).await?;
    publish(&mut *tx, "memory.written", Some(&event_scope(brain_id)), &memory).await?;
    self.read_back(&mut *tx, &mut memory).await?;
    Ok(memory)
  }

  /// One row written over several, each merged row superseded by it.
  pub async fn memory_merge(&self, brain_id: i64, body: &MemoryMerge) -> Held<Memory> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let memory = self.merge_in(&mut tx, brain_id, body, now()).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A merge of active rows within a transaction: the new row starts a lineage and keeps the most the merged rows had
  /// earned; each merged row becomes superseded, pointing at it.
  pub(crate) async fn merge_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    body: &MemoryMerge,
    at: i64,
  ) -> Held<Memory> {
    written_type(&body.kind)?;
    text("text", &body.text, TEXT_MOST)?;
    given("actorName", &body.actor_name)?;
    if let Some(key) = &body.key {
      super::key("key", key)?;
    }
    let mut ids = body.memory_ids.clone();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() < 2 {
      return Err(Fault::BadRequest("memoryIds names fewer than two memories.".to_owned()));
    }
    let brain = brain_of(&mut *tx, brain_id).await?;
    if let Some(layer) = body.layer_id {
      layer_of(&mut *tx, brain_id, layer).await?;
    }
    self.hold_asks(&mut *tx, brain_id, &ids).await?;
    let mut merged = Vec::with_capacity(ids.len());
    for id in &ids {
      let row = self.row_of(&mut *tx, brain_id, *id, true).await?;
      let status = row.status()?;
      if !status.is_live() {
        return Err(Fault::Conflict(format!("Memory {id} is {}; a merge takes live rows.", status.name())));
      }
      if status == MemoryStatus::Pending {
        return Err(Fault::Conflict(format!(
          "Memory {id} is pending; approve or close it before a merge takes it."
        )));
      }
      super::held::held(&row, "merge")?;
      super::held::fixed(&row, "merge")?;
      not_always(&row)?;
      merged.push(row);
    }
    let nodes = merged.iter().any(|row| row.node);
    if nodes {
      if merged.iter().any(|row| !row.node || row.kind != body.kind) {
        return Err(Fault::Conflict("A node merges with nodes of its own type alone.".to_owned()));
      }
      node_text("text", &body.text)?;
    }
    if let Some(key) = &body.key {
      let holder = keyed_row(&mut *tx, brain_id, key, false).await?.map(|row| row.id);
      if let Some(id) = holder
        && !ids.contains(&id)
      {
        return Err(Fault::Conflict(format!(
          "Memory {id} holds the key {key:?}; name it among the merged or write a version of it."
        )));
      }
    }
    let mut promises = merged.iter().filter(|row| row.schedule.is_some());
    let promise = promises.next();
    if promises.next().is_some() {
      return Err(Fault::Conflict("Two of the memories are promises; a merge keeps one.".to_owned()));
    }
    let schedule = promise.and_then(|row| row.schedule.as_ref()).map(|schedule| schedule.0.clone());
    let promised = promise.map(|row| row.lineage_id);
    let importance = match body.importance {
      Some(_) => importance(body.importance)?,
      None => merged.iter().map(|row| row.importance).max().unwrap_or(5),
    };
    let subject_ids: Vec<i64> = match (&body.subject_ids, &body.subjects) {
      (None, None) => subject_ids_of(&mut *tx, &ids).await?,
      (given_ids, keys) => {
        resolve_subjects(
          &mut *tx,
          brain_id,
          given_ids.as_deref().unwrap_or(&[]),
          keys.as_deref().unwrap_or(&[]),
          at,
        )
        .await?
      }
    };
    let position = match body.position {
      Some(position) => position,
      None => next_position(&mut *tx, brain_id, body.layer_id).await?,
    };
    let valid_from = body.valid_from.unwrap_or(at);
    let most_hit = merged.iter().max_by_key(|row| row.hits);
    let hits = most_hit.map_or(0, |row| row.hits);
    let hit_times = most_hit.map(|row| row.hit_times.clone()).unwrap_or_default();
    let last_hit_at = merged.iter().filter_map(|row| row.last_hit_at).max();
    let last_confirmed_at = merged.iter().filter_map(|row| row.last_confirmed_at).min();
    let labels = body.labels.clone().unwrap_or_default();
    let carried = Marks {
      locked: merged.iter().any(|row| row.locked),
      internal_only: merged.iter().any(|row| row.internal_only),
      shared: merged.iter().any(|row| row.shared),
    };
    let marks = Marks::set(
      &brain,
      Given {
        locked: body.locked,
        internal_only: body.internal_only,
        shared: body.shared,
      },
      carried,
    )?;
    let mut touched = Vec::with_capacity(merged.len() + 1);
    for row in &merged {
      touched.push(about_row(&mut *tx, row).await?);
    }
    let about = About {
      people: people_among(&mut *tx, &subject_ids).await?,
      shared: marks.shared,
    };
    touched.push(about.clone());
    heads_only(&brain, judged(body.standing, &touched.iter().collect::<Vec<_>>()), "merge")?;
    person_rule(&brain, &about)?;
    let recall_condition = match &body.recall_condition {
      Some(words) => {
        text("recallCondition", words, super::CONDITION_MOST)?;
        Some(words.clone())
      }
      None => shared(&merged, |row| row.recall_condition.as_deref()),
    };
    let release_condition = match &body.release_condition {
      Some(words) => {
        text("releaseCondition", words, super::CONDITION_MOST)?;
        Some(words.clone())
      }
      None => shared(&merged, |row| row.release_condition.as_deref()),
    };
    // The merged rows leave the live set first, so a key one of them held is free for the new row.
    sqlx::query("UPDATE memories SET status = 'superseded', valid_to = $2 WHERE id = ANY($1)")
      .bind(&ids)
      .bind(valid_from)
      .execute(&mut *tx)
      .await?;
    let new_id = insert_row(
      &mut *tx,
      NewRow {
        brain_id,
        key: body.key.as_deref(),
        kind: &body.kind,
        text: &body.text,
        layer_id: body.layer_id,
        position,
        status: MemoryStatus::Active.name(),
        valid_from,
        recall_condition: recall_condition.as_deref(),
        release_condition: release_condition.as_deref(),
        importance,
        hits,
        hit_times: &hit_times,
        last_hit_at,
        last_confirmed_at,
        actor_name: &body.actor_name,
        labels: Some(&labels),
        created_at: at,
        marks,
        node: nodes,
        schedule: schedule.as_ref(),
        ..Default::default()
      },
    )
    .await?;
    sqlx::query("UPDATE memories SET superseded_by = $2, superseded_at = $3 WHERE id = ANY($1)")
      .bind(&ids)
      .bind(new_id)
      .bind(at)
      .execute(&mut *tx)
      .await?;
    link_subjects(&mut *tx, new_id, &subject_ids).await?;
    reopen_as(&mut *tx, &ids, new_id).await?;
    let from: Vec<i64> = merged.iter().map(|row| row.lineage_id).collect();
    let into = self.row_of(&mut *tx, brain_id, new_id, false).await?.lineage_id;
    self.follow_lineages(&mut *tx, brain_id, &from, &[into]).await?;
    if let Some(promised) = promised {
      hand_on_schedule(&mut *tx, promised, into).await?;
    }
    for lineage in from.iter().copied().chain([into]) {
      refresh_schedule(&mut *tx, brain_id, lineage, at).await?;
    }
    if nodes {
      succeed(&mut *tx, &ids, new_id).await?;
    } else {
      inherit(&mut *tx, &ids, new_id, &[]).await?;
    }
    for id in &ids {
      let superseded = self.member_of(&mut *tx, brain_id, *id).await?;
      publish(&mut *tx, "memory.moved", Some(&event_scope(brain_id)), &superseded).await?;
    }
    let mut memory = self.member_of(&mut *tx, brain_id, new_id).await?;
    publish(&mut *tx, "memory.written", Some(&event_scope(brain_id)), &memory).await?;
    self.read_back(&mut *tx, &mut memory).await?;
    Ok(memory)
  }

  /// A memory's status moved by a caller's word; a move to `done` with the words it ended on writes them as a
  /// version first and moves that version. A held-back row is approved only `by_person`, a person at the console.
  pub async fn memory_move(
    &self,
    brain_id: i64,
    id: i64,
    body: &MemoryMove,
    by_person: bool,
  ) -> Held<Memory> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    let row = self.row_of(&mut tx, brain_id, id, true).await?;
    let about = about_row(&mut tx, &row).await?;
    heads_only(&brain, judged(body.standing, &[&about]), "move")?;
    let approves = row.status()? == MemoryStatus::Pending && body.status == MemoryStatus::Active;
    if approves && row.pending_by.is_some() && !by_person {
      return Err(Fault::Forbidden(format!(
        "Memory {id} was held back; a person at the console alone approves it."
      )));
    }
    let memory = match &body.text {
      None => self.move_in(&mut tx, brain_id, id, body).await?,
      Some(words) if body.status == MemoryStatus::Retracted => {
        self.retract_in(&mut tx, brain_id, id, body, words).await?
      }
      Some(_) if body.status != MemoryStatus::Done => {
        return Err(Fault::BadRequest(format!(
          "text is the words a move to done ends on or what a retraction meant instead; this move is to {}.",
          body.status.name()
        )));
      }
      Some(words) => {
        given("actorName", &body.actor_name)?;
        let was = self.row_of(&mut tx, brain_id, id, false).await?.status()?;
        if !was.may_move_to(MemoryStatus::Done) {
          return Err(Fault::Conflict(format!("Memory {id} is {}; it does not move to done.", was.name())));
        }
        let at = body.at.unwrap_or_else(now);
        let version = MemoryVersion {
          text: Some(words.clone()),
          kind: None,
          layer_id: None,
          position: None,
          subject_ids: None,
          subjects: None,
          importance: None,
          valid_from: Some(at),
          recall_condition: None,
          release_condition: None,
          schedule: None,
          actor_name: body.actor_name.clone(),
          labels: None,
          locked: None,
          internal_only: None,
          shared: None,
          standing: body.standing,
        };
        let written = self.version_in(&mut tx, brain_id, id, &version, at, false, &[], &[]).await?;
        self.move_in(&mut tx, brain_id, written.id, body).await?
      }
    };
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A retraction with what the speaker meant instead: that written as a new version over the row, holding from
  /// the row's own `validFrom`, and the row moved to `retracted`, still pointing at it; the retracted row.
  async fn retract_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    id: i64,
    body: &MemoryMove,
    words: &str,
  ) -> Held<Memory> {
    given("actorName", &body.actor_name)?;
    if let Some(reason) = &body.reason {
      text("reason", reason, REASON_MOST)?;
    }
    let old = self.row_of(&mut *tx, brain_id, id, false).await?;
    let was = old.status()?;
    if !was.may_move_to(MemoryStatus::Retracted) {
      return Err(Fault::Conflict(format!(
        "Memory {id} is {}; it does not move to retracted.",
        was.name()
      )));
    }
    let at = body.at.unwrap_or_else(now);
    let version = MemoryVersion {
      text: Some(words.to_owned()),
      valid_from: Some(old.valid_from),
      actor_name: body.actor_name.clone(),
      standing: body.standing,
      ..MemoryVersion::default()
    };
    self.version_in(&mut *tx, brain_id, id, &version, now(), false, &[], &[]).await?;
    sqlx::query("UPDATE memories SET status = 'retracted', valid_to = $2, reason = $3 WHERE id = $1")
      .bind(id)
      .bind(at)
      .bind(body.reason.as_deref().or(old.hold_reason()))
      .execute(&mut *tx)
      .await?;
    let memory = self.member_of(&mut *tx, brain_id, id).await?;
    publish(&mut *tx, "memory.moved", Some(&event_scope(brain_id)), &memory).await?;
    Ok(memory)
  }

  /// A closed lineage restored: a new version written after its newest version, which is `done` or
  /// `invalidated` and stays as it was with what its close wrote; the new version takes the restorer's labels
  /// where it names them, else the closed row's. It is active, or `pending` still where the row was closed
  /// while held back.
  pub async fn memory_restore(&self, brain_id: i64, id: i64, body: &Restoration) -> Held<Memory> {
    given("actorName", &body.actor_name)?;
    if let Some(words) = &body.text {
      text("text", words, TEXT_MOST)?;
    }
    let at = now();
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    let closed = self.row_of(&mut tx, brain_id, id, true).await?;
    let about = about_row(&mut tx, &closed).await?;
    heads_only(&brain, judged(body.standing, &[&about]), "restoration")?;
    super::held::held(&closed, "restoration")?;
    if closed.kind == SHEET {
      return Err(Fault::Conflict(format!(
        "Memory {id} is a sheet; a person's sheet is rendered from their facts and is not restored."
      )));
    }
    let status = closed.status()?;
    if !matches!(status, MemoryStatus::Done | MemoryStatus::Invalidated) {
      return Err(Fault::Conflict(format!(
        "Memory {id} is {}; a restoration follows a done or invalidated row.",
        status.name()
      )));
    }
    let newest: i64 =
      sqlx::query_scalar("SELECT MAX(id) FROM memories WHERE brain_id = $1 AND lineage_id = $2")
        .bind(brain_id)
        .bind(closed.lineage_id)
        .fetch_one(&mut *tx)
        .await?;
    if newest != id {
      return Err(Fault::Conflict(format!(
        "Memory {id} is not the newest of lineage {}; memory {newest} is.",
        closed.lineage_id
      )));
    }
    if let Some(key) = &closed.key {
      let holder = keyed_row(&mut tx, brain_id, key, false).await?.map(|row| row.id);
      if let Some(holder) = holder {
        return Err(Fault::Conflict(format!("Memory {holder} holds the key {key:?} now.")));
      }
    }
    let subject_ids = subject_ids_of(&mut tx, &[id]).await?;
    let status = if closed.pending_by.is_some() { MemoryStatus::Pending } else { MemoryStatus::Active };
    let new_id = insert_row(
      &mut tx,
      NewRow {
        brain_id,
        key: closed.key.as_deref(),
        kind: &closed.kind,
        text: body.text.as_ref().unwrap_or(&closed.text),
        layer_id: closed.layer_id,
        position: closed.position,
        status: status.name(),
        lineage_id: Some(closed.lineage_id),
        valid_from: at,
        recall_condition: closed.recall_condition.as_deref(),
        release_condition: closed.release_condition.as_deref(),
        importance: closed.importance,
        hits: closed.hits,
        hit_times: &closed.hit_times,
        last_hit_at: closed.last_hit_at,
        last_confirmed_at: closed.last_confirmed_at,
        consolidated_at: closed.consolidated_at,
        actor_name: &body.actor_name,
        labels: Some(body.labels.as_ref().unwrap_or(&closed.labels.0)),
        created_at: at,
        marks: Marks::of(&closed),
        node: closed.node,
        schedule: closed.schedule.as_ref().map(|schedule| &schedule.0),
        reason: closed.hold_reason(),
        pending_by: closed.pending_by.as_deref(),
        ..Default::default()
      },
    )
    .await?;
    link_subjects(&mut tx, new_id, &subject_ids).await?;
    reopen_as(&mut tx, &[id], new_id).await?;
    if closed.node {
      succeed(&mut tx, &[id], new_id).await?;
    } else {
      inherit(&mut tx, &[id], new_id, &[]).await?;
    }
    refresh_schedule(&mut tx, brain_id, closed.lineage_id, at).await?;
    let mut memory = self.member_of(&mut tx, brain_id, new_id).await?;
    publish(&mut tx, "memory.written", Some(&event_scope(brain_id)), &memory).await?;
    self.read_back(&mut tx, &mut memory).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A live memory fixed where it stands, with no version written (docs/design.md, 「Versions」).
  pub async fn memory_fix(&self, brain_id: i64, id: i64, body: &MemoryFix) -> Held<Memory> {
    given("actorName", &body.actor_name)?;
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    let row = self.row_of(&mut tx, brain_id, id, true).await?;
    let about = about_row(&mut tx, &row).await?;
    heads_only(&brain, judged(body.standing, &[&about]), "fix")?;
    let memory = self.fix_in(&mut tx, &row, true).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A live memory's fix lifted. The route lets the console's caller alone reach this.
  pub async fn memory_unfix(&self, brain_id: i64, id: i64) -> Held<Memory> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let row = self.row_of(&mut tx, brain_id, id, true).await?;
    let memory = self.fix_in(&mut tx, &row, false).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A live row's flag set where it differs, publishing `memory.marked` then alone.
  async fn fix_in(&self, tx: &mut PgConnection, row: &MemoryRow, fixed: bool) -> Held<Memory> {
    super::held::held(row, "fix")?;
    let status = row.status()?;
    if !status.is_live() {
      return Err(Fault::Conflict(format!(
        "Memory {id} is {status}; a fix is set and lifted on a live row.",
        id = row.id,
        status = status.name()
      )));
    }
    if fixed && row.held_back() {
      return Err(held_back_unfixed(row.id));
    }
    if row.fixed != fixed {
      sqlx::query("UPDATE memories SET fixed = $2 WHERE id = $1")
        .bind(row.id)
        .bind(fixed)
        .execute(&mut *tx)
        .await?;
    }
    // What kept the row as it was is gone, so a contradiction its owner was told of is judged again.
    if row.fixed && !fixed {
      reopen(&mut *tx, row.id).await?;
    }
    let memory = self.member_of(&mut *tx, row.brain_id, row.id).await?;
    if row.fixed != fixed {
      publish(&mut *tx, "memory.marked", Some(&event_scope(row.brain_id)), &memory).await?;
    }
    Ok(memory)
  }

  /// A memory's status moved, within a transaction.
  pub(crate) async fn move_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    id: i64,
    body: &MemoryMove,
  ) -> Held<Memory> {
    given("actorName", &body.actor_name)?;
    if let Some(reason) = &body.reason {
      text("reason", reason, REASON_MOST)?;
    }
    let row = self.row_of(&mut *tx, brain_id, id, true).await?;
    super::held::held(&row, "move")?;
    let was = row.status()?;
    // Approving a proposal closes nothing, so it is the one move a fixed row takes.
    if !(was == MemoryStatus::Pending && body.status == MemoryStatus::Active) {
      super::held::fixed(&row, "move")?;
    }
    if was == body.status {
      let memory = self.member_of(&mut *tx, brain_id, id).await?;
      return Ok(memory);
    }
    if !was.may_move_to(body.status) {
      return Err(Fault::Conflict(format!(
        "Memory {id} is {}; it does not move to {}.",
        was.name(),
        body.status.name()
      )));
    }
    if row.node && body.status == MemoryStatus::Pending {
      return Err(Fault::Conflict(format!("Memory {id} is a node; a node is never held back as pending.")));
    }
    if body.status == MemoryStatus::Pending {
      if !ORDER_TYPES.contains(&row.kind.as_str()) {
        return Err(Fault::Conflict(format!(
          "Memory {id} is a {}; only a {} is held back as pending.",
          row.kind,
          ORDER_TYPES.join(" or a ")
        )));
      }
      if body.reason.is_none() {
        return Err(Fault::BadRequest(
          "reason is missing; a memory is held back with the reason it is held for.".to_owned(),
        ));
      }
    }
    let at = body.at.unwrap_or_else(now);
    if row.node && !body.status.is_live() {
      not_always(&row)?;
      unlinked(&mut *tx, id).await?;
    }
    // A closed row holds until the moment named and stopped being current at the moment of the move.
    let (valid_to, superseded_at) = match body.status {
      MemoryStatus::Done | MemoryStatus::Invalidated | MemoryStatus::Retracted => (Some(at), Some(now())),
      _ => (None, None),
    };
    // A row closed while held back keeps who held it, and why where the close gives no reason of its own.
    let (pending_by, reason) = match body.status {
      MemoryStatus::Pending => (Some(body.actor_name.as_str()), body.reason.as_deref()),
      MemoryStatus::Active => (None, body.reason.as_deref()),
      _ => (row.pending_by.as_deref(), body.reason.as_deref().or(row.hold_reason())),
    };
    sqlx::query(
      "UPDATE memories SET status = $2, valid_to = $3, superseded_at = $4, reason = $5, pending_by = $6 \
       WHERE id = $1",
    )
    .bind(id)
    .bind(body.status.name())
    .bind(valid_to)
    .bind(superseded_at)
    .bind(reason)
    .bind(pending_by)
    .execute(&mut *tx)
    .await?;
    if was == MemoryStatus::Pending && body.status == MemoryStatus::Active {
      reopen(&mut *tx, id).await?;
    }
    refresh_schedule(&mut *tx, brain_id, row.lineage_id, now()).await?;
    let memory = self.member_of(&mut *tx, brain_id, id).await?;
    publish(&mut *tx, "memory.moved", Some(&event_scope(brain_id)), &memory).await?;
    Ok(memory)
  }
}

fn held_back_unfixed(id: i64) -> Fault {
  Fault::Conflict(format!("Memory {id} is held back; it is fixed only once a person approves it."))
}

/// The reason a row written behind the live row it would replace carries.
pub const EARLIER_THAN_LIVE: &str = "earlier-than-live";

/// The most characters a move's reason holds.
const REASON_MOST: usize = 2_000;

/// The weight a row takes where its writer gives none: the middle of the scale.
pub(crate) const DEFAULT_IMPORTANCE: i16 = 5;

/// An importance as a row takes it: 1 to 10, 5 where none is given.
pub(crate) fn importance(asked: Option<i64>) -> Held<i16> {
  match asked {
    None => Ok(DEFAULT_IMPORTANCE),
    Some(importance) if (1..=10).contains(&importance) => Ok(importance as i16),
    Some(importance) => Err(Fault::BadRequest(format!("importance is {importance}; it is 1 to 10."))),
  }
}

/// The next position in a layer, or among the unfiled.
async fn next_position(conn: &mut PgConnection, brain_id: i64, layer_id: Option<i64>) -> Held<i64> {
  let last: Option<i64> = sqlx::query_scalar(
    "SELECT MAX(position) FROM memories WHERE brain_id = $1 AND layer_id IS NOT DISTINCT FROM $2",
  )
  .bind(brain_id)
  .bind(layer_id)
  .fetch_one(&mut *conn)
  .await?;
  Ok(last.map_or(0, |last| last + 1))
}

/// The subject ids a write names, by id and by type and key, each checked or made; sorted, no doubles.
pub(crate) async fn resolve_subjects(
  conn: &mut PgConnection,
  brain_id: i64,
  ids: &[i64],
  keys: &[SubjectKey],
  at: i64,
) -> Held<Vec<i64>> {
  let mut all: Vec<i64> =
    subjects_of(conn, brain_id, ids).await?.into_iter().map(|subject| subject.id).collect();
  for key in keys {
    let (_, subject) = subject_found_or_made(conn, brain_id, key, "", at).await?;
    all.push(subject.id);
  }
  all.sort_unstable();
  all.dedup();
  Ok(all)
}

/// The conditions given, each not blank and a condition's length where one is given.
fn conditions(recall: Option<&str>, release: Option<&str>) -> Held<()> {
  if let Some(words) = recall {
    text("recallCondition", words, super::CONDITION_MOST)?;
  }
  if let Some(words) = release {
    text("releaseCondition", words, super::CONDITION_MOST)?;
  }
  Ok(())
}

/// The one condition every one of these rows carries, where they all carry the same one.
fn shared(rows: &[MemoryRow], of: impl Fn(&MemoryRow) -> Option<&str>) -> Option<String> {
  let first = of(rows.first()?)?;
  if rows.iter().all(|row| of(row) == Some(first)) {
    Some(first.to_owned())
  } else {
    None
  }
}
