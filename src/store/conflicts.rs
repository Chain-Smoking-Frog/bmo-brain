//! The orders that may contradict each other (docs/design.md, 「Order conflict candidates」): the pairs of the
//! owner's live orders a sleep reads, and the live orders answered beside one the owner has just given. Two
//! orders are held to a looser closeness than duplicates are, since opposite orders share a topic and seldom
//! their words.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{
  ConflictCandidate, ConflictsQuery, ConflictsSettled, Memory, MemoryStatus, Order, OrderVerdict, Rules,
  Source, Wording,
};
use sqlx::{FromRow, PgConnection};

use super::brains::brain_of;
use super::duplicates::{CANDIDATES, CANDIDATES_MOST, Found, Listed, Verdict};
use super::nodes::{folded, hold_brain};
use super::vectors::{cut, dot, unit};
use super::versions::EARLIER_THAN_LIVE;
use super::words::{index_words, overlap, stems};
use super::{Fault, Held, Store, limit_within};

/// The types an order is written as.
pub(super) const ORDER_TYPES: [&str; 2] = ["rule", "situation"];

/// The types of the subjects an order is about.
const ORDER_SUBJECTS: [&str; 2] = ["person", "room"];

/// The verdict of a pair its owner was told of and one of whose orders has changed since; no caller gives it.
pub(super) const REOPENED: &str = "reopened";

/// The newest orders about a new one's subjects that it is compared with, and the most answered beside it.
const RELATED_READ: i64 = 500;
const RELATED_MOST: usize = 20;

/// The lineages behind each of the rows `$2` of the brain `$1`: its own, and those of every row merged into it.
const PAST: &str = "WITH RECURSIVE past AS ( \
     SELECT id AS order_id, lineage_id FROM memories WHERE brain_id = $1 AND id = ANY($2) \
     UNION \
     SELECT past.order_id, m.lineage_id FROM past \
       JOIN memories later ON later.lineage_id = past.lineage_id \
       JOIN memories m ON m.superseded_by = later.id \
     WHERE m.brain_id = $1 \
   )";

/// The most wordings an order is answered with: its first and the newest of the others.
const WORDINGS_MOST: usize = 10;

/// Whether two orders about one person or room are on one topic: close in words or in meaning, or with no
/// cosine to tell by, about the same subject alone.
fn on_one_topic(rules: &Rules, words: f64, vector: Option<f64>) -> bool {
  words >= rules.conflict_word_share || vector.is_none_or(|cosine| cosine >= rules.conflict_similarity)
}

