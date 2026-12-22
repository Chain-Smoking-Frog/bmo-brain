//! What a turn is handed (docs/design.md, 「Recall」), a session's fold, and the persona rendered
//! (docs/design.md, 「Persona and lore」).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use bmo_brain_client::{
  Fold, Memory, MemoryStatus, Probed, Recall, RecallAsk, RecallChoice, RecallHealth, RecallPart, SubjectKey,
};
use sqlx::PgConnection;
use tokio::task::JoinSet;

use super::brains::{brain_of, event_scope, given, subject_id};
use super::misses::Asked;
use super::reading::{Offering, Reading};
use super::recalls::{Stage, Watch};
use super::rerank::{Turn, before_cliff};
use super::rules::{Rules, tokens};
use super::sheets::sheet_rows;
use super::spread::{Node, Walk};
use super::vectors::row_text;
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::words::{index_words, overlap, row_stems, stems, widened};
use super::{Fault, Held, Store, now, publish};

/// The types the searched part never offers: the persona goes into a prompt by its own route, and an episode
/// is consolidation's material.
const UNSEARCHED: [&str; 2] = ["persona", "episode"];

/// The most candidates the searched part reads before scoring.
const CANDIDATES_MOST: usize = 500;

/// The types owed to the item they are about: a row of one is handed to a turn that names the item, whatever
/// its activation and the budget say.
const OWED: [&str; 4] = ["followup", "promise", "check", "state"];

const DAY_MS: f64 = 86_400_000.0;

/// The order a search by cues reads its candidates in before the cap cuts them: the sum of the weights of the
/// cues a row holds, its stems' and its subjects', highest first; then importance, then the id. Never the
/// latest use, so a row long unused is not the first the cap leaves out (docs/design.md, 「Recall」). The
/// arguments are the placeholders of the stem cues, their weights, the subject cues and theirs.
pub(crate) fn cue_order(stems: u8, stem_weights: u8, subjects: u8, subject_weights: u8) -> String {
  format!(
    "COALESCE((SELECT SUM(c.w) FROM UNNEST(${stems}::text[], ${stem_weights}::float8[]) AS c (s, w) \
     WHERE c.s = ANY(memories.words)), 0) \
     + COALESCE((SELECT SUM(c.w) FROM memory_subjects ms \
     JOIN UNNEST(${subjects}::bigint[], ${subject_weights}::float8[]) AS c (id, w) ON c.id = ms.subject_id \
     WHERE ms.memory_id = memories.id), 0) DESC, importance DESC, id DESC"
  )
}

/// The words of a text, lowercased, as a condition is matched by: runs of letters and digits.
fn words(text: &str) -> BTreeSet<String> {
  text
    .split(|c: char| !c.is_alphanumeric())
    .filter(|word| word.chars().count() >= 2)
    .map(|word| word.to_lowercase())
    .collect()
}

/// A date as the block and a sheet write it.
pub(crate) fn day(ms: i64) -> String {
  chrono::DateTime::from_timestamp_millis(ms)
    .map(|at| at.format("%Y-%m-%d").to_string())
    .unwrap_or_else(|| ms.to_string())
}

/// The brain's live held rows, the ones a holder left and every turn is given (docs/design.md,
/// 「What a holder leaves」): by the holder's key, then the key the holder gave the row.
async fn held_rows(conn: &mut PgConnection, brain_id: i64) -> Held<Vec<MemoryRow>> {
  Ok(
    sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND held_by IS NOT NULL \
       AND status IN ('active', 'pending') ORDER BY held_by, key, id"
    ))
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?,
  )
}

/// A turn's cues and how many live memories of the brain each is linked to (docs/design.md, 「Recall」): the
/// subjects it names that stand and the stems its words hold, read once for a recall or a similar ask, with
/// the number of the brain's live memories and their mean number of stems.
pub(crate) struct Cues {
  subjects: BTreeMap<i64, i64>,
  stems: BTreeMap<String, i64>,
  live: i64,
  mean_length: f64,
}

impl Cues {
  /// The cues and their fans as a recall's reading of the brain holds them.
  fn over(reading: &Reading, subjects: &[i64], stems: &BTreeSet<String>) -> Self {
    let (live, mean_length) = reading.size();
    Self {
      subjects: subjects.iter().map(|id| (*id, reading.subject_fan(*id))).collect(),
      stems: reading.stem_fans(stems),
      live,
      mean_length,
    }
  }

