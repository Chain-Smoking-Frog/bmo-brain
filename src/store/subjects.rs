//! A brain's subjects: what its memories are about, each by one key and the further keys joined to it
//! (docs/design.md, 「Subjects」).

use bmo_brain_client::{NewSubject, Page, Subject, SubjectChange, SubjectKey, SubjectsQuery};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};

use super::brains::{brain_of, description, event_scope, given};
use super::{Fault, Held, Store, count, holding, limit, listed, now, page, publish};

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
}
