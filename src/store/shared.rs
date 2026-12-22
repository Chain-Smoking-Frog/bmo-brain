//! What one agent's brain hands the agent of another it shares with (docs/design.md, 「Shared reading」): the
//! one condition every shared read holds its rows to.

use std::collections::BTreeSet;

use sqlx::PgConnection;

use super::Held;

/// The types never handed across: who the agent is, what it lived through and what was granted to or owed by it
/// alone.
const UNSHARED: &str = "'persona', 'lore', 'episode', 'reflection', 'promise', 'followup', 'rule'";

/// What closes the condition after the placeholder of the room's key.
pub(crate) const TAIL: &str = "::text AS key) AS room))";

/// The condition up to that placeholder, over a query of `memories`: a live row of a shared type no holder left,
/// naming no room but the one asked, by a `room` subject or by a label that holds a room's number.
pub(crate) fn head() -> String {
  format!(
    "(status = 'active' AND NOT node AND held_by IS NULL AND type NOT IN ({UNSHARED}) AND (SELECT \
     NOT EXISTS (SELECT 1 FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
       WHERE ms.memory_id = memories.id AND s.type = 'room' AND s.key <> room.key) \
     AND (NOT memories.labels ? 'room' OR memories.labels->>'room' = room.key) \
     AND (NOT memories.labels ? 'chat_id' OR memories.labels->>'chat_id' = room.key) \
     AND (NOT starts_with(COALESCE(memories.labels->>'path', ''), 'rooms/') \
       OR starts_with(memories.labels->>'path', 'rooms/' || room.key || '/')) \
     AND (strpos(COALESCE(memories.labels->>'scope', ''), '[chat:') = 0 \
       OR memories.labels->>'scope' = '[chat:' || room.key || ']') \
     FROM (SELECT "
  )
}

/// The whole condition with the room's key at `placeholder`; an empty key is no room.
pub(crate) fn condition(placeholder: &str) -> String {
  format!("{}{placeholder}{TAIL}", head())
}

/// The rows of a brain a shared reading in this room may stand on.
pub(crate) async fn allowed(conn: &mut PgConnection, brain_id: i64, room: &str) -> Held<BTreeSet<i64>> {
  let ids: Vec<i64> =
    sqlx::query_scalar(&format!("SELECT id FROM memories WHERE brain_id = $1 AND {}", condition("$2")))
      .bind(brain_id)
      .bind(room)
      .fetch_all(&mut *conn)
      .await?;
  Ok(ids.into_iter().collect())
}
