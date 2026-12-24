//! A memory row written and found again (docs/design.md, 「Versions」): the one insert every writer goes through,
//! the live row holding a key, the subjects rows are about and their linking.

use bmo_brain_client::{Labels, Schedule};
use sqlx::PgConnection;
use sqlx::types::Json;

use super::Held;
use super::orgs::Marks;
use super::versions::{MEMORY_COLUMNS, MemoryRow};

/// A row to write; what a writer leaves unsaid is as the column's default has it.
#[derive(Default)]
pub(crate) struct NewRow<'a> {
  pub brain_id: i64,
  pub key: Option<&'a str>,
  pub kind: &'a str,
  pub text: &'a str,
  pub layer_id: Option<i64>,
  pub position: i64,
  pub status: &'a str,
  /// The lineage the row joins; none where it begins its own.
  pub lineage_id: Option<i64>,
  pub valid_from: i64,
  pub recall_condition: Option<&'a str>,
  pub release_condition: Option<&'a str>,
  pub importance: i16,
  pub hits: i64,
  pub hit_times: &'a [i64],
  pub last_hit_at: Option<i64>,
  pub last_confirmed_at: Option<i64>,
  pub consolidated_at: Option<i64>,
  pub actor_name: &'a str,
  pub labels: Option<&'a Labels>,
  pub created_at: i64,
  pub marks: Marks,
  pub held_by: Option<&'a str>,
  pub fixed: bool,
  pub node: bool,
  pub schedule: Option<&'a Schedule>,
  pub reason: Option<&'a str>,
  /// Who held the row back while it was live; none for any other row.
  pub pending_by: Option<&'a str>,
}

/// The row written, answered by its number. Its subjects are linked apart.
pub(crate) async fn insert_row(conn: &mut PgConnection, row: NewRow<'_>) -> Held<i64> {
  let none = Labels::new();
  let id: i64 = sqlx::query_scalar(
    "INSERT INTO memories (brain_id, key, type, text, layer_id, position, status, lineage_id, valid_from, \
     recall_condition, release_condition, importance, hits, hit_times, last_hit_at, last_confirmed_at, \
     consolidated_at, actor_name, labels, created_at, locked, internal_only, shared, held_by, fixed, node, \
     schedule, reason, pending_by) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, \
     $23, $24, $25, $26, $27, $28, $29) RETURNING id",
  )
  .bind(row.brain_id)
  .bind(row.key)
  .bind(row.kind)
  .bind(row.text)
  .bind(row.layer_id)
  .bind(row.position)
  .bind(row.status)
  .bind(row.lineage_id.unwrap_or(0))
  .bind(row.valid_from)
  .bind(row.recall_condition)
  .bind(row.release_condition)
  .bind(row.importance)
  .bind(row.hits)
  .bind(row.hit_times)
  .bind(row.last_hit_at)
  .bind(row.last_confirmed_at)
  .bind(row.consolidated_at)
  .bind(row.actor_name)
  .bind(Json(row.labels.unwrap_or(&none)))
  .bind(row.created_at)
  .bind(row.marks.locked)
  .bind(row.marks.internal_only)
  .bind(row.marks.shared)
  .bind(row.held_by)
  .bind(row.fixed)
  .bind(row.node)
  .bind(row.schedule.map(Json))
  .bind(row.reason)
  .bind(row.pending_by)
  .fetch_one(&mut *conn)
  .await?;
  if row.lineage_id.is_none() {
    sqlx::query("UPDATE memories SET lineage_id = id WHERE id = $1")
      .bind(id)
      .execute(&mut *conn)
      .await?;
  }
  Ok(id)
}

/// The live row of a brain holding a key, locked for the transaction where `lock` says so.
pub(crate) async fn keyed_row(
  conn: &mut PgConnection,
  brain_id: i64,
  key: &str,
  lock: bool,
) -> Held<Option<MemoryRow>> {
  let lock = if lock { " FOR UPDATE" } else { "" };
  Ok(
    sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND key = $2 \
       AND status IN ('active', 'pending'){lock}"
    ))
    .bind(brain_id)
    .bind(key)
    .fetch_optional(&mut *conn)
    .await?,
  )
}

/// The subjects any of these rows is about, by their numbers.
pub(crate) async fn subject_ids_of(conn: &mut PgConnection, memory_ids: &[i64]) -> Held<Vec<i64>> {
  Ok(
    sqlx::query_scalar(
      "SELECT DISTINCT subject_id FROM memory_subjects WHERE memory_id = ANY($1) ORDER BY subject_id",
    )
    .bind(memory_ids)
    .fetch_all(&mut *conn)
    .await?,
  )
}

pub(crate) async fn link_subjects(
  conn: &mut PgConnection,
  memory_id: i64,
  subject_ids: &[i64],
) -> Held<()> {
  if subject_ids.is_empty() {
    return Ok(());
  }
  sqlx::query(
    "INSERT INTO memory_subjects (memory_id, subject_id) SELECT $1, id FROM UNNEST($2::bigint[]) AS id \
     ON CONFLICT DO NOTHING",
  )
  .bind(memory_id)
  .bind(subject_ids)
  .execute(&mut *conn)
  .await?;
  Ok(())
}