  /// The cues and their fans: for a subject the live rows about it, for a stem the live rows holding it.
  pub(crate) async fn read(
    conn: &mut PgConnection,
    brain_id: i64,
    subjects: &[i64],
    stems: &BTreeSet<String>,
  ) -> Held<Self> {
    let mut by_subject: BTreeMap<i64, i64> = subjects.iter().map(|id| (*id, 0)).collect();
    let fans: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT ms.subject_id, COUNT(*) FROM memory_subjects ms JOIN memories m ON m.id = ms.memory_id \
       WHERE ms.subject_id = ANY($1) AND m.brain_id = $2 AND m.status IN ('active', 'pending') \
       GROUP BY ms.subject_id",
    )
    .bind(subjects)
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
    by_subject.extend(fans);
    let asked: Vec<String> = stems.iter().cloned().collect();
    let mut by_stem: BTreeMap<String, i64> = asked.iter().map(|stem| (stem.clone(), 0)).collect();
    let fans: Vec<(String, i64)> = sqlx::query_as(
      "SELECT stem, COUNT(*) FROM memories, UNNEST(words) AS stem WHERE brain_id = $1 \
       AND status IN ('active', 'pending') AND words && $2 AND stem = ANY($2) GROUP BY stem",
    )
    .bind(brain_id)
    .bind(&asked)
    .fetch_all(&mut *conn)
    .await?;
    by_stem.extend(fans);
    let (live, mean_length): (i64, f64) = sqlx::query_as(
      "SELECT COUNT(*), COALESCE(AVG(COALESCE(cardinality(words), 0)), 0)::float8 FROM memories \
       WHERE brain_id = $1 AND status IN ('active', 'pending')",
    )
    .bind(brain_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(Self {
      subjects: by_subject,
      stems: by_stem,
      live,
      mean_length,
    })
  }

  /// The most a cue set gives a row: the log of the brain's live memories, as though every cue reached that
  /// row alone.
  pub(crate) fn most(&self) -> f64 {
    (self.live.max(1) as f64).ln()
  }

  /// What the turn's walk restarts at from its subjects and rows (「Recall」): each subject cue some live row
  /// is about, by ln((N + 1) / fan); each row the cues reach, by its relevance and ln((N + 1) / N), so that a
  /// cue every row holds still seeds; and each row near in meaning, by its cosine times ln(N + 1).
  fn seeds(&self, standing: &[Weighed]) -> BTreeMap<Node, f64> {
    let live = self.live.max(1) as f64;
    let mut seeds: BTreeMap<Node, f64> = self
      .subjects
      .iter()
      .filter(|(_, fan)| **fan > 0)
      .map(|(id, fan)| (Node::Subject(*id), ((live + 1.0) / *fan as f64).ln()))
      .collect();
    for weighed in standing {
      let by_cues = if weighed.reached { weighed.relevance + ((live + 1.0) / live).ln() } else { 0.0 };
      let by_meaning = weighed.vector.unwrap_or(0.0).max(0.0) * (live + 1.0).ln();
      *seeds.entry(Node::Memory(weighed.memory.id)).or_default() += by_cues + by_meaning;
    }
    seeds
  }

  /// A cue's weight before the share of the attention: the log of the brain's live memories over its fan.
  fn weight(&self, fan: i64) -> f64 {
    let live = self.live.max(1);
    (live as f64 / fan.clamp(1, live) as f64).ln()
  }

  /// The stem cues and their weights, in one order.
  pub(crate) fn stem_weights(&self) -> (Vec<String>, Vec<f64>) {
    self.stems.iter().map(|(stem, fan)| (stem.clone(), self.weight(*fan))).unzip()
  }

  /// The subject cues and their weights, in one order.
  pub(crate) fn subject_weights(&self) -> (Vec<i64>, Vec<f64>) {
    self.subjects.iter().map(|(id, fan)| (*id, self.weight(*fan))).unzip()
  }

  /// The fans of the subject cues a memory about these subjects is linked to.
  fn subject_fans<'a>(&'a self, subjects: &'a [i64]) -> impl Iterator<Item = i64> + 'a {
    subjects.iter().filter_map(|id| self.subjects.get(id).copied())
  }

  /// The fans of the stem cues a memory holding these stems is linked to.
  fn stem_fans<'a>(&'a self, stems: &'a BTreeSet<String>) -> impl Iterator<Item = i64> + 'a {
    stems.iter().filter_map(|stem| self.stems.get(stem).copied())
  }

  /// Whether any cue reaches such a memory.
  pub(crate) fn reaches(&self, subjects: &[i64], stems: &BTreeSet<String>) -> bool {
    self.subject_fans(subjects).next().is_some() || self.stem_fans(stems).next().is_some()
  }

  /// The relevance of such a memory: each cue linked to it gives its share of the attention times the log of
  /// the brain's live memories over its fan, never below zero; a stem's weighed by BM25's length term for a
  /// row of this many stems against the brain's mean.
  pub(crate) fn relevance(&self, rules: &Rules, subjects: &[i64], stems: &BTreeSet<String>) -> f64 {
    let count = self.subjects.len() + self.stems.len();
    if count == 0 {
      return 0.0;
    }
    let share = 1.0 / count as f64;
    let weight = |fan: i64| share * self.weight(fan);
    let relative = if self.mean_length > 0.0 { stems.len() as f64 / self.mean_length } else { 1.0 };
    let length =
      (rules.bm25_k1 + 1.0) / (1.0 + rules.bm25_k1 * (1.0 - rules.bm25_b + rules.bm25_b * relative));
    self.subject_fans(subjects).map(weight).sum::<f64>()
      + self.stem_fans(stems).map(|fan| weight(fan) * length).sum::<f64>()
  }
}

