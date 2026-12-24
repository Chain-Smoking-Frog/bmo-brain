//! The duplicate candidates a sleep reads (docs/design.md, 「Duplicate candidates」): the pairs of live rows about
//! one subject that stand close in meaning or in words, each with its reasons, after the pairs a tending left open
//! and without those it judged apart.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::DuplicateCandidate;
use sqlx::PgConnection;

use super::brains::brain_of;
use super::conflicts::REOPENED;
use super::vectors::dot;
use super::words::{index_words, overlap};
use super::{Held, Store, UNCOMPARED, limit_within, rows_of};

/// How many candidates a reading answers where the ask names no limit, and at most.
pub(super) const CANDIDATES: i64 = 50;
pub(super) const CANDIDATES_MOST: i64 = 500;

/// A judged pair: its two ids, the verdict, and each row's stems.
pub(super) type Verdict = (i64, i64, String, Option<Vec<String>>, Option<Vec<String>>);

/// A live row as one of its subjects lists it: the subject's id, the row's, and the row's stems.
pub(super) type Listed = (i64, i64, Option<Vec<String>>);

/// A pair found: the two rows' ids, the older first, with the closeness that made it a candidate.
pub(super) struct Found {
  /// Whether its verdict left it to be judged: open by a tending, or reopened by a change to one of two orders.
  pub(super) open: bool,
  pub(super) first: i64,
  pub(super) second: i64,
  pub(super) subjects: Vec<i64>,
  pub(super) vector: Option<f64>,
  pub(super) words: f64,
}

impl Found {
  /// How close the pair stands: the greater of its cosine and its word overlap.
  fn closeness(&self) -> f64 {
    self.vector.unwrap_or(0.0).max(self.words)
  }
}

impl Store {
  /// The duplicate candidates of a brain, closest first, at most the limit.
  pub async fn duplicates(&self, brain_id: i64, limit: Option<i64>) -> Held<Vec<DuplicateCandidate>> {
    let limit = limit_within(limit, CANDIDATES, CANDIDATES_MOST)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let mut found = self.pairs(&mut tx, brain_id).await?;
    self.apply_verdicts(&mut tx, brain_id, &mut found).await?;
    found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let candidates = self.candidates_of(&mut tx, found).await?;
    self.commit(tx).await?;
    Ok(candidates)
  }

  /// The pairs found as the candidates a reading answers, in their order.
  async fn candidates_of(
    &self,
    conn: &mut PgConnection,
    found: Vec<Found>,
  ) -> Held<Vec<DuplicateCandidate>> {
    let wanted: Vec<i64> = found
      .iter()
      .flat_map(|pair| [pair.first, pair.second])
      .collect::<BTreeSet<_>>()
      .into_iter()
      .collect();
    let rows = rows_of(&mut *conn, &wanted).await?;
    let members: BTreeMap<i64, bmo_brain_client::Memory> =
      self.members(conn, rows).await?.into_iter().map(|memory| (memory.id, memory)).collect();
    Ok(
      found
        .into_iter()
        .filter_map(|pair| {
          Some(DuplicateCandidate {
            first: members.get(&pair.first)?.clone(),
            second: members.get(&pair.second)?.clone(),
            subject_ids: pair.subjects,
            vector_similarity: pair.vector,
            word_share: pair.words,
            open: pair.open,
          })
        })
        .collect(),
    )
  }

  /// The pairs judged to say two different things, answered with how many of them are two rows of this brain.
  pub async fn judge_apart(&self, brain_id: i64, pairs: &[[i64; 2]]) -> Held<i64> {
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let judged = self.judge_pairs(&mut tx, brain_id, "pair_verdicts", pairs, "apart").await?;
    self.commit(tx).await?;
    Ok(judged)
  }

  /// A verdict kept in its table for each pair that is two rows of this brain, over any it had, the lower id
  /// first; how many were.
  pub(super) async fn judge_pairs(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    table: &'static str,
    pairs: &[[i64; 2]],
    verdict: &str,
  ) -> Held<i64> {
    let (first, second): (Vec<i64>, Vec<i64>) = pairs.iter().map(|[a, b]| (*a.min(b), *a.max(b))).unzip();
    let judged = sqlx::query(&format!(
      "INSERT INTO {table} (first_id, second_id, verdict) \
       SELECT DISTINCT p.first_id, p.second_id, $4 FROM UNNEST($2::bigint[], $3::bigint[]) \
         AS p(first_id, second_id) \
       JOIN memories a ON a.id = p.first_id AND a.brain_id = $1 \
       JOIN memories b ON b.id = p.second_id AND b.brain_id = $1 \
       WHERE p.first_id < p.second_id \
       ON CONFLICT (first_id, second_id) DO UPDATE SET verdict = EXCLUDED.verdict"
    ))
    .bind(brain_id)
    .bind(first)
    .bind(second)
    .bind(verdict)
    .execute(conn)
    .await?;
    Ok(i64::try_from(judged.rows_affected()).unwrap_or(i64::MAX))
  }

  /// Every pair's two ids, closest first.
  pub(super) async fn duplicate_pairs(&self, brain_id: i64) -> Held<Vec<(i64, i64)>> {
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let found = self.pairs(&mut tx, brain_id).await?;
    self.commit(tx).await?;
    Ok(found.into_iter().map(|pair| (pair.first, pair.second)).collect())
  }

