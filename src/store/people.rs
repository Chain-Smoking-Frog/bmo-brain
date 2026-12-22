//! A person's keys joined in every brain (docs/boundary-api.md, 「Joining a person's keys」): the person subjects
//! under any of them become one, found by each.

use std::collections::{BTreeSet, HashSet};

use bmo_brain_client::{JoinedRows, PersonJoin};

use super::brains::given;
use super::orgs::PERSON;
use super::subjects::{merge_subjects, publish_changed};
use super::{Fault, Held, Store};

/// The most keys one join names.
const KEYS_MOST: usize = 50;

fn keys_rule(keys: &[String]) -> Held<()> {
  if keys.len() < 2 || keys.len() > KEYS_MOST {
    return Err(Fault::BadRequest(format!("keys holds {}; a join names 2 to {KEYS_MOST}.", keys.len())));
  }
  let mut seen = HashSet::new();
  for key in keys {
    given("keys", key)?;
    if !seen.insert(key) {
      return Err(Fault::BadRequest(format!("keys names {key:?} twice.")));
    }
  }
  Ok(())
}

impl Store {
  /// The keys made one person's in every brain that knows one of them, each brain whose subject changed told;
  /// zeros where nothing was left to join.
  pub async fn person_join(&self, body: &PersonJoin) -> Held<JoinedRows> {
    keys_rule(&body.keys)?;
    let mut tx = self.begin().await?;
    // Brain by brain, the subject that stands ahead: the one under the first key, else the oldest.
    let found: Vec<(i64, i64, String)> = sqlx::query_as(
      "SELECT s.brain_id, s.id, s.key FROM subjects s WHERE s.type = $1 AND (s.key = ANY($2) \
         OR s.id IN (SELECT subject_id FROM subject_keys WHERE type = $1 AND key = ANY($2))) \
       ORDER BY s.brain_id, (s.key = $3 \
         OR s.id IN (SELECT subject_id FROM subject_keys WHERE type = $1 AND key = $3)) DESC, s.created_at, s.id \
       FOR UPDATE",
    )
    .bind(PERSON)
    .bind(&body.keys)
    .bind(&body.keys[0])
    .fetch_all(&mut *tx)
    .await?;

    // The subjects that go with the one each merges into, and the keys each standing one is to be found by: the
    // call's, and the own key of every subject merged into it.
    let (mut gone, mut into) = (Vec::new(), Vec::new());
    let (mut holders, mut keys) = (Vec::new(), Vec::new());
    let mut ahead: Option<(i64, i64)> = None;
    for (brain_id, id, key) in found {
      match ahead {
        Some((brain, standing)) if brain == brain_id => {
          gone.push(id);
          into.push(standing);
          holders.push(standing);
          keys.push(key);
        }
        _ => {
          ahead = Some((brain_id, id));
          for key in &body.keys {
            holders.push(id);
            keys.push(key.clone());
          }
        }
      }
    }
    let (subjects, subject_links) = merge_subjects(&mut tx, &gone, &into).await?;
    let recorded: Vec<i64> = sqlx::query_scalar(
      "INSERT INTO subject_keys (subject_id, brain_id, type, key) \
       SELECT s.id, s.brain_id, s.type, named.key FROM UNNEST($1::bigint[], $2::text[]) AS named (id, key) \
       JOIN subjects s ON s.id = named.id WHERE named.key <> s.key \
       ON CONFLICT DO NOTHING RETURNING subject_id",
    )
    .bind(&holders)
    .bind(&keys)
    .fetch_all(&mut *tx)
    .await?;
    let joined = JoinedRows {
      subjects,
      subject_links,
      keys: i64::try_from(recorded.len()).unwrap_or(i64::MAX),
    };
    let changed: Vec<i64> = into.into_iter().chain(recorded).collect::<BTreeSet<_>>().into_iter().collect();
    publish_changed(&mut tx, &changed).await?;
    self.commit(tx).await?;
    Ok(joined)
  }
}
