//! The orders that may contradict each other (docs/design.md, 「Order conflict candidates」): the pairs of the
//! owner's live orders a sleep reads, and the live orders answered beside one the owner has just given. Two
//! orders are held to a looser closeness than duplicates are, since opposite orders share a topic and seldom
//! their words.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{
  ConflictCandidate, ConflictsSettled, Memory, MemoryStatus, Order, Rules, Source, Wording,
};
use sqlx::PgConnection;

use super::brains::brain_of;
use super::duplicates::{CANDIDATES, CANDIDATES_MOST, Listed};
use super::vectors::{cut, dot, row_text, unit};
use super::versions::EARLIER_THAN_LIVE;
use super::words::{index_words, overlap, row_stems};
use super::{Held, Store, limit_within};

/// The types an order is written as.
pub(super) const ORDER_TYPES: [&str; 2] = ["rule", "situation"];

/// The types of the subjects an order is about.
const ORDER_SUBJECTS: [&str; 2] = ["person", "room"];

/// The newest orders about a new one's subjects that it is compared with, and the most answered beside it.
const RELATED_READ: i64 = 500;
const RELATED_MOST: usize = 20;

/// The most wordings an order is answered with: its first and the newest of the others.
const WORDINGS_MOST: usize = 10;

/// Whether two orders about one person or room are on one topic: close in words or in meaning, or with no
/// cosine to tell by, about the same subject alone.
fn on_one_topic(rules: &Rules, words: f64, vector: Option<f64>) -> bool {
  words >= rules.conflict_word_share || vector.is_none_or(|cosine| cosine >= rules.conflict_similarity)
}

