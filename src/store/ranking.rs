//! Which of the rows a turn reaches are taken, and in what order (docs/design.md, 「Recall」 and 「Use」): each
//! weighed against the cues, given its activation, ranked again where a reranker is named, and picked for
//! difference.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use bmo_brain_client::Memory;
use sqlx::PgConnection;

use super::cues::{Cues, holds};
use super::matching::UNTIED;
use super::reading::{Offering, Reading};
use super::rerank::{Turn, before_cliff};
use super::rules::Rules;
use super::spread::Walk;
use super::vectors::row_text;
use super::words::{overlap, row_stems};
use super::{Held, Store};
use tokio::time::Instant;

pub(super) const DAY_MS: f64 = 86_400_000.0;

/// A row as recall weighs it: its stems, its relevance to the turn, and whether the turn says its recall
/// condition or a cue reaches it.
pub(super) struct Weighed {
  pub(super) memory: Memory,
  pub(super) stems: Arc<BTreeSet<String>>,
  pub(super) relevance: f64,
  pub(super) reached: bool,
  /// Its cosine with the turn's words, where it is among the rows nearest them.
  pub(super) vector: Option<f64>,
  /// Its ACT-R activation, where the turn's walk reaches it.
  pub(super) activation: Option<f64>,
  /// The reranker's score of it against the turn's words, where it was ranked again.
  pub(super) rerank: Option<f64>,
  /// Its score, where the turn's words have a vector.
  pub(super) score: Option<f64>,
  /// Whether the turn says its recall condition.
  pub(super) said: bool,
  /// Whether it holds a stem cue of the turn or the turn says its recall condition.
  pub(super) worded: bool,
  /// How many kinds of the turn's nodes and subjects it matches, and the steps from one; none and `UNTIED`
  /// where no node matched.
  pub(super) kinds: u8,
  pub(super) hops: u8,
  /// Whether matched nodes alone brought it, no cue, nearness or debt.
  pub(super) led: bool,
  /// Whether it is an instruction on its road from before nodes.
  pub(super) old_road: bool,
  /// How like the turn a past ask was that needed it, where one close to the turn did.
  pub(super) recalled: Option<f64>,
}

impl Weighed {
  /// Whether the turn's words or the nodes it matches brought it, and not its subjects or the walk alone.
  pub(super) fn matched(&self) -> bool {
    self.worded || self.hops != UNTIED
  }

  /// The group the reranker and the selection reorder within.
  pub(super) fn group(&self) -> (std::cmp::Reverse<u8>, u8) {
    (std::cmp::Reverse(self.kinds), self.hops)
  }
}

/// The order of the searched part: the most kinds matched first, then the fewest steps from a matched node;
/// within those, the more active.
pub(super) fn active_before(a: &Weighed, b: &Weighed) -> std::cmp::Ordering {
  a.group().cmp(&b.group()).then_with(|| more_active(a, b))
}

/// Activation, highest first, a row the walk does not reach last; then importance, then the latest use, a row
/// never used after the used ones; then the id.
fn more_active(a: &Weighed, b: &Weighed) -> std::cmp::Ordering {
  let by = |weighed: &Weighed| weighed.activation.unwrap_or(f64::NEG_INFINITY);
  by(b)
    .total_cmp(&by(a))
    .then(b.memory.importance.cmp(&a.memory.importance))
    .then(b.memory.last_used_at.cmp(&a.memory.last_used_at))
    .then(a.memory.id.cmp(&b.memory.id))
}

/// The places of the instructions on their old road that stand among the `most` most active rows nodes did not
/// lead to.
fn old_road_places(standing: &[Weighed], most: usize) -> BTreeSet<usize> {
  let mut before: Vec<usize> = (0..standing.len()).filter(|at| !standing[*at].led).collect();
  before.sort_by(|a, b| more_active(&standing[*a], &standing[*b]));
  before.into_iter().take(most).filter(|at| standing[*at].old_road).collect()
}

