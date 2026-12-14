//! The brains, their subjects and their layers (docs/design.md, 「Whose a brain is」 and 「The three tables」).

use bmo_brain_client::{
  Brain, BrainKind, BrainsHeld, BrainsQuery, Layer, LayerChange, LayersQuery, NewBrain, NewLayer,
  NewSubject, Page, Subject, SubjectChange, SubjectKey, SubjectsQuery,
};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};

use super::{Fault, Held, Store, count, holding, limit, listed, now, page, publish, text};

/// The longest a brain's name, a subject's or a layer's description is.
const DESCRIPTION_MOST: usize = 2_000;

/// The scope a brain's events are published under, so a reader narrows to one brain.
pub(crate) fn event_scope(brain_id: i64) -> String {
  format!("brain:{brain_id}")
}

/// A brain's columns as a read answers them.
const BRAIN_COLUMNS: &str = "id, kind, account_key, agent_key, name, created_at";

#[derive(FromRow)]
struct BrainRow {
  id: i64,
  kind: String,
  account_key: String,
  agent_key: String,
  name: String,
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
      created_at: row.created_at,
    }
  }
}

#[derive(FromRow)]
pub(crate) struct SubjectRow {
  pub id: i64,
  pub brain_id: i64,
  #[sqlx(rename = "type")]
  pub kind: String,
  pub key: String,
  pub description: String,
  pub name: Option<String>,
  pub created_at: i64,
}

/// A subject's columns as a read answers them, its name the text of its newest active `name` memory.
pub(crate) const SUBJECT_COLUMNS: &str = "id, brain_id, type, key, description, \
  (SELECT m.text FROM memories m JOIN memory_subjects ms ON ms.memory_id = m.id \
   WHERE ms.subject_id = subjects.id AND m.type = 'name' AND m.status = 'active' \
   ORDER BY m.valid_from DESC, m.id DESC LIMIT 1) AS name, created_at";

impl From<SubjectRow> for Subject {
  fn from(row: SubjectRow) -> Self {
    Self {
      id: row.id,
      brain_id: row.brain_id,
      kind: row.kind,
      key: row.key,
      description: row.description,
      name: row.name,
      created_at: row.created_at,
    }
  }
}

#[derive(FromRow)]
struct LayerRow {
  id: i64,
  brain_id: i64,
  name: String,
  description: String,
  position: i64,
  created_at: i64,
}

