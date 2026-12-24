//! The orders that may contradict each other (docs/design.md, 「Order conflict candidates」): the pairs of the
//! owner's live orders a sleep reads, and the live orders answered beside one the owner has just given. Two
//! orders are held to a looser closeness than duplicates are, since opposite orders share a topic and seldom
//! their words.

use std::collections::BTreeSet;

use bmo_brain_client::{DuplicateCandidate, Memory, MemoryStatus, Rules, Source};
use sqlx::PgConnection;

use super::brains::brain_of;
use super::duplicates::{CANDIDATES, CANDIDATES_MOST, Listed};
use super::vectors::{dot, unit};
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::words::{index_words, overlap, stems};
use super::{Held, Store, limit_within};

/// The types an order is written as.
pub(super) const ORDER_TYPES: [&str; 2] = ["rule", "situation"];

/// The types of the subjects an order is about.
const ORDER_SUBJECTS: [&str; 2] = ["person", "room"];

/// The newest orders about a new one's subjects that it is compared with, and the most answered beside it.
const RELATED_READ: i64 = 500;
const RELATED_MOST: usize = 20;

/// Whether two orders about one person or room are on one topic: close in words or in meaning, or with no
/// cosine to tell by, about the same subject alone.
fn on_one_topic(rules: &Rules, words: f64, vector: Option<f64>) -> bool {
  words >= rules.conflict_word_share || vector.is_none_or(|cosine| cosine >= rules.conflict_similarity)
}

impl Store {
  /// The order conflict candidates of a brain, closest first, at most the limit.
  pub async fn conflicts(&self, brain_id: i64, limit: Option<i64>) -> Held<Vec<DuplicateCandidate>> {
    let limit = limit_within(limit, CANDIDATES, CANDIDATES_MOST)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    index_words(&mut tx, brain_id).await?;
    let listed: Vec<Listed> = sqlx::query_as(
      "SELECT subject_id, id, words FROM ( \
         SELECT ms.subject_id, m.id, m.words, \
           ROW_NUMBER() OVER (PARTITION BY ms.subject_id ORDER BY m.id DESC) AS place \
         FROM memory_subjects ms JOIN memories m ON m.id = ms.memory_id JOIN subjects s ON s.id = ms.subject_id \
         WHERE m.brain_id = $1 AND m.status = 'active' AND NOT m.node AND m.held_by IS NULL \
           AND m.type = ANY($2) AND m.labels->>'source' = 'owner' AND s.type = ANY($3) \
       ) ranked WHERE place <= $4 ORDER BY subject_id, id",
    )
    .bind(brain_id)
    .bind(ORDER_TYPES.map(str::to_owned).to_vec())
    .bind(ORDER_SUBJECTS.map(str::to_owned).to_vec())
    .bind(self.rules.duplicate_rows_per_subject.max(2))
    .fetch_all(&mut *tx)
    .await?;
    let mut found = self.pairs_among(listed, |words, vector| on_one_topic(&self.rules, words, vector));
    let apart: BTreeSet<(i64, i64)> = sqlx::query_as(
      "SELECT v.first_id, v.second_id FROM pair_verdicts v JOIN memories m ON m.id = v.first_id \
       WHERE m.brain_id = $1 AND v.verdict = 'apart'",
    )
    .bind(brain_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    found.retain(|pair| !apart.contains(&(pair.first, pair.second)));
    found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let candidates = self.candidates_of(&mut tx, found).await?;
    self.commit(tx).await?;
    Ok(candidates)
  }

  /// The live orders on the topic of one the owner has just given, closest first; none where the row written is
  /// no such order. `judged` are the rows the writer already weighed it against.
  pub(super) async fn related_orders(
    &self,
    written: &Memory,
    source: Source,
    judged: &[i64],
  ) -> Held<Vec<Memory>> {
    let is_order = written.status == MemoryStatus::Active && ORDER_TYPES.contains(&written.kind.as_str());
    if !is_order || source != Source::Owner {
      return Ok(vec![]);
    }
    let mut conn = self.begin().await?;
    let rows = orders_beside(&mut conn, written, judged).await?;
    self.commit(conn).await?;
    if rows.is_empty() {
      return Ok(vec![]);
    }
    // No connection is held while the model is waited for.
    let embedded = self.embed_words(vec![written.text.clone()]).await;
    let mine = embedded.get(&written.text).and_then(|vector| unit(vector));
    let units = self.units_of(&rows.iter().map(|row| row.id).collect::<Vec<_>>());
    let asked = stems(&written.text);
    let mut near: Vec<(f64, MemoryRow)> = rows
      .into_iter()
      .filter_map(|row| {
        let words = overlap(&asked, &stems(&row.text));
        let vector = mine.as_ref().zip(units.get(&row.id)).map(|(a, b)| f64::from(dot(a, b)));
        on_one_topic(&self.rules, words, vector).then(|| (vector.unwrap_or(0.0).max(words), row))
      })
      .collect();
    near.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
    near.truncate(RELATED_MOST);
    let mut conn = self.begin().await?;
    let related = self.members(&mut conn, near.into_iter().map(|(_, row)| row).collect()).await?;
    self.commit(conn).await?;
    Ok(related)
  }
}

/// The newest live orders about a person or a room the written row is about, whatever their source, less that
/// row, the ones judged, and the rows a holder left.
async fn orders_beside(conn: &mut PgConnection, written: &Memory, judged: &[i64]) -> Held<Vec<MemoryRow>> {
  let about: Vec<i64> = written
    .subjects
    .iter()
    .filter(|subject| ORDER_SUBJECTS.contains(&subject.kind.as_str()))
    .map(|subject| subject.id)
    .collect();
  Ok(
    sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' AND NOT node \
       AND held_by IS NULL AND type = ANY($2) AND id <> $3 AND NOT (id = ANY($4)) \
       AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = ANY($5)) \
       ORDER BY id DESC LIMIT {RELATED_READ}"
    ))
    .bind(written.brain_id)
    .bind(ORDER_TYPES.map(str::to_owned).to_vec())
    .bind(written.id)
    .bind(judged)
    .bind(&about)
    .fetch_all(conn)
    .await?,
  )
}