impl Store {
  /// The order conflict candidates of a brain, the reopened first and then closest first, or the pairs settled by
  /// the verdict named; at most the limit.
  pub async fn conflicts(&self, brain_id: i64, query: &ConflictsQuery) -> Held<Vec<ConflictCandidate>> {
    let limit = limit_within(query.limit, CANDIDATES, CANDIDATES_MOST)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    index_words(&mut tx, brain_id).await?;
    let judged = orders_judged(&mut tx, brain_id).await?;
    let mut found = match query.verdict {
      Some(verdict) => {
        let settled = judged.into_iter().filter(|row| row.2 == verdict.name()).collect();
        self.pairs_judged(&mut tx, settled, Some(&ORDER_SUBJECTS)).await?
      }
      None => self.orders_to_judge(&mut tx, brain_id, judged).await?,
    };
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
          reopened: pair.open,
        })
      })
      .collect();
    self.commit(tx).await?;
    Ok(candidates)
  }

  /// The reopened pairs, whatever their closeness and source, then the owner's orders on one topic that no verdict
  /// settles.
  async fn orders_to_judge(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    judged: Vec<Verdict>,
  ) -> Held<Vec<Found>> {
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
    .fetch_all(&mut *conn)
    .await?;
    let mut fresh = self.pairs_among(listed, |words, vector| on_one_topic(&self.rules, words, vector));
    let known: BTreeSet<(i64, i64)> = judged.iter().map(|row| (row.0, row.1)).collect();
    fresh.retain(|pair| !known.contains(&(pair.first, pair.second)));
    let reopened = judged.into_iter().filter(|row| row.2 == REOPENED).collect();
    let mut found = self.pairs_judged(conn, reopened, Some(&ORDER_SUBJECTS)).await?;
    found.append(&mut fresh);
    Ok(found)
  }

  /// The pairs of orders judged alike, answered with how many of them are two rows of this brain. A pair is `told`
  /// only where both of its orders are live and one is held back or fixed: two left as they are would stand settled
  /// and unseen, and so would the order that follows a closed one.
  pub async fn settle_conflicts(&self, brain_id: i64, body: &ConflictsSettled) -> Held<i64> {
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    brain_of(&mut tx, brain_id).await?;
    if body.verdict == OrderVerdict::Told {
      told_of(&mut tx, brain_id, &body.pairs).await?;
    }
    let judged = self
      .judge_pairs(&mut tx, brain_id, "order_verdicts", &body.pairs, body.verdict.name())
      .await?;
    self.commit(tx).await?;
    Ok(judged)
  }

  /// These rows as orders, by id: each with its wordings across its versions and the orders merged into it. A row
  /// of another type or a retracted one was never the order, and one written behind a live one says what held
  /// before it.
  async fn orders_of(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    ids: &[i64],
  ) -> Held<BTreeMap<i64, Order>> {
    let worded: Vec<(i64, i64, i64, String)> = sqlx::query_as(&format!(
      "{PAST} SELECT past.order_id, m.valid_from, m.created_at, m.text FROM past JOIN memories m USING (lineage_id) \
       WHERE m.brain_id = $1 AND m.type = ANY($4) AND m.status <> 'retracted' AND m.reason IS DISTINCT FROM $3 \
       ORDER BY past.order_id, m.valid_from, m.id"
    ))
    .bind(brain_id)
    .bind(ids)
    .bind(EARLIER_THAN_LIVE)
    .bind(ORDER_TYPES.map(str::to_owned).to_vec())
    .fetch_all(&mut *conn)
    .await?;
    let mut wordings: BTreeMap<i64, Vec<Wording>> = BTreeMap::new();
    for (order, at, written_at, text) in worded {
      let said = wordings.entry(order).or_default();
      if said.last().is_none_or(|last| last.text != text) {
        said.push(Wording {
          at,
          written_at,
          text,
        });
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
    // No connection is held while the model is waited for.
    let mine = self.embed_row(&written.text).await;
    let units = self.units_of(&rows.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    let asked = stems(&written.text);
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
  async fn embed_row(&self, text: &str) -> Option<Vec<f32>> {
    let most = self.vectors.config.as_ref()?.max_tokens as f64;
    let embedded = self.embed_words(vec![cut(text, most)]).await;
    embedded.values().next().and_then(|vector| unit(vector))
  }
}

/// What a row says and of what, as `said` makes it.
pub(super) struct Said {
  kind: String,
  text: String,
  calls: BTreeSet<String>,
  conditions: BTreeSet<String>,
  subjects: BTreeSet<i64>,
}

impl Said {
  /// Whether two rows say one thing: the same words of one type about the same subjects, called alike.
  /// They are where a situation or condition of one is said as one of the other's is, or where neither is tied to a
  /// situation and one holds no condition: a file written since the ties holds none of a row's condition of before.
  pub(super) fn same(&self, other: &Said) -> bool {
    let untied = self.calls.is_empty() && other.calls.is_empty();
    let one_unconditioned = self.conditions.is_empty() || other.conditions.is_empty();
    let called_alike =
      untied && one_unconditioned || self.ways().any(|way| other.ways().any(|its| its == way));
    self.kind == other.kind && self.text == other.text && self.subjects == other.subjects && called_alike
  }

  /// Each way a situation or a condition of the row is said.
  fn ways(&self) -> impl Iterator<Item = &String> {
    self.calls.iter().chain(&self.conditions)
  }
}

/// What a row says and of what, to be compared with another's: its type, the order types being one; its text, each
/// run of whitespace one space and none at the ends; the ways the situations that call it are said and its
/// conditions in words, folded; and its subjects' ids.
pub(super) fn said<'a>(
  kind: &str,
  text: &str,
  calls: impl IntoIterator<Item = &'a str>,
  conditions: impl IntoIterator<Item = &'a str>,
  subjects: impl IntoIterator<Item = i64>,
) -> Said {
  let kind = if ORDER_TYPES.contains(&kind) { ORDER_TYPES[0] } else { kind };
  Said {
    kind: kind.to_owned(),
    text: text.split_whitespace().collect::<Vec<_>>().join(" "),
    calls: folded_ways(calls),
    conditions: folded_ways(conditions),
    subjects: subjects.into_iter().collect(),
  }
}

/// These ways of saying when, folded, those of no words left out.
fn folded_ways<'a>(ways: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
  ways.into_iter().map(folded).filter(|words| !words.is_empty()).collect()
}

/// A row's words as `SAID` reads them.
#[derive(FromRow)]
struct SaidRow {
  id: i64,
  key: Option<String>,
  #[sqlx(rename = "type")]
  kind: String,
  text: String,
  calls: Vec<String>,
  conditions: Vec<String>,
  subjects: Vec<i64>,
}

impl SaidRow {
  fn said(self) -> Said {
    let calls = self.calls.iter().map(String::as_str);
    let conditions = self.conditions.iter().map(String::as_str);
    said(&self.kind, &self.text, calls, conditions, self.subjects)
  }
}

/// What a query reads of a row's words. What calls it are the ways its situations are said, the one of every turn and
/// those a move tied aside; its condition is the one it held before its ties.
const SAID: &str = "m.id, m.key, m.type, m.text, \
  ARRAY(SELECT p.text FROM memory_links l JOIN memories n ON n.id = l.node_id \
      JOIN node_phrasings p ON p.node_id = n.id \
      WHERE l.memory_id = m.id AND l.relation = 'calls' AND NOT l.moved AND n.type = 'situation' \
        AND n.key IS DISTINCT FROM 'node:always') AS calls, \
  ARRAY(SELECT c.recall_condition FROM retired_conditions c \
      WHERE c.memory_id = m.id AND c.recall_condition IS NOT NULL) AS conditions, \
  ARRAY(SELECT subject_id FROM memory_subjects WHERE memory_id = m.id) AS subjects";

/// The orders a brain holds back.
const HELD: &str = "m.brain_id = $1 AND m.status = 'pending' AND m.pending_by IS NOT NULL";

/// What a row says.
pub(super) async fn said_by(conn: &mut PgConnection, id: i64) -> Held<Said> {
  let row: SaidRow = sqlx::query_as(&format!("SELECT {SAID} FROM memories m WHERE m.id = $1"))
    .bind(id)
    .fetch_one(conn)
    .await?;
  Ok(row.said())
}

/// What the orders a brain holds back say, and all they said before, in every version and every row merged in.
pub(super) async fn held_wordings(conn: &mut PgConnection, brain_id: i64) -> Held<Vec<Said>> {
  let held: Vec<i64> = sqlx::query_scalar(&format!("SELECT m.id FROM memories m WHERE {HELD}"))
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
  let rows: Vec<SaidRow> = sqlx::query_as(&format!(
    "{PAST} SELECT {SAID} FROM past JOIN memories m USING (lineage_id) WHERE m.brain_id = $1"
  ))
  .bind(brain_id)
  .bind(held)
  .fetch_all(conn)
  .await?;
  Ok(rows.into_iter().map(SaidRow::said).collect())
}

/// The held back order that says these words, whatever others said before; the oldest row where several do. One
/// whose key is among `orders` says what stands there, which a brain file being read in words it as.
pub(super) async fn held_saying(
  conn: &mut PgConnection,
  brain_id: i64,
  words: &Said,
  orders: &BTreeMap<String, Said>,
) -> Held<Option<i64>> {
  let rows: Vec<SaidRow> =
    sqlx::query_as(&format!("SELECT {SAID} FROM memories m WHERE {HELD} ORDER BY m.id"))
      .bind(brain_id)
      .fetch_all(conn)
      .await?;
  for row in rows {
    let id = row.id;
    let anew = row.key.as_ref().and_then(|key| orders.get(key));
    if anew.unwrap_or(&row.said()).same(words) {
      return Ok(Some(id));
    }
  }
  Ok(None)
}

/// The pairs of a brain's live orders that hold a verdict.
async fn orders_judged(conn: &mut PgConnection, brain_id: i64) -> Held<Vec<Verdict>> {
  Ok(
    sqlx::query_as(
      "SELECT v.first_id, v.second_id, v.verdict, a.words, b.words FROM order_verdicts v \
       JOIN memories a ON a.id = v.first_id JOIN memories b ON b.id = v.second_id \
       WHERE a.brain_id = $1 AND a.status = 'active' AND b.status = 'active' \
         AND a.type = ANY($2) AND b.type = ANY($2)",
    )
    .bind(brain_id)
    .bind(ORDER_TYPES.map(str::to_owned).to_vec())
    .fetch_all(conn)
    .await?,
  )
}

/// Refuses the pairs where one is two rows of the brain, either of them no longer live or neither held back nor
/// fixed. The rows stay locked, so no approval passes between this reading and the verdict; the lock lets a verdict
/// that names them be written.
async fn told_of(conn: &mut PgConnection, brain_id: i64, pairs: &[[i64; 2]]) -> Held<()> {
  let rows: Vec<(i64, bool, String, Option<i64>)> = sqlx::query_as(
    "SELECT id, fixed OR (status = 'pending' AND pending_by IS NOT NULL), status, superseded_by FROM memories \
     WHERE brain_id = $1 AND id = ANY($2) ORDER BY id FOR NO KEY UPDATE",
  )
  .bind(brain_id)
  .bind(pairs.as_flattened())
  .fetch_all(conn)
  .await?;
  let rows: BTreeMap<i64, _> = rows.into_iter().map(|row| (row.0, row)).collect();
  for [one, other] in pairs {
    let (Some(first), Some(second)) = (rows.get(one), rows.get(other)) else {
      continue;
    };
    if one == other {
      continue;
    }
    for (id, _, status, follower) in [first, second] {
      if !["active", "pending"].contains(&status.as_str()) {
        let followed = follower.map_or(String::new(), |by| format!(", followed by memory {by}"));
        return Err(Fault::Conflict(format!(
          "Memory {id} is {status}{followed}; a pair is told only while both its orders are live."
        )));
      }
    }
    if !first.1 && !second.1 {
      return Err(Fault::Conflict(format!(
        "Neither memory {one} nor memory {other} is held back or fixed; hold one back before the pair is told."
      )));
    }
  }
  Ok(())
}

/// The pairs of a row its owner was told of, to be judged again: what settled them, a hold or a fix, is lifted.
pub(super) async fn reopen(conn: &mut PgConnection, id: i64) -> Held<()> {
  sqlx::query(
    "UPDATE order_verdicts SET verdict = $2 WHERE verdict = 'told' AND (first_id = $1 OR second_id = $1)",
  )
  .bind(id)
  .bind(REOPENED)
  .execute(conn)
  .await?;
  Ok(())
}

/// The pairs of the rows a new row follows that were told of or reopened, reopened with the new row in their place.
/// A pair with an order still held back is read by no list until that order is approved.
pub(super) async fn reopen_as(conn: &mut PgConnection, from: &[i64], id: i64) -> Held<()> {
  sqlx::query(
    "INSERT INTO order_verdicts (first_id, second_id, verdict) \
     SELECT DISTINCT p.other, $2, $3 FROM ( \
       SELECT CASE WHEN first_id = ANY($1) THEN second_id ELSE first_id END AS other FROM order_verdicts \
       WHERE verdict IN ('told', $3) AND (first_id = ANY($1) OR second_id = ANY($1)) \
     ) p WHERE NOT (p.other = ANY($1))",
  )
  .bind(from)
  .bind(id)
  .bind(REOPENED)
  .execute(conn)
  .await?;
  Ok(())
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