impl From<LayerRow> for Layer {
  fn from(row: LayerRow) -> Self {
    Self {
      id: row.id,
      brain_id: row.brain_id,
      name: row.name,
      description: row.description,
      position: row.position,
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

/// A layer of the brain, or why there is none.
pub(crate) async fn layer_of(conn: &mut PgConnection, brain_id: i64, layer_id: i64) -> Held<Layer> {
  let row: Option<LayerRow> = sqlx::query_as(
    "SELECT id, brain_id, name, description, position, created_at FROM layers WHERE brain_id = $1 AND id = $2",
  )
  .bind(brain_id)
  .bind(layer_id)
  .fetch_optional(&mut *conn)
  .await?;
  row
    .map(Layer::from)
    .ok_or_else(|| Fault::NotFound(format!("Brain {brain_id} has no layer {layer_id}.")))
}

/// The subject the type and key name, where it stands: the one whose own key it is, else the one it is joined
/// to (docs/design.md, 「Subjects」).
pub(crate) async fn subject_id(
  conn: &mut PgConnection,
  brain_id: i64,
  named: &SubjectKey,
) -> Held<Option<i64>> {
  Ok(
    sqlx::query_scalar(
      "SELECT id FROM (SELECT id, 0 AS joined FROM subjects WHERE brain_id = $1 AND type = $2 AND key = $3 \
       UNION ALL SELECT subject_id, 1 FROM subject_keys WHERE brain_id = $1 AND type = $2 AND key = $3) AS found \
       ORDER BY joined LIMIT 1",
    )
    .bind(brain_id)
    .bind(&named.kind)
    .bind(&named.key)
    .fetch_optional(&mut *conn)
    .await?,
  )
}

/// The type and own key of each subject these keys name, a key naming none left as it is.
pub(crate) async fn own_keys(
  conn: &mut PgConnection,
  brain_id: i64,
  named: &[SubjectKey],
) -> Held<Vec<(String, String)>> {
  let mut pairs = Vec::new();
  for subject in named {
    let own: Option<String> = match subject_id(conn, brain_id, subject).await? {
      Some(id) => {
        sqlx::query_scalar("SELECT key FROM subjects WHERE id = $1")
          .bind(id)
          .fetch_optional(&mut *conn)
          .await?
      }
      None => None,
    };
    pairs.push((subject.kind.clone(), own.unwrap_or_else(|| subject.key.clone())));
  }
  Ok(pairs)
}

/// Each `gone` subject merged into the `standing` one at its place: its links, its further keys, and its
/// description where the standing one has none. Answers how many subjects went and how many links they had.
pub(crate) async fn merge_subjects(
  conn: &mut PgConnection,
  gone: &[i64],
  standing: &[i64],
) -> Held<(i64, i64)> {
  sqlx::query(
    "INSERT INTO memory_subjects (memory_id, subject_id) \
     SELECT link.memory_id, pair.standing FROM memory_subjects link \
     JOIN unnest($1::bigint[], $2::bigint[]) AS pair(gone, standing) ON pair.gone = link.subject_id \
     ON CONFLICT DO NOTHING",
  )
  .bind(gone)
  .bind(standing)
  .execute(&mut *conn)
  .await?;
  let links = sqlx::query("DELETE FROM memory_subjects WHERE subject_id = ANY($1)")
    .bind(gone)
    .execute(&mut *conn)
    .await?;
  sqlx::query(
    "UPDATE subject_keys SET subject_id = pair.standing \
     FROM unnest($1::bigint[], $2::bigint[]) AS pair(gone, standing) WHERE subject_keys.subject_id = pair.gone",
  )
  .bind(gone)
  .bind(standing)
  .execute(&mut *conn)
  .await?;
  sqlx::query(
    "UPDATE subjects standing SET description = taken.description FROM ( \
       SELECT DISTINCT ON (pair.standing) pair.standing, gone.description \
       FROM unnest($1::bigint[], $2::bigint[]) AS pair(gone, standing) JOIN subjects gone ON gone.id = pair.gone \
       WHERE gone.description <> '' ORDER BY pair.standing, gone.created_at, gone.id \
     ) AS taken WHERE standing.id = taken.standing AND standing.description = ''",
  )
  .bind(gone)
  .bind(standing)
  .execute(&mut *conn)
  .await?;
  let subjects = sqlx::query("DELETE FROM subjects WHERE id = ANY($1)")
    .bind(gone)
    .execute(&mut *conn)
    .await?;
  Ok((count(&subjects), count(&links)))
}

/// One `subject.changed` for each of these subjects, in its brain's scope.
pub(crate) async fn publish_changed(conn: &mut PgConnection, ids: &[i64]) -> Held<()> {
  let rows: Vec<SubjectRow> =
    sqlx::query_as(&format!("SELECT {SUBJECT_COLUMNS} FROM subjects WHERE id = ANY($1) ORDER BY id"))
      .bind(ids)
      .fetch_all(&mut *conn)
      .await?;
  for subject in rows.into_iter().map(Subject::from) {
    publish(&mut *conn, "subject.changed", Some(&event_scope(subject.brain_id)), &subject).await?;
  }
  Ok(())
}

/// The subject the type and key name, made with this description where it does not stand yet.
pub(crate) async fn subject_found_or_made(
  conn: &mut PgConnection,
  brain_id: i64,
  named: &SubjectKey,
  description: &str,
  at: i64,
) -> Held<(bool, Subject)> {
  given("type", &named.kind)?;
  given("key", &named.key)?;
  if let Some(id) = subject_id(conn, brain_id, named).await? {
    return Ok((false, subjects_of(conn, brain_id, &[id]).await?.remove(0)));
  }
  let row: SubjectRow = sqlx::query_as(&format!(
    "INSERT INTO subjects (brain_id, type, key, description, created_at) VALUES ($1, $2, $3, $4, $5) \
       RETURNING {SUBJECT_COLUMNS}"
  ))
  .bind(brain_id)
  .bind(&named.kind)
  .bind(&named.key)
  .bind(description)
  .bind(at)
  .fetch_one(&mut *conn)
  .await?;
  let subject = Subject::from(row);
  publish(conn, "subject.created", Some(&event_scope(brain_id)), &subject).await?;
  Ok((true, subject))
}

/// The subjects these ids name, each of the brain, or why one is not.
pub(crate) async fn subjects_of(conn: &mut PgConnection, brain_id: i64, ids: &[i64]) -> Held<Vec<Subject>> {
  if ids.is_empty() {
    return Ok(vec![]);
  }
  let rows: Vec<SubjectRow> = sqlx::query_as(&format!(
    "SELECT {SUBJECT_COLUMNS} FROM subjects WHERE brain_id = $1 AND id = ANY($2) ORDER BY id"
  ))
  .bind(brain_id)
  .bind(ids)
  .fetch_all(&mut *conn)
  .await?;
  for id in ids {
    if !rows.iter().any(|row| row.id == *id) {
      return Err(Fault::BadRequest(format!("Brain {brain_id} has no subject {id}.")));
    }
  }
  Ok(rows.into_iter().map(Subject::from).collect())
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
    if let Some(agent) = &query.agent_key {
      sql.push(" AND agent_key = ").push_bind(agent.clone());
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
      "INSERT INTO brains (kind, account_key, agent_key, name, created_at) VALUES ($1, $2, $3, $4, $5) \
       RETURNING {BRAIN_COLUMNS}"
    ))
    .bind(kind.name())
    .bind(&body.account_key)
    .bind(&body.agent_key)
    .bind(&name)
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
    sqlx::query("DELETE FROM brains WHERE id = $1").bind(brain_id).execute(&mut *tx).await?;
    publish(
      &mut tx,
      "brain.deleted",
      Some(&event_scope(brain_id)),
      &serde_json::json!({ "id": brain_id }),
    )
    .await?;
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
      sqlx::query("DELETE FROM brains WHERE id = $1").bind(brain_id).execute(&mut *tx).await?;
      publish(
        &mut tx,
        "brain.deleted",
        Some(&event_scope(brain_id)),
        &serde_json::json!({ "id": brain_id }),
      )
      .await?;
      held.brains += 1;
      held.memories += memories;
    }
    self.commit(tx).await?;
    Ok(held)
  }