/// A row as recall weighs it: its stems, its relevance to the turn, and whether the turn says its recall
/// condition or a cue reaches it.
struct Weighed {
  memory: Memory,
  stems: Arc<BTreeSet<String>>,
  relevance: f64,
  reached: bool,
  /// Its cosine with the turn's words, where it is among the rows nearest them.
  vector: Option<f64>,
  /// Its ACT-R activation, where the turn's walk reaches it.
  activation: Option<f64>,
  /// The reranker's score of it against the turn's words, where it was ranked again.
  rerank: Option<f64>,
}

/// The order of the searched part: activation, highest first, a row the walk does not reach last; then
/// importance, then the latest use, a row never used after the used ones; then the id.
fn active_before(a: &Weighed, b: &Weighed) -> std::cmp::Ordering {
  let by = |weighed: &Weighed| weighed.activation.unwrap_or(f64::NEG_INFINITY);
  by(b)
    .total_cmp(&by(a))
    .then(b.memory.importance.cmp(&a.memory.importance))
    .then(b.memory.last_used_at.cmp(&a.memory.last_used_at))
    .then(a.memory.id.cmp(&b.memory.id))
}

/// What a recall is for: a turn's opening, a step of a turn under way, or a learning's probe.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
  Turn,
  Step,
  Probe,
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

impl Store {
  /// A row weighed for the turn: what the cues give it, the most a cue set gives where the turn says its
  /// condition.
  fn weigh(&self, memory: Memory, reading: &Reading, cues: &Cues, asked: &BTreeSet<String>) -> Weighed {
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
    Weighed {
      memory,
      stems,
      relevance,
      reached,
      vector: None,
      activation: None,
      rerank: None,
    }
  }

  /// The rows a turn's cues reach, weighed: live rows of the searched types, not of the asking session's own
  /// making and not in the core, holding one of the cues' stems, carrying a recall condition one of the turn's
  /// words is in, or about a subject the cues name; taken in the cues' order up to the cap, and kept where a cue
  /// reaches them or the turn says their condition.
  async fn reached(
    &self,
    conn: &mut PgConnection,
    reading: &Reading,
    opened_at: Option<i64>,
    cues: &Cues,
    asked: &BTreeSet<String>,
    core_ids: &BTreeSet<i64>,
  ) -> Held<Vec<Weighed>> {
    let (cue_stems, stem_weights) = cues.stem_weights();
    let (cue_subjects, subject_weights) = cues.subject_weights();
    let offering = Offering {
      unsearched: &UNSEARCHED,
      opened_at,
    };
    let ids = reading.candidates(
      offering,
      (&cue_stems, &stem_weights),
      (&cue_subjects, &subject_weights),
      asked,
      CANDIDATES_MOST,
    );
    let mut members = self.members_of(conn, &ids).await?;
    members.retain(|memory| !core_ids.contains(&memory.id));
    Ok(
      members
        .into_iter()
        .map(|memory| self.weigh(memory, reading, cues, asked))
        .filter(|weighed| weighed.reached)
        .collect(),
    )
  }

