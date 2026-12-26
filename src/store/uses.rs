//! A memory's use and confirmation (docs/design.md, 「Use」): counted on its row, its newest moments kept, and
//! marked for the session it was handed to.

use bmo_brain_client::{Confirmations, Hits};
use sqlx::PgConnection;

use super::brains::{brain_of, given};
use super::{Fault, Held, Store, now};

/// Each row marked as handed to a session, in the order of the ids, as every writer takes memory rows.
pub(crate) async fn mark(
  conn: &mut PgConnection,
  brain_id: i64,
  session: &str,
  memory_ids: &[i64],
  at: i64,
) -> Held<()> {
  given("sessionKey", session)?;
  sqlx::query(
    "INSERT INTO handouts (brain_id, session_key, memory_id, at) \
     SELECT $1, $2, id, $4 FROM UNNEST($3::bigint[]) AS id ORDER BY id ON CONFLICT DO NOTHING",
  )
  .bind(brain_id)
  .bind(session)
  .bind(memory_ids)
  .bind(at)
  .execute(&mut *conn)
  .await?;
  Ok(())
}

impl Store {
  /// A hand-out, or the rows the agent used, recorded: a use of each row, and each marked for the session where
  /// one is named.
  pub async fn hits_record(&self, brain_id: i64, body: &Hits) -> Held<i64> {
    given("actorName", &body.actor_name)?;
    if body.memory_ids.is_empty() {
      return Err(Fault::BadRequest("memoryIds names no row.".to_owned()));
    }
    let at = body.at.unwrap_or_else(now);
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let count = self.hit(&mut tx, brain_id, &body.memory_ids, body.session_key.as_deref(), at).await?;
    self.commit(tx).await?;
    Ok(count)
  }

  /// A use of each row recorded at `at`, its moment kept among its newest, and each marked for `session` where
  /// one is named; how many rows the ids reached. The rows are taken in the order of their ids.
  pub(crate) async fn hit(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    memory_ids: &[i64],
    session: Option<&str>,
    at: i64,
  ) -> Held<i64> {
    let mut ids = memory_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let kept = self.rules.hit_times_kept.max(1);
    let hit: Vec<i64> = sqlx::query_scalar(
      "WITH taken AS (SELECT id FROM memories WHERE brain_id = $1 AND id = ANY($2) \
       ORDER BY id FOR NO KEY UPDATE) \
       UPDATE memories m SET hits = hits + 1, last_hit_at = $3, \
       hit_times = (array_append(hit_times, $3))[GREATEST(1, array_length(hit_times, 1) + 2 - $4):] \
       FROM taken WHERE m.id = taken.id RETURNING m.id",
    )
    .bind(brain_id)
    .bind(&ids)
    .bind(at)
    .bind(kept)
    .fetch_all(&mut *conn)
    .await?;
    if let Some(session) = session {
      mark(conn, brain_id, session, &hit, at).await?;
    }
    Ok(hit.len() as i64)
  }

  /// Confirmations recorded: a use of each row, and its moment of confirmation set.
  pub async fn confirmations_record(&self, brain_id: i64, body: &Confirmations) -> Held<i64> {
    given("actorName", &body.actor_name)?;
    if body.memory_ids.is_empty() {
      return Err(Fault::BadRequest("memoryIds names no row.".to_owned()));
    }
    let mut tx = self.begin().await?;
    let count = self
      .confirm_in(&mut tx, brain_id, &body.memory_ids, body.at.unwrap_or_else(now))
      .await?;
    self.commit(tx).await?;
    Ok(count)
  }

  /// Confirmations recorded, within a transaction: a use of each row, and its moment of confirmation set; how
  /// many rows the ids reached.
  pub(crate) async fn confirm_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    memory_ids: &[i64],
    at: i64,
  ) -> Held<i64> {
    brain_of(&mut *tx, brain_id).await?;
    let confirmed = self.hit(&mut *tx, brain_id, memory_ids, None, at).await?;
    sqlx::query("UPDATE memories SET last_confirmed_at = $3 WHERE brain_id = $1 AND id = ANY($2)")
      .bind(brain_id)
      .bind(memory_ids)
      .bind(at)
      .execute(&mut *tx)
      .await?;
    Ok(confirmed)
  }
}