  /// A page of a brain's subjects.
  pub async fn subjects(&self, brain_id: i64, query: &SubjectsQuery) -> Held<Page<Subject>> {
    let limit = limit(query.limit)?;
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let ids: Option<Vec<i64>> = query
      .ids
      .as_deref()
      .map(|value| {
        listed(Some(value))
          .iter()
          .map(|id| id.parse().map_err(|_| Fault::BadRequest(format!("ids names {id:?}, which is no id."))))
          .collect::<Held<Vec<i64>>>()
      })
      .transpose()?;
    let mut sql =
      QueryBuilder::<Postgres>::new(format!("SELECT {SUBJECT_COLUMNS} FROM subjects WHERE brain_id = "));
    sql.push_bind(brain_id);
    if let Some(kind) = &query.kind {
      sql.push(" AND type = ").push_bind(kind.clone());
    }
    if let Some(key) = &query.key {
      sql
        .push(" AND (key = ")
        .push_bind(key.clone())
        .push(" OR id IN (SELECT subject_id FROM subject_keys WHERE brain_id = ")
        .push_bind(brain_id)
        .push(" AND key = ")
        .push_bind(key.clone())
        .push("))");
    }
    if let Some(words) = &query.q {
      // The words a person searches its list by stand anywhere of what the list calls it by.
      let pattern = holding(words);
      sql
        .push(" AND (key ILIKE ")
        .push_bind(pattern.clone())
        .push(
          " OR EXISTS (SELECT 1 FROM subject_keys sk WHERE sk.subject_id = subjects.id AND sk.key ILIKE ",
        )
        .push_bind(pattern.clone())
        .push(")")
        .push(" OR type ILIKE ")
        .push_bind(pattern.clone())
        .push(" OR description ILIKE ")
        .push_bind(pattern.clone())
        .push(
          " OR (SELECT nm.text FROM memories nm JOIN memory_subjects nms ON nms.memory_id = nm.id \
           WHERE nms.subject_id = subjects.id AND nm.type = 'name' AND nm.status = 'active' \
           ORDER BY nm.valid_from DESC, nm.id DESC LIMIT 1) ILIKE ",
        )
        .push_bind(pattern)
        .push(")");
    }
    if let Some(ids) = ids {
      sql.push(" AND id = ANY(").push_bind(ids).push(")");
    }
    if let Some(after) = query.after {
      sql.push(" AND id > ").push_bind(after);
    }
    sql.push(" ORDER BY id LIMIT ").push_bind(limit + 1);
    let rows: Vec<SubjectRow> = sql.build_query_as().fetch_all(&mut *conn).await?;
    Ok(page(rows.into_iter().map(Subject::from).collect(), limit))
  }

