//! The brains (docs/design.md, 「Whose a brain is」), and what every part of the store checks a caller's words by.

use bmo_brain_client::{Brain, BrainKind, BrainsHeld, BrainsQuery, NewBrain, Page};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};

use super::{Fault, Held, Store, limit, now, page, publish, text};

/// The longest a brain's name, a subject's or a layer's description is.
const DESCRIPTION_MOST: usize = 2_000;

/// The scope a brain's events are published under, so a reader narrows to one brain.
pub(crate) fn event_scope(brain_id: i64) -> String {
  format!("brain:{brain_id}")
}

/// A brain's columns as a read answers them.
const BRAIN_COLUMNS: &str = "id, kind, account_key, agent_key, name, listed, created_at";

#[derive(FromRow)]
struct BrainRow {
  id: i64,
  kind: String,
  account_key: String,
  agent_key: String,
  name: String,
  listed: bool,
  created_at: i64,
}

impl From<BrainRow> for Brain {
  fn from(row: BrainRow) -> Self {
    Self {
      id: row.id,
      kind: BrainKind::named(&row.kind).unwrap_or_default(),
      account_key: row.account_key,
      agent_key: row.agent_key,
      name: row.name,
      listed: row.listed,
      created_at: row.created_at,
    }
  }
}

/// A description: at most the ceiling, no control character but a line break; empty is fine.
pub(crate) fn description(value: &str) -> Held<()> {
  let length = value.chars().count();
  if length > DESCRIPTION_MOST {
    return Err(Fault::BadRequest(format!(
      "description is {length} characters; it is at most {DESCRIPTION_MOST}."
    )));
  }
  if value.chars().any(|c| c.is_control() && c != '\n') {
    return Err(Fault::BadRequest("description holds a control character.".to_owned()));
  }
  Ok(())
}

/// A key a caller gives: an account's, an agent's, a subject's type or key, a layer's name. Not blank, at
/// most 200 characters, no control character.
pub(crate) fn given(field: &str, value: &str) -> Held<()> {
  text(field, value, 200)?;
  if value.chars().any(char::is_control) {
    return Err(Fault::BadRequest(format!("{field} holds a control character.")));
  }
  Ok(())
}

/// The keys a removal names, each a key a caller gives; an org removal never names the base's
/// (docs/boundary-api.md, 「Removing an account's or a unit's brains」).
fn keyed(kind: BrainKind, account_key: &str, agent_key: Option<&str>) -> Held<()> {
  given("accountKey", account_key)?;
  if let Some(agent_key) = agent_key {
    given("agentKey", agent_key)?;
  }
  if kind == BrainKind::Org
    && account_key == super::base::BASE_KEY
    && agent_key == Some(super::base::BASE_KEY)
  {
    return Err(Fault::Conflict("The base is never let go of by a unit's removal.".to_owned()));
  }
  Ok(())
}

/// The brain the path names, or why there is none.
pub(crate) async fn brain_of(conn: &mut PgConnection, brain_id: i64) -> Held<Brain> {
  let row: Option<BrainRow> = sqlx::query_as(&format!("SELECT {BRAIN_COLUMNS} FROM brains WHERE id = $1"))
    .bind(brain_id)
    .fetch_optional(&mut *conn)
    .await?;
  row
    .map(Brain::from)
    .ok_or_else(|| Fault::NotFound(format!("There is no brain {brain_id}.")))
}

/// A brain removed with everything it held, and its `brain.deleted` told.
async fn delete_brain(conn: &mut PgConnection, brain_id: i64) -> Held<()> {
  sqlx::query("DELETE FROM brains WHERE id = $1")
    .bind(brain_id)
    .execute(&mut *conn)
    .await?;
  publish(
    conn,
    "brain.deleted",
    Some(&event_scope(brain_id)),
    &serde_json::json!({ "id": brain_id }),
  )
  .await
}

impl Store {
  /// A page of brains.
  pub async fn brains(&self, query: &BrainsQuery) -> Held<Page<Brain>> {
    let limit = limit(query.limit)?;
    let mut sql = QueryBuilder::<Postgres>::new(format!("SELECT {BRAIN_COLUMNS} FROM brains WHERE TRUE"));
    if let Some(kind) = query.kind {
      sql.push(" AND kind = ").push_bind(kind.name());
    }
    if let Some(account) = &query.account_key {
      sql.push(" AND account_key = ").push_bind(account.clone());
    }
    match &query.agent_key {
      Some(agent) => {
        sql.push(" AND agent_key = ").push_bind(agent.clone());
      }
      None => {
        sql.push(" AND listed");
      }
    }
    if let Some(after) = query.after {
      sql.push(" AND id > ").push_bind(after);
    }
    sql.push(" ORDER BY id LIMIT ").push_bind(limit + 1);
    let rows: Vec<BrainRow> = sql.build_query_as().fetch_all(&self.pool).await?;
    Ok(page(rows.into_iter().map(Brain::from).collect(), limit))
  }

