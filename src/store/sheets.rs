//! A subject's sheet, rendered from its names and facts (docs/design.md, 「A person is a subject」).

use sqlx::PgConnection;

use super::block::day;
use super::brains::{brain_of, given};
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::{Fault, Held, Store};

/// The word no memory is written under: a person's sheet is a rendering of their names and facts.
pub const SHEET: &str = "sheet";

/// The type of the rows a sheet renders as what is known of its subject.
const FACT: &str = "fact";

/// The reserved type of a subject's names, which a sheet renders ahead of its facts.
const NAME: &str = "name";

/// The type a writer names, held to the rule of a key and refused where it is `sheet`.
pub(crate) fn written_type(kind: &str) -> Held<()> {
  given("type", kind)?;
  if kind == SHEET {
    return Err(Fault::BadRequest(
      "type is sheet; a person's sheet is rendered from their facts, so write each fact as a fact."
        .to_owned(),
    ));
  }
  Ok(())
}

/// The condition a row `m` is read in a room by: it is about no room, or about the room whose subject id is
/// bound at `room`.
pub(super) fn reaches(room: &str) -> String {
  format!(
    "(NOT EXISTS (SELECT 1 FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
       WHERE ms.memory_id = m.id AND s.type = 'room') \
     OR ({room}::bigint IS NOT NULL AND m.id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = {room})))"
  )
}

/// The rows of one type a subject's sheet renders: its active rows of that type about no room, and about the
/// room named where one is; `rooms_first` puts those linked to the room ahead of the rest. Then by importance,
/// highest first, then newest first: by the moment they hold from, by the moment last confirmed (a row never
/// confirmed after the confirmed ones), and by id; the first `limit` alone where one is given.
async fn rows_about(
  conn: &mut PgConnection,
  brain_id: i64,
  subject_id: i64,
  room: Option<i64>,
  kind: &str,
  rooms_first: bool,
  limit: Option<i64>,
) -> Held<Vec<MemoryRow>> {
  Ok(
    sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories m WHERE brain_id = $1 AND status = 'active' AND type = $4 \
       AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = $2) \
       AND {} \
       ORDER BY ($5 AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = $3)) DESC, \
         importance DESC, valid_from DESC, last_confirmed_at DESC NULLS LAST, id DESC LIMIT $6",
      reaches("$3")
    ))
    .bind(brain_id)
    .bind(subject_id)
    .bind(room)
    .bind(kind)
    .bind(rooms_first)
    .bind(limit)
    .fetch_all(&mut *conn)
    .await?,
  )
}

/// The facts a subject's sheet renders, in the sheet's order; the first `limit` alone where one is given.
pub(crate) async fn sheet_rows(
  conn: &mut PgConnection,
  brain_id: i64,
  subject_id: i64,
  room: Option<i64>,
  limit: Option<i64>,
) -> Held<Vec<MemoryRow>> {
  rows_about(conn, brain_id, subject_id, room, FACT, false, limit).await
}

/// The names a subject's sheet renders ahead of its facts, every one of them: those linked to the room named
/// first, then those about no room.
pub(super) async fn sheet_names(
  conn: &mut PgConnection,
  brain_id: i64,
  subject_id: i64,
  room: Option<i64>,
) -> Held<Vec<MemoryRow>> {
  rows_about(conn, brain_id, subject_id, room, NAME, true, None).await
}

/// One name as a line of a sheet: its id, the mark `name`, and its words.
fn name_line(row: &MemoryRow) -> String {
  format!("- [#{} {NAME}] {}", row.id, row.text.trim())
}

/// One fact as a line of a sheet: its id, the day it holds from, and its words.
fn fact_line(row: &MemoryRow) -> String {
  format!("- [#{} since {}] {}", row.id, day(row.valid_from), row.text.trim())
}

impl Store {
  /// A subject's sheet rendered: every name `sheet_names` reads, then the facts `sheet_rows` reads, the first
  /// `limit` alone where one is given, one line each, joined by a newline, the same bytes for the same rows.
  pub async fn sheet(
    &self,
    brain_id: i64,
    subject_id: i64,
    room_id: Option<i64>,
    limit: Option<i64>,
  ) -> Held<String> {
    if let Some(limit) = limit
      && limit < 1
    {
      return Err(Fault::BadRequest(format!("limit is {limit}; it is at least 1.")));
    }
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let standing: Option<String> =
      sqlx::query_scalar("SELECT type FROM subjects WHERE brain_id = $1 AND id = $2")
        .bind(brain_id)
        .bind(subject_id)
        .fetch_optional(&mut *conn)
        .await?;
    if standing.is_none() {
      return Err(Fault::NotFound(format!("Brain {brain_id} has no subject {subject_id}.")));
    }
    if let Some(room) = room_id {
      let kind: Option<String> =
        sqlx::query_scalar("SELECT type FROM subjects WHERE brain_id = $1 AND id = $2")
          .bind(brain_id)
          .bind(room)
          .fetch_optional(&mut *conn)
          .await?;
      match kind.as_deref() {
        None => return Err(Fault::NotFound(format!("Brain {brain_id} has no subject {room}."))),
        Some("room") => {}
        Some(other) => {
          return Err(Fault::BadRequest(format!("roomId names subject {room}, a {other}, not a room.")));
        }
      }
    }
    let names = sheet_names(&mut conn, brain_id, subject_id, room_id).await?;
    let facts = sheet_rows(&mut conn, brain_id, subject_id, room_id, limit).await?;
    let lines = names.iter().map(name_line).chain(facts.iter().map(fact_line));
    Ok(lines.collect::<Vec<_>>().join("\n"))
  }
}
