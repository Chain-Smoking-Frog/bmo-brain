//! What a turn is handed (docs/design.md, 「Recall」), a session's fold, and the persona rendered
//! (docs/design.md, 「Persona and lore」).

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{Fold, Memory, MemoryStatus, Recall, RecallAsk, RecallChoice, RecallPart};
use sqlx::PgConnection;

use super::brains::{brain_of, event_scope, given, subject_id};
use super::misses::Asked;
use super::rules::{Rules, tokens};
use super::sheets::sheet_rows;
use super::spread::Spreading;
use super::vectors::fuse;
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::words::{index_words, overlap, row_stems, stems, widened};
use super::{Fault, Held, Store, now, publish};

/// The types the searched part never offers: the persona goes into a prompt by its own route, and an episode
/// is consolidation's material.
const UNSEARCHED: [&str; 2] = ["persona", "episode"];

/// The most candidates the searched part reads before scoring.
const CANDIDATES_MOST: i64 = 500;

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

  /// The number of the brain's live memories.
  pub(crate) fn live(&self) -> i64 {
    self.live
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
  stems: BTreeSet<String>,
  relevance: f64,
  reached: bool,
  /// Its cosine with the turn's words, where it is among the rows nearest them.
  vector: Option<f64>,
  /// Its Reciprocal Rank Fusion score over the word and the vector lists.
  fused: f64,
}

/// The order of the word list: relevance, highest first; then importance, highest first; then the latest use, a
/// row never used after the used ones; then the id.
fn before(a: &Weighed, b: &Weighed) -> std::cmp::Ordering {
  b.relevance
    .partial_cmp(&a.relevance)
    .unwrap_or(std::cmp::Ordering::Equal)
    .then(b.memory.importance.cmp(&a.memory.importance))
    .then(b.memory.last_used_at.cmp(&a.memory.last_used_at))
    .then(a.memory.id.cmp(&b.memory.id))
}

/// The order of the searched part: the fused score, highest first; then importance, then the latest use, then
/// the id.
fn fused_before(a: &Weighed, b: &Weighed) -> std::cmp::Ordering {
  b.fused
    .partial_cmp(&a.fused)
    .unwrap_or(std::cmp::Ordering::Equal)
    .then(b.memory.importance.cmp(&a.memory.importance))
    .then(b.memory.last_used_at.cmp(&a.memory.last_used_at))
    .then(a.memory.id.cmp(&b.memory.id))
}

/// Whether a row is an old rumor nobody uses: a `rumor` neither used nor written within the rules' fade span
/// before the moment, whose rank fades (docs/design.md, 「Use」).
fn faded(memory: &Memory, rules: &Rules, at: i64) -> bool {
  let span = rules.rumor_fade_days.max(0).saturating_mul(24 * 60 * 60 * 1_000);
  let touched = memory.last_used_at.unwrap_or(memory.created_at).max(memory.created_at);
  memory.kind == "rumor" && at.saturating_sub(touched) >= span
}

