//! What a turn is handed (docs/design.md, 「Recall」) and a session's fold.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bmo_brain_client::{Fold, Memory, Probed, Recall, RecallAsk, RecallHealth};
use sqlx::{PgConnection, Postgres, Transaction};
use tokio::task::JoinSet;

use super::block::{Block, compose};
use super::brains::{brain_of, event_scope, given};
use super::cues::{Cues, Situation, holds};
use super::misses::Asked;
use super::ranking::{Weighed, active_before};
use super::reading::{Offering, Reading};
use super::recalls::{Stage, Watch};
use super::shared;
use super::sheets::sheet_rows;
use super::uses::mark;
use super::vectors::Query;
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::words::{index_words, widened};
use super::{Fault, Held, Store, now, publish};

/// The types the searched part never offers: the persona goes into a prompt by its own route, and an episode
/// is consolidation's material.
pub(super) const UNSEARCHED: [&str; 2] = ["persona", "episode"];

/// The most candidates the searched part reads before scoring.
const CANDIDATES_MOST: usize = 500;

/// The types owed to the item they are about: a row of one is handed to a turn that names the item, whatever
/// its activation and the budget say.
const OWED: [&str; 4] = ["followup", "promise", "check", "state"];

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

/// What the stages of one recall read of its turn.
#[derive(Clone, Copy)]
struct TurnRead<'a> {
  brain_id: i64,
  ask: &'a RecallAsk,
  purpose: Purpose,
  at: i64,
  reading: &'a Reading,
  situation: &'a Situation,
  core_ids: &'a BTreeSet<i64>,
  offering: Offering<'a>,
}

/// What a recall's search came to: the cues it ended on, what is owed, the rest, and whether any row was reached.
struct Search {
  cues: Cues,
  must: Vec<Weighed>,
  standing: Vec<Weighed>,
  any: bool,
}

/// What a recall is for: a turn's opening, a step of a turn under way, a learning's probe, or the turn of the
/// agent of the brain named, which this brain shares with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
  Turn,
  Step,
  Probe,
  Shared(i64),
}

impl Purpose {
  /// The brain of the agent a shared reading is for.
  fn reader(self) -> Option<i64> {
    match self {
      Self::Shared(reader) => Some(reader),
      _ => None,
    }
  }
}