  /// These rows of the database as the members they are.
  async fn members_of(&self, conn: &mut PgConnection, ids: &[i64]) -> Held<Vec<Memory>> {
    if ids.is_empty() {
      return Ok(Vec::new());
    }
    let rows: Vec<MemoryRow> =
      sqlx::query_as(&format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ANY($1)"))
        .bind(ids)
        .fetch_all(&mut *conn)
        .await?;
    self.members(conn, rows).await
  }

  /// Every candidate given its activation by the turn's walk, the rows the walk alone reaches added where
  /// theirs is at the rules' threshold or above.
  #[allow(clippy::too_many_arguments)]
  async fn activate(
    &self,
    conn: &mut PgConnection,
    reading: &Reading,
    opened_at: Option<i64>,
    cues: &Cues,
    asked: &BTreeSet<String>,
    core_ids: &BTreeSet<i64>,
    standing: &mut Vec<Weighed>,
    at: i64,
  ) -> Held<()> {
    let walk = Walk {
      seeds: cues.seeds(standing),
      offering: Offering {
        unsearched: &UNSEARCHED,
        opened_at,
      },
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

  /// The first `rerank_candidates` of these rows, in their order, ordered again by the reranker's scores against
  /// the turn's words and cut before the largest drop between two neighbours of at least `rerank_cliff`; every row
  /// as it stood where the reranker gave no scores.
  async fn rerank(&self, turn: Turn, words: &str, standing: &mut Vec<Weighed>) {
    let most = usize::try_from(self.rules.rerank_candidates.max(0)).unwrap_or(0);
    let documents: Vec<String> = standing
      .iter()
      .take(most)
      .map(|weighed| row_text(&weighed.memory.text, weighed.memory.recall_condition.as_deref()))
      .collect();
    let Some(scores) = self.reranker.scores(turn, words, &documents).await else {
      return;
    };
    standing.truncate(scores.len());
    for (weighed, score) in standing.iter_mut().zip(scores) {
      weighed.rerank = Some(score);
    }
    let by = |weighed: &Weighed| weighed.rerank.unwrap_or(f64::NEG_INFINITY);
    standing.sort_by(|a, b| by(b).total_cmp(&by(a)));
    let ranked: Vec<f64> = standing.iter().map(by).collect();
    standing.truncate(before_cliff(&ranked, self.rules.rerank_cliff));
  }

  /// The live rows owed to these subjects, outside the core: what is owed to an item among them, and the rules of
  /// a room or a person among them, a rule about a room only where one of its rooms is among them.
  async fn owed(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    opened_at: Option<i64>,
    named: &[i64],
    core_ids: &BTreeSet<i64>,
  ) -> Held<Vec<Memory>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' \
       AND ($3::bigint IS NULL OR created_at <= $3) AND id IN (SELECT ms.memory_id FROM memory_subjects ms \
       JOIN subjects s ON s.id = ms.subject_id JOIN memories m ON m.id = ms.memory_id WHERE s.id = ANY($4) \
       AND (s.type = 'item' AND m.type = ANY($2) OR m.type = 'rule' AND (s.type = 'room' \
         OR s.type = 'person' AND NOT EXISTS (SELECT 1 FROM memory_subjects r JOIN subjects rs \
           ON rs.id = r.subject_id WHERE r.memory_id = m.id AND rs.type = 'room'))))"
    ))
    .bind(brain_id)
    .bind(OWED.map(str::to_owned).to_vec())
    .bind(opened_at)
    .bind(named)
    .fetch_all(&mut *conn)
    .await?;
    let mut members = self.members(conn, rows).await?;
    members.retain(|memory| !core_ids.contains(&memory.id));
    Ok(members)
  }

  /// A turn's recall: the core that stands on every turn of the room, and the searched part under the budget;
  /// for a step, what the searched part holds that the session was not handed.
  pub async fn recall(&self, brain_id: i64, ask: &RecallAsk) -> Held<Recall> {
    let purpose = if ask.step == Some(true) { Purpose::Step } else { Purpose::Turn };
    self.recall_for(brain_id, ask, purpose).await
  }

  /// Whether a recall by these words alone brings up a row, by stems and subjects and no vector, the row just
  /// written having none yet: nothing is ended, used or counted as an ask.
  pub(crate) async fn probe(&self, brain_id: i64, words: &str, memory_id: i64) -> Held<Probed> {
    let ask = RecallAsk {
      words: words.to_owned(),
      record: Some(false),
      ..RecallAsk::default()
    };
    let recall = self.recall_for(brain_id, &ask, Purpose::Probe).await?;
    let rank = recall.chosen.iter().position(|choice| choice.memory_id == memory_id);
    Ok(Probed {
      found: rank.is_some(),
      rank: rank.map(|at| at as i64 + 1),
      error: None,
    })
  }

  /// How the recalls of the last quarter hour went.
  pub fn recall_health(&self) -> RecallHealth {
    self.recalls.health(self.recall_time())
  }

  /// The time a recall keeps to.
  fn recall_time(&self) -> Duration {
    Duration::from_millis(u64::try_from(self.rules.recall_ms).unwrap_or(0))
  }

  /// A turn's and a step's recall are counted for the health answer, a probe handing no one anything.
  async fn recall_for(&self, brain_id: i64, ask: &RecallAsk, purpose: Purpose) -> Held<Recall> {
    let mut watch = self.recalls.watch(purpose != Purpose::Probe);
    let answer = self.recalled(&mut watch, brain_id, ask, purpose).await;
    match &answer {
      Err(Fault::BadRequest(_) | Fault::NotFound(_)) => watch.refused(),
      _ => watch.ended(),
    }
    answer
  }