/// The places of the rows an ask with a vector scores, at most `most`: the old road's, then the nearest in
/// meaning up to all but `active` places, then those a past ask close to the turn needed, the closest first,
/// then the most active of those words, nodes or the walk brought, the nearest left over taking the places still
/// free.
fn scored_places(standing: &[Weighed], most: usize, active: usize) -> BTreeSet<usize> {
  let mut places = old_road_places(standing, most);
  let cosine = |at: &usize| standing[*at].vector.unwrap_or(f64::NEG_INFINITY);
  let mut nearest: Vec<usize> = (0..standing.len()).filter(|at| standing[*at].vector.is_some()).collect();
  nearest.sort_by(|a, b| cosine(b).total_cmp(&cosine(a)));
  for at in nearest.into_iter().take(most.saturating_sub(active)) {
    if places.len() >= most {
      break;
    }
    places.insert(at);
  }
  let mut rest: Vec<usize> = (0..standing.len()).filter(|at| !places.contains(at)).collect();
  let near_alone = |at: &usize| {
    let weighed = &standing[*at];
    weighed.vector.is_some() && !weighed.reached && weighed.hops == UNTIED
  };
  let past = |at: &usize| standing[*at].recalled.unwrap_or(f64::NEG_INFINITY);
  rest.sort_by(|a, b| {
    past(b)
      .total_cmp(&past(a))
      .then_with(|| near_alone(a).cmp(&near_alone(b)))
      .then_with(|| more_active(&standing[*a], &standing[*b]))
  });
  for at in rest {
    if places.len() >= most {
      break;
    }
    places.insert(at);
  }
  places
}

/// Only the rows at these places kept, in their order.
fn keep(standing: &mut Vec<Weighed>, places: &BTreeSet<usize>) {
  let mut at = 0;
  standing.retain(|_| {
    at += 1;
    places.contains(&(at - 1))
  });
}

/// The places of the rows the reranker is given, at most `most`, in the rows' order: each instruction on its
/// old road that stands among the `most` most active rows nodes did not lead to keeps its place, and the rest
/// are filled from the front.
fn candidates(standing: &[Weighed], most: usize) -> BTreeSet<usize> {
  let mut places = old_road_places(standing, most);
  for at in 0..standing.len() {
    if places.len() >= most {
      break;
    }
    places.insert(at);
  }
  places
}

/// A row as the reranker reads it.
fn document(weighed: &Weighed) -> String {
  row_text(&weighed.memory.text, weighed.memory.recall_condition.as_deref())
}

/// A row's uses, as its activation reads them.
#[derive(sqlx::FromRow)]
struct UsesRow {
  id: i64,
  #[sqlx(rename = "type")]
  kind: String,
  hit_times: Vec<i64>,
  last_hit_at: Option<i64>,
  created_at: i64,
}

impl UsesRow {
  /// The row's activation at a moment, where the walk ranks it `rank` among `live` rows: ACT-R's base level
  /// ln of the sum of t^(-d) over its writing and its uses, t in days and no less than an hour, plus
  /// ln(N · rank); an old rumor nobody uses, one neither used nor written within the rules' fade span, takes
  /// the log of the fade's weight besides (docs/design.md, 「Use」).
  fn activation(&self, rules: &Rules, live: i64, rank: f64, at: i64) -> f64 {
    let base: f64 = self
      .hit_times
      .iter()
      .chain([&self.created_at])
      .map(|used| (at.saturating_sub(*used) as f64 / DAY_MS).max(1.0 / 24.0).powf(-rules.actr_decay))
      .sum();
    let span = rules.rumor_fade_days.max(0).saturating_mul(DAY_MS as i64);
    let touched = self.last_hit_at.unwrap_or(self.created_at).max(self.created_at);
    let faded = self.kind == "rumor" && at.saturating_sub(touched) >= span;
    let fade = if faded { rules.rumor_fade_weight.ln() } else { 0.0 };
    base.ln() + (live.max(1) as f64 * rank).ln() + fade
  }
}

/// A row the searched part may take: its relevance, its stems and its line's tokens.
pub struct Offered<'a> {
  pub relevance: Option<f64>,
  pub stems: &'a BTreeSet<String>,
  pub cost: i64,
}