impl Store {
  /// A row weighed for the turn: what the cues spread to it, the most a cue set gives where the turn says its
  /// condition.
  fn weigh(&self, memory: Memory, cues: &Cues, asked: &BTreeSet<String>) -> Weighed {
    let rules = &self.rules;
    let stems = row_stems(&memory.text, memory.recall_condition.as_deref());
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
      fused: 0.0,
    }
  }

  /// The rows a turn's cues reach, weighed: live rows of the searched types, not of the asking session's own
  /// making and not in the core, holding one of the cues' stems, carrying a recall condition one of the turn's
  /// words is in, or about a subject the cues name; read in the cues' order up to the cap, and kept where a cue
  /// reaches them or the turn says their condition.
  async fn reached(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    opened_at: Option<i64>,
    cues: &Cues,
    asked: &BTreeSet<String>,
    core_ids: &BTreeSet<i64>,
  ) -> Held<Vec<Weighed>> {
    let (cue_stems, stem_weights) = cues.stem_weights();
    let (cue_subjects, subject_weights) = cues.subject_weights();
    if cue_stems.is_empty() && asked.is_empty() && cue_subjects.is_empty() {
      return Ok(Vec::new());
    }
    let patterns: Vec<String> = asked.iter().map(|word| super::holding(word)).collect();
    // A row whose condition the turn may say comes first, the cap never cutting it for a row the cues reach.
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' \
       AND NOT (type = ANY($2)) AND ($3::bigint IS NULL OR created_at <= $3) \
       AND (words && $4 OR recall_condition ILIKE ANY($5) \
            OR id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = ANY($6))) \
       ORDER BY COALESCE(recall_condition ILIKE ANY($5), false) DESC, {} LIMIT $9",
      cue_order(4, 7, 6, 8)
    ))
    .bind(brain_id)
    .bind(UNSEARCHED.map(str::to_owned).to_vec())
    .bind(opened_at)
    .bind(&cue_stems)
    .bind(&patterns)
    .bind(&cue_subjects)
    .bind(&stem_weights)
    .bind(&subject_weights)
    .bind(CANDIDATES_MOST)
    .fetch_all(&mut *conn)
    .await?;
    let mut members = self.members(conn, rows).await?;
    members.retain(|memory| !core_ids.contains(&memory.id));
    Ok(
      members
        .into_iter()
        .map(|memory| self.weigh(memory, cues, asked))
        .filter(|weighed| weighed.reached)
        .collect(),
    )
  }

  /// The rows spread to from the standing candidates across subject links (「Recall」), added to them: each
  /// candidate spreads its relevance, or for a row found by meaning alone its cosine times the most a cue set
  /// gives, whichever is greater; a row reached so stands with what its cues give it and the activation it was
  /// reached with, as one the cues reach.
  #[allow(clippy::too_many_arguments)]
  async fn spread_into(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    opened_at: Option<i64>,
    cues: &Cues,
    asked: &BTreeSet<String>,
    core_ids: &BTreeSet<i64>,
    standing: &mut Vec<Weighed>,
  ) -> Held<()> {
    let most = cues.most();
    let mut seeds: Vec<(i64, f64)> = standing
      .iter()
      .map(|weighed| {
        (weighed.memory.id, weighed.relevance.max(weighed.vector.unwrap_or(0.0).max(0.0) * most))
      })
      .filter(|(_, activation)| *activation > 0.0)
      .collect();
    seeds.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    let spreading = Spreading {
      seeds,
      crossed: cues.subjects.keys().copied().collect(),
      visited: standing
        .iter()
        .map(|weighed| weighed.memory.id)
        .chain(core_ids.iter().copied())
        .collect(),
      live: cues.live(),
      unsearched: UNSEARCHED.map(str::to_owned).to_vec(),
      opened_at,
    };
    for (memory, activation) in self.spread(conn, brain_id, spreading).await? {
      let mut weighed = self.weigh(memory, cues, asked);
      weighed.relevance += activation;
      weighed.reached = true;
      standing.push(weighed);
    }
    Ok(())
  }

  /// A turn's recall: the core that stands on every turn of the room, and the searched part under the budget.
  pub async fn recall(&self, brain_id: i64, ask: &RecallAsk) -> Held<Recall> {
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
    // The turn's words embedded before anything of the brain is held, so the gateway's answer holds nothing up.
    let query = self.query_vector(&ask.words).await;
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
    let mut named: Vec<i64> = room.into_iter().chain(speakers.iter().copied()).collect();
    named.sort_unstable();
    named.dedup();
    let asked = words(&ask.words);
    let turn_stems = stems(&ask.words);

    // The situations this turn holds, and with them the rows they end: a row whose release condition the turn
    // says is not handed out, and is moved to invalidated with that condition as its reason.
    let released = self.release_in(&mut tx, brain_id, &asked, at).await?;
    index_words(&mut tx, brain_id).await?;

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
    let core = self.members(&mut tx, core).await?;

    // The searched part: the rows the turn's cues reach, the rows nearest its words in meaning, and the rows
    // spread to from both across subject links. Where none stands, the turn's stems are widened to the brain's
    // stems that share their beginning, and the search by cues and the spreading run once more.
    let opened_at = ask.session_opened_at;
    let mut cues = Cues::read(&mut tx, brain_id, &named, &turn_stems).await?;
    let mut standing = self.reached(&mut tx, brain_id, opened_at, &cues, &asked, &core_ids).await?;

    // The rows nearest the turn's words in meaning: a second ranked list, fused with the word list by
    // Reciprocal Rank Fusion into the searched part's order.
    let mut vector_list: Vec<(i64, f64)> = Vec::new();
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
        vector_list.push((memory.id, similarity.unwrap_or(0.0)));
        match standing.iter_mut().find(|weighed| weighed.memory.id == memory.id) {
          Some(weighed) => weighed.vector = similarity,
          None => {
            let mut weighed = self.weigh(memory, &cues, &asked);
            weighed.vector = similarity;
            standing.push(weighed);
          }
        }
      }
    }
    self
      .spread_into(&mut tx, brain_id, opened_at, &cues, &asked, &core_ids, &mut standing)
      .await?;
    if standing.is_empty() {
      let wider = widened(&mut tx, brain_id, &turn_stems).await?;
      if !wider.is_empty() {
        let cue_stems: BTreeSet<String> = turn_stems.iter().cloned().chain(wider).collect();
        cues = Cues::read(&mut tx, brain_id, &named, &cue_stems).await?;
        standing = self.reached(&mut tx, brain_id, opened_at, &cues, &asked, &core_ids).await?;
        self
          .spread_into(&mut tx, brain_id, opened_at, &cues, &asked, &core_ids, &mut standing)
          .await?;
      }
    }
    let searched_any = !standing.is_empty();

    // The word list: the rows a cue, a said condition or the spreading reaches, in relevance order.
    standing.sort_by(before);
    let word_list: Vec<(i64, f64)> = standing
      .iter()
      .filter(|weighed| weighed.reached)
      .map(|weighed| (weighed.memory.id, weighed.relevance))
      .collect();
    let fused = fuse(&[&word_list, &vector_list], self.rules.rrf_k);
    for weighed in &mut standing {
      weighed.fused = fused.get(&weighed.memory.id).copied().unwrap_or(0.0);
      if faded(&weighed.memory, &self.rules, at) {
        weighed.fused *= self.rules.rumor_fade_weight;
      }
    }
    standing.sort_by(fused_before);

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

    // The block: the core first, then the searched part by Maximal Marginal Relevance over that order, under
    // the budget and a subject's cap.
    let mut lines: Vec<String> = Vec::new();
    let mut chosen: Vec<RecallChoice> = Vec::new();
    let mut spent = 0;
    let mut per_subject: BTreeMap<i64, i64> = BTreeMap::new();
    let mut chosen_stems: Vec<BTreeSet<String>> = Vec::new();
    for memory in core {
      let weighed = self.weigh(memory, &cues, &asked);
      let memory = &weighed.memory;
      let is_marked = marked.contains(&memory.id);
      let line = self.line(&mut tx, memory, is_marked, at).await?;
      let cost = tokens(&line);
      if spent + cost > budget {
        continue;
      }
      spent += cost;
      lines.push(line);
      chosen.push(RecallChoice {
        memory_id: memory.id,
        kind: memory.kind.clone(),
        part: RecallPart::Core,
        score: weighed.relevance,
        vector_similarity: weighed.vector,
        fused_score: None,
        marked: is_marked,
        token_count: cost,
      });
      chosen_stems.push(weighed.stems);
    }
    let (least, most) = span(standing.iter().map(|weighed| weighed.fused));
    let rescaled = |fused: f64| if most > least { (fused - least) / (most - least) } else { 1.0 };
    let lambda = self.rules.mmr_lambda;
    while !standing.is_empty() {
      let marginal = |weighed: &Weighed| {
        let likest = chosen_stems.iter().map(|stems| overlap(&weighed.stems, stems)).fold(0.0, f64::max);
        lambda * rescaled(weighed.fused) - (1.0 - lambda) * likest
      };
      // The first of the order with the greatest marginal value: the order breaks every tie.
      let mut next = 0;
      let mut best = marginal(&standing[0]);
      for (index, weighed) in standing.iter().enumerate().skip(1) {
        let value = marginal(weighed);
        if value > best {
          next = index;
          best = value;
        }
      }
      let weighed = standing.remove(next);
      let memory = &weighed.memory;
      if memory
        .subjects
        .iter()
        .any(|s| per_subject.get(&s.id).copied().unwrap_or(0) >= self.rules.subject_cap)
      {
        continue;
      }
      let is_marked = marked.contains(&memory.id);
      let line = self.line(&mut tx, memory, is_marked, at).await?;
      let cost = tokens(&line);
      if spent + cost > budget {
        continue;
      }
      spent += cost;
      for subject in &memory.subjects {
        *per_subject.entry(subject.id).or_default() += 1;
      }
      lines.push(line);
      chosen.push(RecallChoice {
        memory_id: memory.id,
        kind: memory.kind.clone(),
        part: RecallPart::Searched,
        score: weighed.relevance,
        vector_similarity: weighed.vector,
        fused_score: Some(weighed.fused),
        marked: is_marked,
        token_count: cost,
      });
      chosen_stems.push(weighed.stems);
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
    // 「What a holder leaves」), and a turn that says its release condition is handed it all the same.
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' \
       AND held_by IS NULL AND release_condition IS NOT NULL AND release_condition ILIKE ANY($2) ORDER BY id"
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

  /// One memory as a line of the block: its id, its type, since when it holds, its words, and what it
  /// replaced lately; a marked one carries its mark and no words.
  async fn line(&self, conn: &mut PgConnection, memory: &Memory, marked: bool, at: i64) -> Held<String> {
    let until = memory.valid_to.map(|to| format!(" until {}", day(to))).unwrap_or_default();
    let head = format!("- [#{} {} since {}{until}]", memory.id, memory.kind, day(memory.valid_from));
    if marked {
      return Ok(format!("{head} (handed to this session already)"));
    }
    let heard = if memory.kind == "rumor" { "heard: " } else { "" };
    let mut line = format!("{head} {heard}{}", memory.text.trim());
    let window = at - self.rules.previous_value_days * 86_400_000;
    let previous: Option<(String, i64, String)> = sqlx::query_as(
      "SELECT text, valid_to, status FROM memories WHERE superseded_by = $1 AND valid_to >= $2 \
       AND status IN ('superseded', 'retracted') ORDER BY id DESC LIMIT 1",
    )
    .bind(memory.id)
    .bind(window)
    .fetch_optional(&mut *conn)
    .await?;
    match previous {
      Some((text, _, status)) if status == MemoryStatus::Retracted.name() => {
        line.push_str(&format!(" (before, retracted: {})", text.trim()));
      }
      Some((text, until, _)) => line.push_str(&format!(" (before, until {}: {})", day(until), text.trim())),
      None => {}
    }
    Ok(line)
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