  /// The pairs a tending judged apart left out, and those it left open put first, whatever subjects they share.
  async fn apply_verdicts(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    found: &mut Vec<Found>,
  ) -> Held<()> {
    let verdicts: Vec<Verdict> = sqlx::query_as(
      "SELECT v.first_id, v.second_id, v.verdict, a.words, b.words FROM pair_verdicts v \
       JOIN memories a ON a.id = v.first_id JOIN memories b ON b.id = v.second_id \
       WHERE a.brain_id = $1 AND a.status = 'active' AND b.status = 'active'",
    )
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
    let judged: BTreeSet<(i64, i64)> = verdicts.iter().map(|row| (row.0, row.1)).collect();
    found.retain(|pair| !judged.contains(&(pair.first, pair.second)));
    let open: Vec<_> = verdicts.into_iter().filter(|row| row.2 == "open").collect();
    let mut ahead = self.pairs_judged(conn, open, None).await?;
    ahead.append(found);
    *found = ahead;
    Ok(())
  }

  /// Judged pairs as pairs found, closest first, marked `open` by a verdict that leaves them to be judged, each
  /// with the subjects the two share, of the types named where any are.
  pub(super) async fn pairs_judged(
    &self,
    conn: &mut PgConnection,
    judged: Vec<Verdict>,
    subject_types: Option<&[&str]>,
  ) -> Held<Vec<Found>> {
    let ids: Vec<i64> = judged.iter().flat_map(|row| [row.0, row.1]).collect();
    let units = self.units_of(&ids);
    let shared: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT ms.memory_id, ms.subject_id FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
       WHERE ms.memory_id = ANY($1) AND ($2::text[] IS NULL OR s.type = ANY($2)) ORDER BY ms.subject_id",
    )
    .bind(&ids)
    .bind(subject_types.map(|types| types.iter().map(|kind| (*kind).to_owned()).collect::<Vec<_>>()))
    .fetch_all(conn)
    .await?;
    let about = |id: i64| -> BTreeSet<i64> {
      shared.iter().filter(|(memory, _)| *memory == id).map(|(_, subject)| *subject).collect()
    };
    let mut found: Vec<Found> = judged
      .into_iter()
      .map(|(first, second, verdict, a, b)| {
        let stems = |words: Option<Vec<String>>| words.unwrap_or_default().into_iter().collect();
        Found {
          open: ["open", REOPENED].contains(&verdict.as_str()),
          first,
          second,
          subjects: about(first).intersection(&about(second)).copied().collect(),
          vector: units.get(&first).zip(units.get(&second)).map(|(a, b)| f64::from(dot(a, b))),
          words: overlap(&stems(a), &stems(b)),
        }
      })
      .collect();
    found.sort_by(|a, b| b.closeness().total_cmp(&a.closeness()).then(a.first.cmp(&b.first)));
    Ok(found)
  }

  async fn pairs(&self, conn: &mut PgConnection, brain_id: i64) -> Held<Vec<Found>> {
    let rules = &self.rules;
    let per_subject = rules.duplicate_rows_per_subject.max(2);
    index_words(&mut *conn, brain_id).await?;

    // Each subject's live rows, the newest first and at most the bound, with their stems.
    let listed: Vec<Listed> = sqlx::query_as(
      "SELECT subject_id, id, words FROM ( \
         SELECT ms.subject_id, m.id, m.words, \
           ROW_NUMBER() OVER (PARTITION BY ms.subject_id ORDER BY m.id DESC) AS place \
         FROM memory_subjects ms JOIN memories m ON m.id = ms.memory_id \
         WHERE m.brain_id = $1 AND m.status = 'active' AND NOT m.node AND NOT (m.type = ANY($2)) \
       ) ranked WHERE place <= $3 ORDER BY subject_id, id",
    )
    .bind(brain_id)
    .bind(UNCOMPARED.map(str::to_owned).to_vec())
    .bind(per_subject)
    .fetch_all(conn)
    .await?;
    Ok(self.pairs_among(listed, |words, vector| {
      words >= rules.duplicate_word_share
        || vector.is_some_and(|cosine| cosine >= rules.duplicate_similarity)
    }))
  }

  /// The pairs of the rows listed under one subject whose word overlap and cosine, none where either row has no
  /// vector, are close, closest first.
  pub(super) fn pairs_among(
    &self,
    listed: Vec<Listed>,
    close: impl Fn(f64, Option<f64>) -> bool,
  ) -> Vec<Found> {
    let mut by_subject: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    let mut stems_of: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    for (subject, id, words) in listed {
      by_subject.entry(subject).or_default().push(id);
      stems_of.entry(id).or_insert_with(|| words.unwrap_or_default().into_iter().collect());
    }
    let ids: Vec<i64> = stems_of.keys().copied().collect();
    let units = self.units_of(&ids);

    // Every pair within a subject, once, the subjects it shares gathered as it is met again.
    let mut pairs: BTreeMap<(i64, i64), Found> = BTreeMap::new();
    for (subject, rows) in &by_subject {
      for (place, first) in rows.iter().enumerate() {
        for second in &rows[place + 1..] {
          let key = ((*first).min(*second), (*first).max(*second));
          if let Some(found) = pairs.get_mut(&key) {
            found.subjects.push(*subject);
            continue;
          }
          let words = match (stems_of.get(&key.0), stems_of.get(&key.1)) {
            (Some(a), Some(b)) => overlap(a, b),
            _ => 0.0,
          };
          let vector = match (units.get(&key.0), units.get(&key.1)) {
            (Some(a), Some(b)) => Some(f64::from(dot(a, b))),
            _ => None,
          };
          if close(words, vector) {
            pairs.insert(
              key,
              Found {
                open: false,
                first: key.0,
                second: key.1,
                subjects: vec![*subject],
                vector,
                words,
              },
            );
          }
        }
      }
    }
    let mut found: Vec<Found> = pairs.into_values().collect();
    found.sort_by(|a, b| {
      b.closeness()
        .partial_cmp(&a.closeness())
        .unwrap_or(std::cmp::Ordering::Equal)
        .then(a.first.cmp(&b.first))
        .then(a.second.cmp(&b.second))
    });
    found
  }
}