impl Store {
  /// The order conflict candidates of a brain, closest first, at most the limit.
  pub async fn conflicts(&self, brain_id: i64, limit: Option<i64>) -> Held<Vec<ConflictCandidate>> {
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
    let settled: BTreeSet<(i64, i64)> = sqlx::query_as(
      "SELECT v.first_id, v.second_id FROM order_verdicts v JOIN memories m ON m.id = v.first_id \
       WHERE m.brain_id = $1",
    )
    .bind(brain_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    found.retain(|pair| !settled.contains(&(pair.first, pair.second)));
    found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let ids: BTreeSet<i64> = found.iter().flat_map(|pair| [pair.first, pair.second]).collect();
    let orders = self.orders_of(&mut tx, brain_id, &ids.into_iter().collect::<Vec<_>>()).await?;
    let candidates = found
      .into_iter()
      .filter_map(|pair| {
        let (one, other) = (orders.get(&pair.first)?, orders.get(&pair.second)?);
        // The one of the lower id is given first where both were given at one moment.
        let (first, second) = if other.given_at < one.given_at { (other, one) } else { (one, other) };
        Some(ConflictCandidate {
          first: first.clone(),
          second: second.clone(),
          subject_ids: pair.subjects,
          vector_similarity: pair.vector,
          word_share: pair.words,
        })
      })
      .collect();
    self.commit(tx).await?;
    Ok(candidates)
  }

  /// The pairs of orders judged alike, answered with how many of them are two rows of this brain.
  pub async fn settle_conflicts(&self, brain_id: i64, body: &ConflictsSettled) -> Held<i64> {
    self.judge_pairs(brain_id, "order_verdicts", &body.pairs, body.verdict.name()).await
  }

  /// These rows as orders, by id: each with its wordings across its versions and the orders merged into it. A
  /// retracted row was never the order, and a row written behind a live one says what held before it.
  async fn orders_of(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    ids: &[i64],
  ) -> Held<BTreeMap<i64, Order>> {
    let worded: Vec<(i64, i64, String)> = sqlx::query_as(
      "WITH RECURSIVE past AS ( \
         SELECT id AS order_id, lineage_id FROM memories WHERE brain_id = $1 AND id = ANY($2) \
         UNION \
         SELECT past.order_id, m.lineage_id FROM past \
           JOIN memories later ON later.lineage_id = past.lineage_id \
           JOIN memories m ON m.superseded_by = later.id \
         WHERE m.brain_id = $1 \
       ) SELECT past.order_id, m.valid_from, m.text FROM past JOIN memories m USING (lineage_id) \
       WHERE m.brain_id = $1 AND m.status <> 'retracted' AND m.reason IS DISTINCT FROM $3 \
       ORDER BY past.order_id, m.valid_from, m.id",
    )
    .bind(brain_id)
    .bind(ids)
    .bind(EARLIER_THAN_LIVE)
    .fetch_all(&mut *conn)
    .await?;
    let mut wordings: BTreeMap<i64, Vec<Wording>> = BTreeMap::new();
    for (order, at, text) in worded {
      let said = wordings.entry(order).or_default();
      if said.last().is_none_or(|last| last.text != text) {
        said.push(Wording { at, text });
      }
    }
    let mut orders = BTreeMap::new();
    for memory in self.members_of(conn, ids).await? {
      let Some(mut wordings) = wordings.remove(&memory.id) else {
        continue;
      };
      let given_at = wordings.first().map_or(memory.valid_from, |first| first.at);
      let passed_over = wordings.len().saturating_sub(WORDINGS_MOST);
      wordings.drain(1..1 + passed_over);
      let order = Order {
        memory,
        given_at,
        wordings,
      };
      orders.insert(order.memory.id, order);
    }
    Ok(orders)
  }

  /// The live orders on the topic of one the owner has just given, closest first; none where the row written is
  /// no such order. `judged` are the rows the writer already weighed it against.
  pub(super) async fn related_orders(
    &self,
    written: &Memory,
    source: Source,
    judged: &[i64],
  ) -> Held<Vec<Order>> {
    let is_order = written.status == MemoryStatus::Active && ORDER_TYPES.contains(&written.kind.as_str());
    if !is_order || source != Source::Owner {
      return Ok(vec![]);
    }
    let mut conn = self.begin().await?;
    index_words(&mut conn, written.brain_id).await?;
    let rows = orders_beside(&mut conn, written, judged).await?;
    self.commit(conn).await?;
    if rows.is_empty() {
      return Ok(vec![]);
    }
    let condition = written.recall_condition.as_deref();
    // No connection is held while the model is waited for.
    let mine = self.embed_row(&written.text, condition).await;
    let units = self.units_of(&rows.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    let asked = row_stems(&written.text, condition);
    let mut near: Vec<(f64, i64)> = rows
      .into_iter()
      .filter_map(|(id, words)| {
        let words = overlap(&asked, &words.into_iter().collect());
        let vector = mine.as_ref().zip(units.get(&id)).map(|(a, b)| f64::from(dot(a, b)));
        on_one_topic(&self.rules, words, vector).then(|| (vector.unwrap_or(0.0).max(words), id))
      })
      .collect();
    near.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    near.truncate(RELATED_MOST);
    let ids: Vec<i64> = near.into_iter().map(|(_, id)| id).collect();
    let mut conn = self.begin().await?;
    let mut orders = self.orders_of(&mut conn, written.brain_id, &ids).await?;
    self.commit(conn).await?;
    Ok(ids.iter().filter_map(|id| orders.remove(id)).collect())
  }

  /// The unit vector of a row not embedded yet, made of what its kept one will be; none where no model answers.
  async fn embed_row(&self, text: &str, condition: Option<&str>) -> Option<Vec<f32>> {
    let most = self.vectors.config.as_ref()?.max_tokens as f64;
    let embedded = self.embed_words(vec![cut(&row_text(text, condition), most)]).await;
    embedded.values().next().and_then(|vector| unit(vector))
  }
}

/// The newest live orders about a person or a room the written row is about, whatever their source, less that
/// row, the ones judged, and the rows a holder left: each one's id and its stems.
async fn orders_beside(
  conn: &mut PgConnection,
  written: &Memory,
  judged: &[i64],
) -> Held<Vec<(i64, Vec<String>)>> {
  let about: Vec<i64> = written
    .subjects
    .iter()
    .filter(|subject| ORDER_SUBJECTS.contains(&subject.kind.as_str()))
    .map(|subject| subject.id)
    .collect();
  Ok(
    sqlx::query_as(&format!(
      "SELECT id, COALESCE(words, '{{}}') FROM memories WHERE brain_id = $1 AND status = 'active' AND NOT node \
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