  /// A brain made for an account and an agent that have none.
  pub async fn brain_add(&self, body: &NewBrain) -> Held<Brain> {
    given("accountKey", &body.account_key)?;
    given("agentKey", &body.agent_key)?;
    let name = body.name.clone().unwrap_or_else(|| body.agent_key.clone());
    given("name", &name)?;
    let mut tx = self.begin().await?;
    let standing: Option<i64> =
      sqlx::query_scalar("SELECT id FROM brains WHERE account_key = $1 AND agent_key = $2")
        .bind(&body.account_key)
        .bind(&body.agent_key)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(id) = standing {
      return Err(Fault::Conflict(format!(
        "Brain {id} stands at this account's key and agent's key already."
      )));
    }
    let kind = body.kind.unwrap_or_default();
    let at = now();
    let row: BrainRow = sqlx::query_as(&format!(
      "INSERT INTO brains (kind, account_key, agent_key, name, listed, created_at) \
       VALUES ($1, $2, $3, $4, $5, $6) RETURNING {BRAIN_COLUMNS}"
    ))
    .bind(kind.name())
    .bind(&body.account_key)
    .bind(&body.agent_key)
    .bind(&name)
    .bind(body.listed.unwrap_or(true))
    .bind(at)
    .fetch_one(&mut *tx)
    .await?;
    let brain = Brain::from(row);
    publish(&mut tx, "brain.created", Some(&event_scope(brain.id)), &brain).await?;
    // An agent arriving after a holder declared is given what the holder left (docs/design.md,
    // 「What a holder leaves」), each row written as its holder wrote it.
    if kind == BrainKind::Agent {
      self.standing_rows_in(&mut tx, brain.id, at).await?;
    }
    self.commit(tx).await?;
    Ok(brain)
  }

  /// One brain.
  pub async fn brain(&self, brain_id: i64) -> Held<Brain> {
    brain_of(&mut *self.connection().await?, brain_id).await
  }

  /// A brain let go of whole, with everything it held.
  pub async fn brain_let_go(&self, brain_id: i64) -> Held<Brain> {
    let mut tx = self.begin().await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    delete_brain(&mut tx, brain_id).await?;
    self.commit(tx).await?;
    Ok(brain)
  }

  /// What letting go of the brains of one kind keyed by `account_key` (and `agent_key`, where given) takes now.
  pub async fn brains_held(
    &self,
    kind: BrainKind,
    account_key: &str,
    agent_key: Option<&str>,
  ) -> Held<BrainsHeld> {
    keyed(kind, account_key, agent_key)?;
    let (brains, memories): (i64, i64) = sqlx::query_as(
      "SELECT COUNT(*), COALESCE(SUM((SELECT COUNT(*) FROM memories m WHERE m.brain_id = b.id)), 0)::BIGINT \
       FROM brains b WHERE b.kind = $1 AND b.account_key = $2 AND ($3::TEXT IS NULL OR b.agent_key = $3)",
    )
    .bind(kind.name())
    .bind(account_key)
    .bind(agent_key)
    .fetch_one(&mut *self.connection().await?)
    .await?;
    Ok(BrainsHeld { brains, memories })
  }

  /// The brains of one kind keyed by `account_key` (and `agent_key`, where given) let go of whole, each with its
  /// own `brain.deleted` event, in one transaction; where none stands, nothing is done and zeros are answered.
  pub async fn brains_let_go(
    &self,
    kind: BrainKind,
    account_key: &str,
    agent_key: Option<&str>,
  ) -> Held<BrainsHeld> {
    keyed(kind, account_key, agent_key)?;
    let mut tx = self.begin().await?;
    let rows: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT b.id, (SELECT COUNT(*) FROM memories m WHERE m.brain_id = b.id) FROM brains b \
       WHERE b.kind = $1 AND b.account_key = $2 AND ($3::TEXT IS NULL OR b.agent_key = $3) ORDER BY b.id FOR UPDATE",
    )
    .bind(kind.name())
    .bind(account_key)
    .bind(agent_key)
    .fetch_all(&mut *tx)
    .await?;
    let mut held = BrainsHeld::default();
    for (brain_id, memories) in rows {
      delete_brain(&mut tx, brain_id).await?;
      held.brains += 1;
      held.memories += memories;
    }
    self.commit(tx).await?;
    Ok(held)
  }
}