  async fn recalled(
    &self,
    watch: &mut Watch<'_>,
    brain_id: i64,
    ask: &RecallAsk,
    purpose: Purpose,
  ) -> Held<Recall> {
    if let Some(session) = &ask.session_key {
      given("sessionKey", session)?;
    }
    let budget = match ask.budget_tokens {
      Some(budget) if budget >= 1 => budget,
      Some(budget) => {
        return Err(Fault::BadRequest(format!("budgetTokens is {budget}; it is at least 1.")));
      }
      None => self.rules.budget_tokens,
    };
    // The turn's words embedded beside the reading of the brain, on a task of their own that ends with the recall.
    let mut embedding = JoinSet::new();
    if purpose != Purpose::Probe {
      let (store, words) = (self.clone(), ask.words.clone());
      embedding.spawn(async move { store.query_vector(&words).await });
    }
    let at = now();
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let room = match &ask.room {
      Some(room) => subject_id(&mut tx, brain_id, room).await?,
      None => None,
    };
    let mut speakers = Vec::new();
    for speaker in &ask.speakers {
      if let Some(id) = subject_id(&mut tx, brain_id, speaker).await? {
        speakers.push(id);
      }
    }
    let asked = words(&ask.words);
    let turn_stems = stems(&ask.words);

    // The situation: what the turn names and what it is about, with the concepts it asks for and the concepts
    // whose every stem its words hold.
    let mut named: Vec<i64> = room.into_iter().chain(speakers.iter().copied()).collect();
    let concepts = ask.concepts.iter().map(|phrase| SubjectKey {
      kind: "concept".to_owned(),
      key: stems(phrase).into_iter().collect::<Vec<_>>().join("-"),
    });
    for subject in ask.subjects.iter().cloned().chain(concepts) {
      named.extend(subject_id(&mut tx, brain_id, &subject).await?);
    }
    let said: Vec<i64> = sqlx::query_scalar(
      "SELECT id FROM subjects WHERE brain_id = $1 AND type = 'concept' AND string_to_array(key, '-') <@ $2",
    )
    .bind(brain_id)
    .bind(turn_stems.iter().cloned().collect::<Vec<String>>())
    .fetch_all(&mut *tx)
    .await?;
    named.extend(said);
    named.sort_unstable();
    named.dedup();

    // The situations this turn holds, and with them the rows they end: a row whose release condition the turn
    // says is not handed out, and is moved to invalidated with that condition as its reason. The words of a
    // step or a probe are no one's word that a situation has come true, so they end nothing.
    let released = if purpose == Purpose::Turn {
      self.release_in(&mut tx, brain_id, &asked, at).await?
    } else {
      Vec::new()
    };
    index_words(&mut tx, brain_id).await?;
    // Read once the rows this turn ends are ended, so none of them is among it.
    let reading = Reading::of(&mut tx, &self.reading, brain_id).await?;

    // The core: the room's situation rules and the head of each speaker's sheet, at most the cap of their facts;
    // the room's rules and the rest are candidates of the searched part like any other row.
    let mut core: Vec<MemoryRow> = Vec::new();
    if let Some(room) = room {
      core.extend(
        sqlx::query_as::<_, MemoryRow>(&format!(
          "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' \
           AND type = 'situation' AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = $2) \
           ORDER BY importance DESC, id"
        ))
        .bind(brain_id)
        .bind(room)
        .fetch_all(&mut *tx)
        .await?,
      );
    }
    // What a holder left stands on every turn of every room, by its holder's key and then its own (「What a
    // holder leaves」), ahead of the sheet heads and never among the searched part's candidates.
    core.extend(held_rows(&mut tx, brain_id).await?);
    let mut core_ids: BTreeSet<i64> = core.iter().map(|row| row.id).collect();
    let cap = Some(self.rules.core_fact_cap.max(0));
    for speaker in &speakers {
      for row in sheet_rows(&mut tx, brain_id, *speaker, room, cap).await? {
        if core_ids.insert(row.id) {
          core.push(row);
        }
      }
    }
    // A step and a probe are the searched part alone: the core's rows are neither printed nor searched.
    let core = if purpose == Purpose::Turn { self.members(&mut tx, core).await? } else { Vec::new() };

    // The searched part: the rows the turn's cues reach and the rows nearest its words in meaning. Where none
    // stands, the turn's stems are widened to the brain's stems that share their beginning, and the search by
    // cues runs once more. A walk from both then reaches across the subjects rows share and gives every
    // candidate its activation.
    let opened_at = ask.session_opened_at;
    let mut cues = Cues::over(&reading, &named, &turn_stems);
    let mut standing = self.reached(&mut tx, &reading, opened_at, &cues, &asked, &core_ids).await?;

    // The gateway is waited for with nothing of the database held: what the recall has written so far, the rows
    // it released among it, is committed first.
    let answered = match embedding.try_join_next() {
      Some(answered) => Some(answered),
      None if embedding.is_empty() => None,
      None => {
        self.commit(tx).await?;
        watch.enter(Stage::Embedding);
        let answered = embedding.join_next().await;
        watch.enter(Stage::Reading);
        tx = self.begin().await?;
        answered
      }
    };
    let query = answered.transpose().map_err(|why| Fault::Failed(why.to_string()))?.flatten();
    if purpose != Purpose::Probe && self.vectors.configured() && !ask.words.trim().is_empty() {
      watch.meant = Some(query.is_some());
    }
    if let Some(query) = &query {
      let kept = usize::try_from(self.rules.vector_candidates.max(0)).unwrap_or(0);
      let near = self.nearest_live(&mut tx, brain_id, query, kept).await?;
      let ids: Vec<i64> = near.iter().map(|(id, _)| *id).collect();
      let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND id = ANY($2) AND status = 'active' \
         AND NOT (type = ANY($3)) AND ($4::bigint IS NULL OR created_at <= $4)"
      ))
      .bind(brain_id)
      .bind(&ids)
      .bind(UNSEARCHED.map(str::to_owned).to_vec())
      .bind(opened_at)
      .fetch_all(&mut *tx)
      .await?;
      let cosine: BTreeMap<i64, f64> = near.into_iter().collect();
      let mut found = self.members(&mut tx, rows).await?;
      found.retain(|memory| !core_ids.contains(&memory.id));
      found.sort_by(|a, b| {
        let (x, y) = (cosine.get(&a.id).copied().unwrap_or(0.0), cosine.get(&b.id).copied().unwrap_or(0.0));
        y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal).then(a.id.cmp(&b.id))
      });
      found.truncate(kept);
      for memory in found {
        let similarity = cosine.get(&memory.id).copied();
        match standing.iter_mut().find(|weighed| weighed.memory.id == memory.id) {
          Some(weighed) => weighed.vector = similarity,
          None => {
            let mut weighed = self.weigh(memory, &reading, &cues, &asked);
            weighed.vector = similarity;
            standing.push(weighed);
          }
        }
      }
    }
    if standing.is_empty() {
      let wider = widened(&mut tx, brain_id, &turn_stems).await?;
      if !wider.is_empty() {
        let cue_stems: BTreeSet<String> = turn_stems.iter().cloned().chain(wider).collect();
        cues = Cues::over(&reading, &named, &cue_stems);
        standing = self.reached(&mut tx, &reading, opened_at, &cues, &asked, &core_ids).await?;
      }
    }
    // What is owed to a named subject is a candidate however the cap on candidates fell.
    let owed = self.owed(&mut tx, brain_id, opened_at, &named, &core_ids).await?;
    let owed_ids: BTreeSet<i64> = owed.iter().map(|memory| memory.id).collect();
    for memory in owed {
      if !standing.iter().any(|weighed| weighed.memory.id == memory.id) {
        standing.push(self.weigh(memory, &reading, &cues, &asked));
      }
    }
    let searched_any = !standing.is_empty();
    self
      .activate(&mut tx, &reading, opened_at, &cues, &asked, &core_ids, &mut standing, at)
      .await?;

    // What is owed stands first, under no threshold; every other row is at the threshold or above.
    let (mut must, mut standing): (Vec<Weighed>, Vec<Weighed>) =
      standing.into_iter().partition(|weighed| owed_ids.contains(&weighed.memory.id));
    standing.retain(|weighed| weighed.activation.is_some_and(|a| a >= self.rules.actr_threshold));
    must.sort_by(active_before);
    standing.sort_by(active_before);

    // The reranker is waited for with nothing of the database held: what the recall has written so far, the rows
    // it released among it, is committed first.
    if !standing.is_empty() {
      let to_rank = self.reranker.configured() && !ask.words.trim().is_empty();
      match self.reranker.admit(&ask.words, self.recall_time().saturating_sub(watch.elapsed())) {
        Some(turn) => {
          self.commit(tx).await?;
          watch.enter(Stage::Ranking);
          self.rerank(turn, &ask.words, &mut standing).await;
          if to_rank {
            watch.ranked = Some(standing.first().is_some_and(|weighed| weighed.rerank.is_some()));
          }
          watch.enter(Stage::Choosing);
          tx = self.begin().await?;
        }
        None => {
          self.reranker.passed();
          if to_rank {
            watch.ranked = Some(false);
          }
        }
      }
    }
    watch.enter(Stage::Choosing);

    // One step of a session at a time from here, so steps that run at once hand a row once. A whole recall takes
    // no lock: it can still hold the rows it released, which a step holding the lock may wait for.
    if let (Purpose::Step, Some(session)) = (purpose, &ask.session_key) {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(brain_id.to_string())
        .bind(session)
        .execute(&mut *tx)
        .await?;
    }

    // The marks: what this session was handed before, in these versions.
    let marked: BTreeSet<i64> = match &ask.session_key {
      Some(session) => {
        sqlx::query_scalar("SELECT memory_id FROM handouts WHERE brain_id = $1 AND session_key = $2")
          .bind(brain_id)
          .bind(session)
          .fetch_all(&mut *tx)
          .await?
          .into_iter()
          .collect()
      }
      None => BTreeSet::new(),
    };

    // A step hands only what the session was not handed yet, cut as the whole was.
    if purpose == Purpose::Step {
      must.retain(|weighed| !marked.contains(&weighed.memory.id));
      standing.retain(|weighed| !marked.contains(&weighed.memory.id));
    }

    // The block: the core first, then what is owed to a named subject, then the rest of the searched part by
    // Maximal Marginal Relevance over their order, under what is left of the budget or its `searched_share`,
    // whichever is more, a row's relevance there being the reranker's score where it was ranked again and its
    // activation where not.
    let core: Vec<Weighed> =
      core.into_iter().map(|memory| self.weigh(memory, &reading, &cues, &asked)).collect();
    let replacing: Vec<i64> = core
      .iter()
      .chain(&must)
      .chain(&standing)
      .map(|weighed| &weighed.memory)
      .filter(|memory| !marked.contains(&memory.id) && !memory.supersedes.is_empty())
      .map(|memory| memory.id)
      .collect();
    let before = self.previous_values(&mut tx, &replacing, at).await?;
    let printed = |weighed: &Weighed| {
      let id = weighed.memory.id;
      let line = line(&weighed.memory, marked.contains(&id), before.get(&id));
      let cost = tokens(&line);
      (line, cost)
    };
    let mut lines: Vec<String> = Vec::new();
    let mut chosen: Vec<RecallChoice> = Vec::new();
    let mut spent = 0;
    let mut chosen_stems: Vec<&BTreeSet<String>> = Vec::new();
    for weighed in &core {
      let (line, cost) = printed(weighed);
      if spent + cost > budget {
        continue;
      }
      spent += cost;
      lines.push(line);
      chosen.push(choice(weighed, RecallPart::Core, false, marked.contains(&weighed.memory.id), cost));
      chosen_stems.push(&weighed.stems);
    }
    for weighed in &must {
      let (line, cost) = printed(weighed);
      spent += cost;
      lines.push(line);
      chosen.push(choice(weighed, RecallPart::Searched, true, marked.contains(&weighed.memory.id), cost));
      chosen_stems.push(&weighed.stems);
    }
    let mut searched: Vec<(String, i64)> = standing.iter().map(printed).collect();
    let offered: Vec<Offered<'_>> = standing
      .iter()
      .zip(&searched)
      .map(|(weighed, (_, cost))| Offered {
        relevance: weighed.rerank.or(weighed.activation),
        stems: &weighed.stems,
        cost: *cost,
      })
      .collect();
    let room = (budget - spent).max((budget as f64 * self.rules.searched_share) as i64);
    for place in diverse(&offered, &chosen_stems, self.rules.mmr_lambda, room) {
      let (weighed, (line, cost)) = (&standing[place], std::mem::take(&mut searched[place]));
      spent += cost;
      lines.push(line);
      chosen.push(choice(weighed, RecallPart::Searched, false, marked.contains(&weighed.memory.id), cost));
    }

    if ask.record.unwrap_or(true) {
      let handed: Vec<i64> = chosen.iter().filter(|c| !c.marked).map(|c| c.memory_id).collect();
      if !handed.is_empty() {
        self.hit(&mut tx, brain_id, &handed, ask.session_key.as_deref(), at).await?;
      }
    }
    // A turn's ask by words counted, and kept as a miss where even the widened search found nothing.
    if ask.record.unwrap_or(true) {
      self.count_ask(&mut tx, brain_id, Asked::Recall, &ask.words, searched_any).await?;
    }
    let unconsolidated_importance = self.unconsolidated_importance(&mut tx, brain_id).await?;
    self.commit(tx).await?;
    Ok(Recall {
      block: lines.join("\n"),
      chosen,
      token_count: spent,
      budget_tokens: budget,
      unconsolidated_importance,
      consolidation_due: unconsolidated_importance >= self.rules.consolidation_threshold,
      released,
    })
  }

  /// The rows this turn ends: each live row whose release condition the turn's words hold, moved to
  /// `invalidated` with the moment and the condition, in the recall's own transaction.
  async fn release_in(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    asked: &BTreeSet<String>,
    at: i64,
  ) -> Held<Vec<i64>> {
    if asked.is_empty() {
      return Ok(Vec::new());
    }
    let patterns: Vec<String> = asked.iter().map(|word| super::holding(word)).collect();
    // A row a holder left is never among these: only its holder's withdrawal ends it (docs/design.md,
    // 「What a holder leaves」), and a turn that says its release condition is handed it all the same. A fixed row
    // is left standing the same way.
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' \
       AND held_by IS NULL AND NOT fixed AND release_condition IS NOT NULL AND release_condition ILIKE ANY($2) \
       ORDER BY id"
    ))
    .bind(brain_id)
    .bind(&patterns)
    .fetch_all(&mut *conn)
    .await?;
    let mut released = Vec::new();
    for row in rows {
      let Some(condition) = row.release_condition.as_deref() else {
        continue;
      };
      if !holds(condition, asked, self.rules.condition_share) {
        continue;
      }
      sqlx::query(
        "UPDATE memories SET status = 'invalidated', valid_to = $2, superseded_at = $2, reason = $3 WHERE id = $1",
      )
        .bind(row.id)
        .bind(at)
        .bind(condition)
        .execute(&mut *conn)
        .await?;
      let memory = self.member_of(conn, brain_id, row.id).await?;
      publish(conn, "memory.moved", Some(&event_scope(brain_id)), &memory).await?;
      released.push(row.id);
    }
    Ok(released)
  }

  /// What each of these rows replaced lately: of the rows it superseded or retracted within the rules' window,
  /// the latest.
  async fn previous_values(
    &self,
    conn: &mut PgConnection,
    ids: &[i64],
    at: i64,
  ) -> Held<BTreeMap<i64, Previous>> {
    if ids.is_empty() {
      return Ok(BTreeMap::new());
    }
    let window = at - self.rules.previous_value_days * 86_400_000;
    let found: Vec<(i64, String, i64, String)> = sqlx::query_as(
      "SELECT DISTINCT ON (superseded_by) superseded_by, text, valid_to, status FROM memories \
       WHERE superseded_by = ANY($1) AND valid_to >= $2 AND status IN ('superseded', 'retracted') \
       ORDER BY superseded_by, id DESC",
    )
    .bind(ids)
    .bind(window)
    .fetch_all(&mut *conn)
    .await?;
    Ok(
      found
        .into_iter()
        .map(|(by, text, until, status)| {
          (
            by,
            Previous {
              text,
              until,
              status,
            },
          )
        })
        .collect(),
    )
  }

  /// A session folded or handed off: its marks cleared, so what it knew may attach to the next.
  pub async fn fold(&self, brain_id: i64, body: &Fold) -> Held<i64> {
    given("sessionKey", &body.session_key)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let cleared = sqlx::query("DELETE FROM handouts WHERE brain_id = $1 AND session_key = $2")
      .bind(brain_id)
      .bind(&body.session_key)
      .execute(&mut *tx)
      .await?
      .rows_affected();
    self.commit(tx).await?;
    Ok(cleared as i64)
  }

  /// The persona rendered: the active persona pieces in their layers' order and their own, joined by a blank
  /// line, the same bytes until a piece changes; the pieces of the layers named alone where any are.
  pub async fn persona(&self, brain_id: i64, layers: &[String]) -> Held<String> {
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let pieces: Vec<String> = if layers.is_empty() {
      sqlx::query_scalar(
        "SELECT m.text FROM memories m LEFT JOIN layers l ON l.id = m.layer_id \
         WHERE m.brain_id = $1 AND m.type = 'persona' AND m.status = $2 \
         ORDER BY l.position NULLS LAST, m.layer_id NULLS LAST, m.position, m.id",
      )
      .bind(brain_id)
      .bind(MemoryStatus::Active.name())
      .fetch_all(&mut *conn)
      .await?
    } else {
      let standing: Vec<String> =
        sqlx::query_scalar("SELECT name FROM layers WHERE brain_id = $1 AND name = ANY($2)")
          .bind(brain_id)
          .bind(layers)
          .fetch_all(&mut *conn)
          .await?;
      for name in layers {
        if !standing.contains(name) {
          return Err(Fault::NotFound(format!("Brain {brain_id} has no layer {name:?}.")));
        }
      }
      sqlx::query_scalar(
        "SELECT m.text FROM memories m JOIN layers l ON l.id = m.layer_id \
         WHERE m.brain_id = $1 AND m.type = 'persona' AND m.status = $2 AND l.name = ANY($3) \
         ORDER BY l.position, m.layer_id, m.position, m.id",
      )
      .bind(brain_id)
      .bind(MemoryStatus::Active.name())
      .bind(layers)
      .fetch_all(&mut *conn)
      .await?
    };
    Ok(pieces.iter().map(|piece| piece.trim_end()).collect::<Vec<_>>().join("\n\n"))
  }
}