  /// A subject added, or the one standing at its type and key with its description set where one is given.
  pub async fn subject_add(&self, brain_id: i64, body: &NewSubject) -> Held<(bool, Subject)> {
    description(&body.description)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let named = SubjectKey {
      kind: body.kind.clone(),
      key: body.key.clone(),
    };
    let (new, mut subject) = subject_found_or_made(&mut tx, brain_id, &named, "", now()).await?;
    if !body.description.is_empty() && subject.description != body.description {
      sqlx::query("UPDATE subjects SET description = $2 WHERE id = $1")
        .bind(subject.id)
        .bind(&body.description)
        .execute(&mut *tx)
        .await?;
      subject.description = body.description.clone();
      if !new {
        publish(&mut tx, "subject.changed", Some(&event_scope(brain_id)), &subject).await?;
      }
    }
    self.commit(tx).await?;
    Ok((new, subject))
  }

  /// One subject.
  pub async fn subject(&self, brain_id: i64, subject_id: i64) -> Held<Subject> {
    let mut conn = self.connection().await?;
    let mut found = subjects_of(&mut conn, brain_id, &[subject_id])
      .await
      .map_err(|_| Fault::NotFound(format!("Brain {brain_id} has no subject {subject_id}.")))?;
    Ok(found.remove(0))
  }

  /// A subject's description changed.
  pub async fn subject_change(
    &self,
    brain_id: i64,
    subject_id: i64,
    body: &SubjectChange,
  ) -> Held<Subject> {
    description(&body.description)?;
    let mut tx = self.begin().await?;
    let row: Option<SubjectRow> = sqlx::query_as(&format!(
      "UPDATE subjects SET description = $3 WHERE brain_id = $1 AND id = $2 RETURNING {SUBJECT_COLUMNS}"
    ))
    .bind(brain_id)
    .bind(subject_id)
    .bind(&body.description)
    .fetch_optional(&mut *tx)
    .await?;
    let subject = Subject::from(
      row.ok_or_else(|| Fault::NotFound(format!("Brain {brain_id} has no subject {subject_id}.")))?,
    );
    publish(&mut tx, "subject.changed", Some(&event_scope(brain_id)), &subject).await?;
    self.commit(tx).await?;
    Ok(subject)
  }