impl Store {
  /// The rows a turn's cues reach, weighed: live rows of the searched types, not of the asking session's own
  /// making and not in the core, holding one of the cues' stems, carrying a recall condition one of the turn's
  /// words is in, or about a subject the cues name; taken in the cues' order up to the cap, and kept where a cue
  /// reaches them or the turn says their condition.
  async fn reached(
    &self,
    conn: &mut PgConnection,
    reading: &Reading,
    offering: Offering<'_>,
    cues: &Cues,
    asked: &BTreeSet<String>,
    core_ids: &BTreeSet<i64>,
  ) -> Held<Vec<Weighed>> {
    let (cue_stems, stem_weights) = cues.stem_weights();
    let (cue_subjects, subject_weights) = cues.subject_weights();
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

  /// What a turn of the agent of `reader` is handed of this brain: the searched part alone, of the rows this brain
  /// shares in the turn's room, marked for the session under the reader and counted as no use of them.
  pub async fn shared_recall(&self, brain_id: i64, reader: i64, ask: &RecallAsk) -> Held<Recall> {
    self.recall_for(brain_id, ask, Purpose::Shared(reader)).await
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

  /// A recall's stages in one transaction, committed early where the gateway is waited for: the core's rows, the
  /// search, the choice and the record.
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
    let reader = purpose.reader();
    if let Some(reader) = reader {
      brain_of(&mut tx, reader).await?;
    }
    let situation = Situation::read(&mut tx, brain_id, ask).await?;

    // The situations this turn holds, and with them the rows they end: a row whose release condition the turn
    // says is not handed out, and is moved to invalidated with that condition as its reason. The words of a
    // step or a probe are no one's word that a situation has come true, so they end nothing.
    let released = if purpose == Purpose::Turn {
      self.release_in(&mut tx, brain_id, &situation.asked, at).await?
    } else {
      Vec::new()
    };
    index_words(&mut tx, brain_id).await?;
    // Read once the rows this turn ends are ended, so none of them is among it.
    let reading = Reading::of(&mut tx, &self.reading, brain_id).await?;

    // What a shared reading may stand on, its room read off the ask: this brain may hold no subject for it.
    let allowed = match reader {
      Some(_) => {
        let room = ask.room.as_ref().filter(|room| room.kind == "room");
        Some(shared::allowed(&mut tx, brain_id, room.map_or("", |room| room.key.as_str())).await?)
      }
      None => None,
    };
    // A shared reading is the searched part alone.
    let core = match reader {
      Some(_) => Vec::new(),
      None => self.core_rows(&mut tx, brain_id, &situation).await?,
    };
    let core_ids: BTreeSet<i64> = core.iter().map(|row| row.id).collect();
    // A step and a probe are the searched part alone: the core's rows are neither printed nor searched.
    let core = if purpose == Purpose::Turn { self.members(&mut tx, core).await? } else { Vec::new() };

    let turn = TurnRead {
      brain_id,
      ask,
      purpose,
      at,
      reading: &reading,
      situation: &situation,
      core_ids: &core_ids,
      // The reader writes nothing into this brain, so nothing here is its session's own.
      offering: Offering {
        unsearched: &UNSEARCHED,
        opened_at: ask.session_opened_at.filter(|_| reader.is_none()),
        allowed: allowed.as_ref(),
      },
    };
    let (mut tx, mut found) = self.search(tx, watch, embedding, &turn).await?;

    // The reranker is waited for with nothing of the database held: what the recall has written so far, the rows
    // it released among it, is committed first.
    if !found.standing.is_empty() {
      let to_rank = self.reranker.configured() && !ask.words.trim().is_empty();
      match self.reranker.admit(&ask.words, self.recall_time().saturating_sub(watch.elapsed())) {
        Some(admitted) => {
          self.commit(tx).await?;
          watch.enter(Stage::Ranking);
          self.rerank(admitted, &ask.words, &mut found.standing).await;
          if to_rank {
            watch.ranked = Some(found.standing.first().is_some_and(|weighed| weighed.rerank.is_some()));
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
    let block = self
      .choose(&mut tx, &turn, budget, core, found.must, found.standing, &found.cues)
      .await?;

    if ask.record.unwrap_or(true) {
      self.record(&mut tx, &turn, &block, found.any).await?;
    }
    // Whether this brain's consolidation is due is its own agent's to hear.
    let (unconsolidated_importance, consolidation_due) = match reader {
      Some(_) => (0, false),
      None => {
        let importance = self.unconsolidated_importance(&mut tx, brain_id).await?;
        (importance, importance >= self.rules.consolidation_threshold)
      }
    };
    self.commit(tx).await?;
    Ok(Recall {
      block: block.lines.join("\n"),
      chosen: block.chosen,
      token_count: block.spent,
      budget_tokens: budget,
      unconsolidated_importance,
      consolidation_due,
      released,
    })
  }

  /// The rows handed now used, and the turn's ask by words counted, kept as a miss where even the widened
  /// search found nothing. A shared reading only marks them for its reader's session.
  async fn record(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    block: &Block,
    any: bool,
  ) -> Held<()> {
    let handed: Vec<i64> = block.chosen.iter().filter(|c| !c.marked).map(|c| c.memory_id).collect();
    if let Some(reader) = turn.purpose.reader() {
      if let Some(session) = turn.ask.session_key.as_deref().filter(|_| !handed.is_empty()) {
        mark(conn, reader, session, &handed, turn.at).await?;
      }
      return Ok(());
    }
    if !handed.is_empty() {
      self.hit(conn, turn.brain_id, &handed, turn.ask.session_key.as_deref(), turn.at).await?;
    }
    self.count_ask(conn, turn.brain_id, Asked::Recall, &turn.ask.words, any).await
  }

  /// The core: the room's situation rules and the head of each speaker's sheet, at most the cap of their facts;
  /// the room's rules and the rest are candidates of the searched part like any other row.
  async fn core_rows(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    situation: &Situation,
  ) -> Held<Vec<MemoryRow>> {
    let room = situation.room;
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
        .fetch_all(&mut *conn)
        .await?,
      );
    }
    // What a holder left stands on every turn of every room, by its holder's key and then its own (「What a
    // holder leaves」), ahead of the sheet heads and never among the searched part's candidates.
    core.extend(held_rows(conn, brain_id).await?);
    let mut core_ids: BTreeSet<i64> = core.iter().map(|row| row.id).collect();
    let cap = Some(self.rules.core_fact_cap.max(0));
    for speaker in &situation.speakers {
      for row in sheet_rows(conn, brain_id, *speaker, room, cap).await? {
        if core_ids.insert(row.id) {
          core.push(row);
        }
      }
    }
    Ok(core)
  }

  /// The searched part: the rows the turn's cues reach and the rows nearest its words in meaning. Where none
  /// stands, the turn's stems are widened to the brain's stems that share their beginning, and the search by
  /// cues runs once more. A walk from both then reaches across the subjects rows share and gives every candidate
  /// its activation.
  async fn search(
    &self,
    mut tx: Transaction<'static, Postgres>,
    watch: &mut Watch<'_>,
    mut embedding: JoinSet<Option<Query>>,
    turn: &TurnRead<'_>,
  ) -> Held<(Transaction<'static, Postgres>, Search)> {
    let TurnRead {
      brain_id,
      ask,
      purpose,
      at,
      reading,
      situation,
      core_ids,
      offering,
    } = *turn;
    let (asked, named) = (&situation.asked, &situation.named);
    let mut cues = Cues::over(reading, named, &situation.stems);
    let mut standing = self.reached(&mut tx, reading, offering, &cues, asked, core_ids).await?;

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
      for (memory, similarity) in self.nearest_offered(&mut tx, turn, query).await? {
        match standing.iter_mut().find(|weighed| weighed.memory.id == memory.id) {
          Some(weighed) => weighed.vector = similarity,
          None => {
            let mut weighed = self.weigh(memory, reading, &cues, asked);
            weighed.vector = similarity;
            standing.push(weighed);
          }
        }
      }
    }
    if standing.is_empty() {
      let wider = widened(&mut tx, brain_id, &situation.stems).await?;
      if !wider.is_empty() {
        let cue_stems: BTreeSet<String> = situation.stems.iter().cloned().chain(wider).collect();
        cues = Cues::over(reading, named, &cue_stems);
        standing = self.reached(&mut tx, reading, offering, &cues, asked, core_ids).await?;
      }
    }
    // What is owed to a named subject is a candidate however the cap on candidates fell.
    let owed = match purpose.reader() {
      Some(_) => Vec::new(),
      None => self.owed(&mut tx, brain_id, offering.opened_at, named, core_ids).await?,
    };
    let owed_ids: BTreeSet<i64> = owed.iter().map(|memory| memory.id).collect();
    for memory in owed {
      if !standing.iter().any(|weighed| weighed.memory.id == memory.id) {
        standing.push(self.weigh(memory, reading, &cues, asked));
      }
    }
    let any = !standing.is_empty();
    self
      .activate(&mut tx, reading, offering, &cues, asked, core_ids, &mut standing, at)
      .await?;

    // What is owed stands first, under no threshold; every other row is at the threshold or above.
    let (mut must, mut standing): (Vec<Weighed>, Vec<Weighed>) =
      standing.into_iter().partition(|weighed| owed_ids.contains(&weighed.memory.id));
    standing.retain(|weighed| weighed.activation.is_some_and(|a| a >= self.rules.actr_threshold));
    must.sort_by(active_before);
    standing.sort_by(active_before);
    Ok((
      tx,
      Search {
        cues,
        must,
        standing,
        any,
      },
    ))
  }

  /// The searched rows nearest the turn's words in meaning, nearest first, each with its cosine.
  async fn nearest_offered(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    query: &Query,
  ) -> Held<Vec<(Memory, Option<f64>)>> {
    let kept = usize::try_from(self.rules.vector_candidates.max(0)).unwrap_or(0);
    let near = self.nearest_live(conn, turn.brain_id, query, kept).await?;
    let ids: Vec<i64> = near.iter().map(|(id, _)| *id).collect();
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND id = ANY($2) AND status = 'active' \
       AND NOT node AND NOT (type = ANY($3)) AND ($4::bigint IS NULL OR created_at <= $4)"
    ))
    .bind(turn.brain_id)
    .bind(&ids)
    .bind(UNSEARCHED.map(str::to_owned).to_vec())
    .bind(turn.offering.opened_at)
    .fetch_all(&mut *conn)
    .await?;
    let cosine: BTreeMap<i64, f64> = near.into_iter().collect();
    let mut found = self.members(conn, rows).await?;
    found.retain(|memory| !turn.core_ids.contains(&memory.id) && turn.offering.allows(memory.id));
    found.sort_by(|a, b| {
      let (x, y) = (cosine.get(&a.id).copied().unwrap_or(0.0), cosine.get(&b.id).copied().unwrap_or(0.0));
      y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal).then(a.id.cmp(&b.id))
    });
    found.truncate(kept);
    Ok(
      found
        .into_iter()
        .map(|memory| {
          let similarity = cosine.get(&memory.id).copied();
          (memory, similarity)
        })
        .collect(),
    )
  }

  /// The block chosen for the turn, a step's and a shared reading's cut to what the session was not handed
  /// yet.
  #[allow(clippy::too_many_arguments)]
  async fn choose(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    budget: i64,
    core: Vec<Memory>,
    mut must: Vec<Weighed>,
    mut standing: Vec<Weighed>,
    cues: &Cues,
  ) -> Held<Block> {
    let session = &turn.ask.session_key;
    // One step or shared reading of a session at a time from here, so those that run at once hand a row once. A
    // whole recall takes no lock: it can still hold the rows it released, which a step holding the lock may wait
    // for.
    let reader = turn.purpose.reader();
    let once = turn.purpose == Purpose::Step || reader.is_some();
    let marks_of = reader.unwrap_or(turn.brain_id);
    if let (true, Some(session)) = (once, session) {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(marks_of.to_string())
        .bind(session)
        .execute(&mut *conn)
        .await?;
    }

    // The marks: what this session was handed before, in these versions.
    let marked: BTreeSet<i64> = match session {
      Some(session) => {
        sqlx::query_scalar("SELECT memory_id FROM handouts WHERE brain_id = $1 AND session_key = $2")
          .bind(marks_of)
          .bind(session)
          .fetch_all(&mut *conn)
          .await?
          .into_iter()
          .collect()
      }
      None => BTreeSet::new(),
    };

    // A step and a shared reading hand only what the session was not handed yet, cut as the whole was.
    if once {
      must.retain(|weighed| !marked.contains(&weighed.memory.id));
      standing.retain(|weighed| !marked.contains(&weighed.memory.id));
    }

    let core: Vec<Weighed> = core
      .into_iter()
      .map(|memory| self.weigh(memory, turn.reading, cues, &turn.situation.asked))
      .collect();
    let replacing: Vec<i64> = core
      .iter()
      .chain(&must)
      .chain(&standing)
      .map(|weighed| &weighed.memory)
      .filter(|memory| !marked.contains(&memory.id) && !memory.supersedes.is_empty())
      .map(|memory| memory.id)
      .collect();
    // A replaced row's words were never held to the sharing condition.
    let replacing = if reader.is_some() { Vec::new() } else { replacing };
    let before = self.previous_values(conn, &replacing, turn.at).await?;
    Ok(compose(&self.rules, budget, [&core, &must, &standing], &marked, &before))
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
}