/// A value a row replaced.
struct Previous {
  text: String,
  until: i64,
  status: String,
}

/// One memory as a line of the block: its id, its type, since when it holds, its words, and what it replaced
/// lately; a marked one carries its mark and no words.
fn line(memory: &Memory, marked: bool, previous: Option<&Previous>) -> String {
  let until = memory.valid_to.map(|to| format!(" until {}", day(to))).unwrap_or_default();
  let head = format!("- [#{} {} since {}{until}]", memory.id, memory.kind, day(memory.valid_from));
  if marked {
    return format!("{head} (handed to this session already)");
  }
  let heard = if memory.kind == "rumor" { "heard: " } else { "" };
  let mut line = format!("{head} {heard}{}", memory.text.trim());
  match previous {
    Some(previous) if previous.status == MemoryStatus::Retracted.name() => {
      line.push_str(&format!(" (before, retracted: {})", previous.text.trim()));
    }
    Some(previous) => {
      line.push_str(&format!(" (before, until {}: {})", day(previous.until), previous.text.trim()));
    }
    None => {}
  }
  line
}

/// A row as the answer names it.
fn choice(weighed: &Weighed, part: RecallPart, must: bool, marked: bool, token_count: i64) -> RecallChoice {
  RecallChoice {
    memory_id: weighed.memory.id,
    kind: weighed.memory.kind.clone(),
    part,
    score: weighed.relevance,
    vector_similarity: weighed.vector,
    activation: weighed.activation,
    rerank_score: weighed.rerank,
    must,
    marked,
    token_count,
  }
}

/// The least and the greatest of these values.
fn span(values: impl Iterator<Item = f64>) -> (f64, f64) {
  values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// Whether the turn's words hold a condition: at least `share` of the condition's words are among them.
fn holds(condition: &str, asked: &BTreeSet<String>, share: f64) -> bool {
  let mine = words(condition);
  if mine.is_empty() {
    return false;
  }
  let held = mine.intersection(asked).count() as f64 / mine.len() as f64;
  held >= share
}