  /// A brain's layers, by position.
  pub async fn layers(&self, brain_id: i64, query: &LayersQuery) -> Held<Page<Layer>> {
    let limit = limit(query.limit)?;
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let mut sql = QueryBuilder::<Postgres>::new(
      "SELECT id, brain_id, name, description, position, created_at FROM layers WHERE brain_id = ",
    );
    sql.push_bind(brain_id);
    if let Some(words) = &query.q {
      let pattern = holding(words);
      sql
        .push(" AND (name ILIKE ")
        .push_bind(pattern.clone())
        .push(" OR description ILIKE ")
        .push_bind(pattern)
        .push(")");
    }
    // The page walks the order the list stands in, position then id, from past the layer last seen.
    if let Some(after) = query.after {
      sql
        .push(" AND (position, id) > (SELECT position, id FROM layers WHERE brain_id = ")
        .push_bind(brain_id)
        .push(" AND id = ")
        .push_bind(after)
        .push(")");
    }
    sql.push(" ORDER BY position, id LIMIT ").push_bind(limit + 1);
    let rows: Vec<LayerRow> = sql.build_query_as().fetch_all(&mut *conn).await?;
    Ok(page(rows.into_iter().map(Layer::from).collect(), limit))
  }

  /// A layer added, or the one standing at its name.
  pub async fn layer_add(&self, brain_id: i64, body: &NewLayer) -> Held<(bool, Layer)> {
    given("name", &body.name)?;
    description(&body.description)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let standing: Option<LayerRow> = sqlx::query_as(
      "SELECT id, brain_id, name, description, position, created_at FROM layers \
       WHERE brain_id = $1 AND name = $2",
    )
    .bind(brain_id)
    .bind(&body.name)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = standing {
      return Ok((false, row.into()));
    }
    let position = match body.position {
      Some(position) => position,
      None => {
        let last: Option<i64> = sqlx::query_scalar("SELECT MAX(position) FROM layers WHERE brain_id = $1")
          .bind(brain_id)
          .fetch_one(&mut *tx)
          .await?;
        last.map_or(0, |last| last + 1)
      }
    };
    let row: LayerRow = sqlx::query_as(
      "INSERT INTO layers (brain_id, name, description, position, created_at) VALUES ($1, $2, $3, $4, $5) \
       RETURNING id, brain_id, name, description, position, created_at",
    )
    .bind(brain_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(position)
    .bind(now())
    .fetch_one(&mut *tx)
    .await?;
    let layer = Layer::from(row);
    publish(&mut tx, "layer.changed", Some(&event_scope(brain_id)), &layer).await?;
    self.commit(tx).await?;
    Ok((true, layer))
  }

  /// One layer.
  pub async fn layer(&self, brain_id: i64, layer_id: i64) -> Held<Layer> {
    layer_of(&mut *self.connection().await?, brain_id, layer_id).await
  }

  /// A layer's description or position changed.
  pub async fn layer_change(&self, brain_id: i64, layer_id: i64, body: &LayerChange) -> Held<Layer> {
    if let Some(words) = &body.description {
      description(words)?;
    }
    let mut tx = self.begin().await?;
    layer_of(&mut tx, brain_id, layer_id).await?;
    let row: LayerRow = sqlx::query_as(
      "UPDATE layers SET description = COALESCE($3, description), position = COALESCE($4, position) \
       WHERE brain_id = $1 AND id = $2 RETURNING id, brain_id, name, description, position, created_at",
    )
    .bind(brain_id)
    .bind(layer_id)
    .bind(&body.description)
    .bind(body.position)
    .fetch_one(&mut *tx)
    .await?;
    let layer = Layer::from(row);
    publish(&mut tx, "layer.changed", Some(&event_scope(brain_id)), &layer).await?;
    self.commit(tx).await?;
    Ok(layer)
  }
}