/// The rows Maximal Marginal Relevance takes of those offered, by their places, in the order taken: each the
/// first with the greatest marginal value among those whose line still fits `room`, the relevance rescaled over
/// every row offered, the likeness taken to the rows in the block already and the ones taken here.
pub fn diverse(offered: &[Offered<'_>], taken: &[&BTreeSet<String>], lambda: f64, room: i64) -> Vec<usize> {
  let (least, most) = span(offered.iter().filter_map(|row| row.relevance));
  let rescaled = |value: Option<f64>| match value {
    Some(value) if most > least => (value - least) / (most - least),
    _ => 1.0,
  };
  // Each row left with the greatest overlap it has with any taken so far.
  let mut left: Vec<(usize, f64)> = offered
    .iter()
    .enumerate()
    .filter(|(_, row)| row.cost <= room)
    .map(|(at, row)| (at, taken.iter().map(|stems| overlap(row.stems, stems)).fold(0.0, f64::max)))
    .collect();
  let mut room = room;
  let mut picked = Vec::new();
  while !left.is_empty() {
    let marginal =
      |(at, likest): (usize, f64)| lambda * rescaled(offered[at].relevance) - (1.0 - lambda) * likest;
    // The first of the order with the greatest marginal value: the order breaks every tie.
    let mut next = 0;
    let mut best = marginal(left[0]);
    for (index, row) in left.iter().enumerate().skip(1) {
      let value = marginal(*row);
      if value > best {
        next = index;
        best = value;
      }
    }
    let (at, _) = left.remove(next);
    picked.push(at);
    room -= offered[at].cost;
    left.retain(|(other, _)| offered[*other].cost <= room);
    for (other, likest) in &mut left {
      *likest = likest.max(overlap(offered[*other].stems, offered[at].stems));
    }
  }
  picked
}

/// The least and the greatest of these values.
fn span(values: impl Iterator<Item = f64>) -> (f64, f64) {
  values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

impl Store {
  /// A row weighed for the turn: what the cues give it, the most a cue set gives where the turn says its
  /// condition.
  pub(super) fn weigh(
    &self,
    memory: Memory,
    reading: &Reading,
    cues: &Cues,
    asked: &BTreeSet<String>,
  ) -> Weighed {
    let rules = &self.rules;
    let stems = reading
      .stems(memory.id)
      .unwrap_or_else(|| Arc::new(row_stems(&memory.text, memory.recall_condition.as_deref())));
    let said = memory
      .recall_condition
      .as_deref()
      .is_some_and(|condition| holds(condition, asked, rules.condition_share));
    let subjects: Vec<i64> = memory.subjects.iter().map(|subject| subject.id).collect();
    let (relevance, reached) = if said {
      (cues.most(), true)
    } else {
      (cues.relevance(rules, &subjects, &stems), cues.reaches(&subjects, &stems))
    };
    let worded = said || cues.holds_stem(&stems);
    Weighed {
      memory,
      stems,
      relevance,
      reached,
      vector: None,
      activation: None,
      rerank: None,
      score: None,
      said,
      worded,
      kinds: 0,
      hops: UNTIED,
      led: false,
      old_road: false,
      recalled: None,
    }
  }

  /// Every candidate given its activation by the turn's walk, the rows the walk alone reaches added where
  /// theirs is at the rules' threshold or above.
  #[allow(clippy::too_many_arguments)]
  pub(super) async fn activate(
    &self,
    conn: &mut PgConnection,
    reading: &Reading,
    offering: Offering<'_>,
    cues: &Cues,
    asked: &BTreeSet<String>,
    core_ids: &BTreeSet<i64>,
    standing: &mut Vec<Weighed>,
    at: i64,
  ) -> Held<()> {
    let walk = Walk {
      seeds: cues.seeds(standing),
      offering,
    };
    let ranks = self.pagerank(reading, walk);
    let ids: Vec<i64> = ranks.keys().copied().filter(|id| !core_ids.contains(id)).collect();
    let uses: Vec<UsesRow> = sqlx::query_as(
      "SELECT id, type, hit_times, last_hit_at, created_at FROM memories WHERE id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let activations: BTreeMap<i64, f64> = uses
      .iter()
      .map(|row| {
        let rank = ranks.get(&row.id).copied().unwrap_or(0.0);
        (row.id, row.activation(&self.rules, cues.live, rank, at))
      })
      .collect();
    let held: BTreeSet<i64> = standing.iter().map(|weighed| weighed.memory.id).collect();
    let reached: Vec<i64> = activations
      .iter()
      .filter(|(id, activation)| !held.contains(id) && **activation >= self.rules.actr_threshold)
      .map(|(id, _)| *id)
      .collect();
    for memory in self.members_of(conn, &reached).await? {
      standing.push(self.weigh(memory, reading, cues, asked));
    }
    for weighed in standing {
      weighed.activation = activations.get(&weighed.memory.id).copied();
    }
    Ok(())
  }

  /// These rows cut to the ones an ask with a vector scores (`scored_places`).
  pub(super) fn shortlist(&self, standing: &mut Vec<Weighed>) {
    let most = usize::try_from(self.rules.score_candidates.max(0)).unwrap_or(0);
    let active = usize::try_from(self.rules.score_active.max(0)).unwrap_or(0);
    let mut places = scored_places(standing, most, active);
    if self.gathering {
      places.extend((0..standing.len()).filter(|at| standing[*at].matched()));
    }
    keep(standing, &places);
  }

  /// How many of these rows a recall asks the reranker about, of words with a vector or with none.
  pub(super) fn to_rank(&self, standing: &[Weighed], vectored: bool) -> usize {
    let most = |rows: i64| usize::try_from(rows.max(0)).unwrap_or(0);
    if vectored {
      most(self.rules.rank_rows).min(standing.len())
    } else {
      candidates(standing, most(self.rules.rerank_candidates)).len()
    }
  }

  /// The first `rank_rows` of these rows, as they stand, given the reranker's score against the turn's words,
  /// `rank_turn` to an ask and one ask after another; answers how many were scored. A further ask is made only
  /// where `left` of the recall's time is no shorter than the last one took, and none after one that failed.
  pub(super) async fn rerank_each(
    &self,
    first: Turn,
    words: &str,
    standing: &mut [Weighed],
    left: impl Fn() -> Duration,
  ) -> usize {
    let most = self.to_rank(standing, true);
    let size = usize::try_from(self.rules.rank_turn).unwrap_or(1).max(1);
    let mut turn = Some(first);
    let mut scored = 0;
    for rows in standing[..most].chunks_mut(size) {
      let Some(admitted) = turn.take() else {
        break;
      };
      let documents: Vec<String> = rows.iter().map(document).collect();
      let began = Instant::now();
      let Some(scores) = self.reranker.scores(admitted, words, &documents).await else {
        break;
      };
      for (weighed, score) in rows.iter_mut().zip(scores) {
        weighed.rerank = Some(score);
      }
      scored += rows.len();
      let left = left();
      if left >= began.elapsed() {
        turn = self.reranker.admit(words, left);
      }
    }
    scored
  }

  /// `rerank_candidates` of these rows (`candidates`), each group of them ordered again by the reranker's scores against the turn's words and cut before the largest drop between two neighbours of at
  /// least `rerank_cliff`; every row as it stood where the reranker gave no scores. Answers how many it scored,
  /// none where it gave no scores.
  pub(super) async fn rerank(&self, turn: Turn, words: &str, standing: &mut Vec<Weighed>) -> Option<usize> {
    let most = usize::try_from(self.rules.rerank_candidates.max(0)).unwrap_or(0);
    let places = candidates(standing, most);
    let documents: Vec<String> = places.iter().map(|at| document(&standing[*at])).collect();
    let scores = self.reranker.scores(turn, words, &documents).await?;
    let scored = scores.len();
    keep(standing, &places);
    standing.truncate(scores.len());
    for (weighed, score) in standing.iter_mut().zip(scores) {
      weighed.rerank = Some(score);
    }
    let by = |weighed: &Weighed| weighed.rerank.unwrap_or(f64::NEG_INFINITY);
    standing.sort_by(|a, b| a.group().cmp(&b.group()).then(by(b).total_cmp(&by(a))));
    let mut kept = Vec::with_capacity(standing.len());
    let mut left = std::mem::take(standing).into_iter().peekable();
    while let Some(first) = left.next() {
      let mut group = vec![first];
      while let Some(next) = left.next_if(|next| next.group() == group[0].group()) {
        group.push(next);
      }
      let ranked: Vec<f64> = group.iter().map(by).collect();
      group.truncate(before_cliff(&ranked, self.rules.rerank_cliff));
      kept.extend(group);
    }
    *standing = kept;
    Some(scored)
  }
}
