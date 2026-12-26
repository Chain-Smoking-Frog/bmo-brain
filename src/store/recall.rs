//! What a turn is handed (docs/design.md, 「Recall」) and a session's fold.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use bmo_brain_client::{Explained, Fold, Memory, Moment, Only, Probed, Recall, RecallAsk, RecallHealth};
use sqlx::{PgConnection, Postgres, Transaction};
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, timeout_at};

use super::block::{Block, compose};
use super::brains::{brain_of, given};
use super::cues::{Cues, Situation};
use super::experience::Recollection;
use super::matching::{Matched, Nodes, Turned, UNTIED, instruction};
use super::misses::Asked;
use super::ranking::{DAY_MS, Weighed, active_before};
use super::reading::{Offering, Reading};
use super::readings::{Likeness, Question, Scored, Waiting, reading_places};
use super::recalls::{Progress, Stage, Watch};
use super::rules::Rules;
use super::score::{Signals, score};
use super::shared;
use super::sheets::sheet_rows;
use super::uses::mark;
use super::vectors::{Asking, Query, dot};
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::words::{index_words, widened};
use super::{Fault, Held, Store, now};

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

/// The one place a recall's answer leaves by.
#[derive(Default)]
enum Slot {
  #[default]
  Open,
  /// The recall's own answer, ready to leave while its record is written.
  Answered(Box<Recall>),
  /// The caller has taken what it sends.
  Closed,
}

#[derive(Clone, Default)]
struct Place(Arc<Mutex<Slot>>);

impl Place {
  fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
    self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
  }

  fn open(&self) -> bool {
    matches!(*self.slot(), Slot::Open)
  }

  /// The recall's own answer put in place; false where another left already.
  fn offer(&self, answer: &Recall) -> bool {
    let mut slot = self.slot();
    if matches!(*slot, Slot::Closed) {
      return false;
    }
    *slot = Slot::Answered(Box::new(answer.clone()));
    true
  }

  /// The place closed, with the recall's own answer where it was there.
  fn close(&self) -> Option<Recall> {
    match std::mem::replace(&mut *self.slot(), Slot::Closed) {
      Slot::Answered(answer) => Some(*answer),
      _ => None,
    }
  }
}

fn joined<T>(done: Option<Result<Held<T>, JoinError>>) -> Held<T> {
  match done {
    Some(Ok(answer)) => answer,
    Some(Err(why)) => Err(Fault::Failed(why.to_string())),
    None => Err(Fault::Failed("a recall's task is gone".to_owned())),
  }
}

/// A task's answer, waited for until `by` where that is given; past it the task runs on by itself.
async fn within<T: 'static>(by: Option<Instant>, set: &mut JoinSet<T>) -> Option<Result<T, JoinError>> {
  let Some(by) = by else {
    return set.join_next().await;
  };
  timeout_at(by, set.join_next()).await.unwrap_or_else(|_| {
    set.detach_all();
    None
  })
}

/// An answer holding nothing.
fn nothing(budget: i64) -> Recall {
  Recall {
    block: String::new(),
    chosen: Vec::new(),
    token_count: 0,
    budget_tokens: budget,
    unconsolidated_importance: 0,
    consolidation_due: false,
    ending: Vec::new(),
    explain: None,
  }
}

/// The rows a session was handed already, in these versions.
async fn handed_to(conn: &mut PgConnection, brain_id: i64, session: &str) -> Held<BTreeSet<i64>> {
  let ids: Vec<i64> =
    sqlx::query_scalar("SELECT memory_id FROM handouts WHERE brain_id = $1 AND session_key = $2")
      .bind(brain_id)
      .bind(session)
      .fetch_all(conn)
      .await?;
  Ok(ids.into_iter().collect())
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
  offering: Offering<'a>,
}

impl TurnRead<'_> {
  /// Whether the ask takes such a row: instructions alone, everything but them, or either.
  fn takes(&self, memory: &Memory) -> bool {
    match self.ask.only {
      Some(Only::Instructions) => instruction(memory),
      Some(Only::Memories) => !instruction(memory),
      None => true,
    }
  }
}

/// The vectors a recall waits for: the turn's words whole, and their last pieces.
struct Embedding {
  whole: JoinSet<Option<Query>>,
  pieces: JoinSet<Vec<Vec<f32>>>,
}

/// What the searched part's rows are held to.
struct Given<'a> {
  matched: &'a Matched,
  cues: &'a Cues,
  owed: &'a BTreeSet<i64>,
  /// Whether the turn's words were found by meaning.
  meant: bool,
}

/// What a recall's search came to: the cues it ended on, the core, what is owed, the rest, what the turn matched
/// and whether any row was reached.
struct Search {
  cues: Cues,
  matched: Matched,
  core: Vec<Memory>,
  must: Vec<Weighed>,
  standing: Vec<Weighed>,
  any: bool,
  /// The turn's words as a vector, where they were embedded.
  query: Option<Query>,
  /// The vectors of the words' last pieces, where the brain's nodes or past asks had them embedded.
  pieces: Vec<Vec<f32>>,
  /// What the past asks like the turn needed and had no need of.
  recollection: Recollection,
}

/// The rows chosen for a turn: the block, the rows offered to it part by part, and those appended past it.
struct Chosen {
  block: Block,
  offered: [Vec<Weighed>; 4],
  appended: Vec<Weighed>,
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
  /// What a kept recall's row says it was for.
  fn name(self) -> &'static str {
    match self {
      Self::Turn => "turn",
      Self::Step => "step",
      Self::Probe => "probe",
      Self::Shared(_) => "shared",
    }
  }

  /// The brain of the agent a shared reading is for.
  fn reader(self) -> Option<i64> {
    match self {
      Self::Shared(reader) => Some(reader),
      _ => None,
    }
  }
}

/// The lineages of the rows the block holds of those offered to it.
fn lineages(block: &Block, offered: &[Vec<Weighed>; 4]) -> Vec<i64> {
  block
    .chosen
    .iter()
    .filter_map(|choice| offered.iter().flatten().find(|m| m.memory.id == choice.memory_id))
    .map(|weighed| weighed.memory.lineage_id)
    .collect()
}

/// What the score reads of a row against the turn.
fn signals(
  rules: &Rules,
  weighed: &Weighed,
  situation: &Situation,
  past: &Recollection,
  at: i64,
) -> Signals {
  let memory = &weighed.memory;
  // Whether the row is about a subject of this kind, and whether the turn names one of them.
  let bound = |kind: &str, named: &BTreeSet<i64>| {
    let mut mine = memory.subjects.iter().filter(|subject| subject.kind == kind).peekable();
    let any = mine.peek().is_some();
    (any, mine.any(|subject| named.contains(&subject.id)))
  };
  let (_, speaker) = bound("person", &situation.people);
  let (in_rooms, here) = bound("room", &situation.people);
  let (of_repositories, repository) = bound("repository", &situation.others);
  let likeness = |cosine: Option<f64>| {
    cosine.map_or(0.0, |cosine| (cosine - rules.past_floor).max(0.0) * rules.past_scale)
  };
  Signals {
    cosine: weighed.vector.unwrap_or(0.0),
    rerank: weighed.rerank,
    speaker,
    other_room: in_rooms && !here,
    repository,
    other_repository: of_repositories && !repository,
    importance: memory.importance,
    age_days: at.saturating_sub(memory.created_at) as f64 / DAY_MS,
    needed: likeness(past.needed(memory.lineage_id)),
    passed: likeness(past.passed(memory.lineage_id)),
  }
}

impl Store {
  /// The rows a turn's cues reach, weighed: live rows of the searched types, not of the asking session's own
  /// making and not in the core, holding one of the cues' stems or about a subject the cues name; taken in the cues'
  /// order up to the cap, and kept where a cue reaches them.
  async fn reached(
    &self,
    conn: &mut PgConnection,
    reading: &Reading,
    offering: Offering<'_>,
    cues: &Cues,
    core_ids: &BTreeSet<i64>,
  ) -> Held<Vec<Weighed>> {
    let (cue_stems, stem_weights) = cues.stem_weights();
    let (cue_subjects, subject_weights) = cues.subject_weights();
    let ids = reading.candidates(
      offering,
      (&cue_stems, &stem_weights),
      (&cue_subjects, &subject_weights),
      CANDIDATES_MOST,
    );
    let mut members = self.members_of(conn, &ids).await?;
    members.retain(|memory| !core_ids.contains(&memory.id));
    Ok(
      members
        .into_iter()
        .map(|memory| self.weigh(memory, reading, cues))
        .filter(|weighed| weighed.reached)
        .collect(),
    )
  }

  /// The live rows owed to these subjects, outside the core: what is owed to an item among them, the rules of a
  /// room or a person among them, and the names of a person among them, a person's rule or name about a room only
  /// where one of its rooms is among them.
  async fn owed(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    opened_at: Option<i64>,
    named: &[i64],
  ) -> Held<Vec<Memory>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' \
       AND ($3::bigint IS NULL OR created_at <= $3) AND id IN (SELECT ms.memory_id FROM memory_subjects ms \
       JOIN subjects s ON s.id = ms.subject_id JOIN memories m ON m.id = ms.memory_id WHERE s.id = ANY($4) \
       AND (s.type = 'item' AND m.type = ANY($2) OR m.type = 'rule' AND (s.type = 'room' \
         OR s.type = 'person' AND NOT EXISTS (SELECT 1 FROM memory_subjects r JOIN subjects rs \
           ON rs.id = r.subject_id WHERE r.memory_id = m.id AND rs.type = 'room')) \
       OR m.type = 'name' AND s.type = 'person' AND (NOT EXISTS (SELECT 1 FROM memory_subjects r \
           JOIN subjects rs ON rs.id = r.subject_id WHERE r.memory_id = m.id AND rs.type = 'room') \
         OR EXISTS (SELECT 1 FROM memory_subjects r JOIN subjects rs ON rs.id = r.subject_id \
           WHERE r.memory_id = m.id AND rs.type = 'room' AND rs.id = ANY($4)))))"
    ))
    .bind(brain_id)
    .bind(OWED.map(str::to_owned).to_vec())
    .bind(opened_at)
    .bind(named)
    .fetch_all(&mut *conn)
    .await?;
    self.members(conn, rows).await
  }

  /// The instructions a turn is given before the sheet heads: of the room's situation rows and what holders
  /// left, those that attach, then every other instruction a matched node attaches. A step is given the matched
  /// ones alone: the rows standing on every turn are its opening's, or searched where it has no room.
  async fn instructions(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    matched: &Matched,
  ) -> Held<Vec<Memory>> {
    let mut found: Vec<Memory> = Vec::new();
    // A probe's row is looked for in the search alone.
    if turn.purpose.reader().is_some() || turn.purpose == Purpose::Probe {
      return Ok(found);
    }
    let step = turn.purpose == Purpose::Step;
    let standing = self.standing_rows(conn, turn.brain_id, turn.situation.room).await?;
    let mut members = self.members(conn, standing).await?;
    // A step prints ahead of its search only what a measured node attaches.
    let now = |memory: &Memory| {
      matched.attaches(memory) && (!step || !matched.standing(memory) && matched.measured(memory))
    };
    members.retain(|memory| now(memory));
    found.append(&mut members);
    let ids: BTreeSet<i64> = matched
      .attaching_nodes()
      .into_iter()
      .flat_map(|node| turn.reading.tied_to(node))
      .copied()
      .filter(|id| !found.iter().any(|memory| memory.id == *id))
      .collect();
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ANY($1) AND status = 'active' \
       AND (held_by IS NOT NULL OR type IN ('rule', 'situation')) AND ($2::bigint IS NULL OR created_at <= $2) \
       ORDER BY importance DESC, id"
    ))
    .bind(ids.into_iter().collect::<Vec<i64>>())
    .bind(turn.offering.opened_at)
    .fetch_all(&mut *conn)
    .await?;
    let mut members = self.members(conn, rows).await?;
    members.retain(|memory| {
      !step && matched.always_tied(memory) && matched.attaches(memory)
        || !matched.standing(memory) && now(memory)
    });
    found.append(&mut members);
    Ok(found)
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

  /// How long before `recall_ms` a moment of a recall comes.
  fn before_end(&self, ms: i64) -> Duration {
    self.recall_time().saturating_sub(Duration::from_millis(u64::try_from(ms).unwrap_or(0)))
  }

  /// A turn's and a step's recall are counted for the health answer, a probe handing no one anything, and are
  /// answered within `recall_ms`; a probe and an explained ask are waited for as long as they take.
  async fn recall_for(&self, brain_id: i64, ask: &RecallAsk, purpose: Purpose) -> Held<Recall> {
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
    let explain = ask.explain == Some(true);
    if explain && ask.record != Some(false) {
      return Err(Fault::BadRequest("explain is asked with record false.".to_owned()));
    }
    let timed = purpose != Purpose::Probe && !explain;
    let mut watch = self.recalls.watch(timed);
    if timed {
      watch.keeping(self.clone(), brain_id, purpose.name());
    }
    let answer = if timed {
      self.raced(&mut watch, brain_id, ask, purpose, budget).await
    } else {
      self.recalled(watch.progress(), None, brain_id, ask, purpose, budget).await
    };
    match &answer {
      Err(Fault::BadRequest(_) | Fault::NotFound(_)) => watch.refused(),
      Err(_) => watch.failed(),
      Ok(_) => watch.ended(),
    }
    answer
  }

  /// The recall on a task of its own, which ends with a caller that leaves, and what is sent where it has no
  /// answer in time: its own answer where that is ready, else the short one, else nothing. An answer sent before
  /// its task ended leaves the task to run on, to record it or, another having left, to roll back.
  async fn raced(
    &self,
    watch: &mut Watch<'_>,
    brain_id: i64,
    ask: &RecallAsk,
    purpose: Purpose,
    budget: i64,
  ) -> Held<Recall> {
    let started = watch.progress().started();
    let short_at = started + self.before_end(self.rules.short_before_ms);
    let answer_at = started + self.before_end(self.rules.answer_before_ms);
    let place = Place::default();
    let mut whole = JoinSet::new();
    {
      let (store, progress, place, ask) =
        (self.clone(), watch.progress().clone(), place.clone(), ask.clone());
      whole.spawn(async move {
        let answer = store.recalled(&progress, Some(&place), brain_id, &ask, purpose, budget).await;
        // A failure past the answer's leaving has no caller to hear it.
        if let Err(why) = &answer
          && !place.open()
        {
          eprintln!("bmo-brain: a recall answered already failed: {why}");
        }
        answer
      });
    }
    if let Ok(done) = timeout_at(short_at, whole.join_next()).await {
      return joined(done);
    }
    let mut short = JoinSet::new();
    if place.open() {
      let (store, ask) = (self.clone(), ask.clone());
      short.spawn(async move { store.short_recall(brain_id, &ask, purpose, budget).await });
    }
    let mut shortened = None;
    let end = tokio::time::sleep_until(answer_at);
    tokio::pin!(end);
    loop {
      tokio::select! {
        done = whole.join_next() => return joined(done),
        Some(done) = short.join_next() => shortened = Some(done),
        () = &mut end => break,
      }
    }
    let own = place.close();
    whole.detach_all();
    if let Some(answer) = own {
      return Ok(answer);
    }
    let answer = match shortened.or_else(|| short.try_join_next()) {
      Some(done) => joined(Some(done)),
      None => Ok(nothing(budget)),
    };
    if answer.is_ok() {
      watch.short();
    }
    answer
  }

  /// What a recall with no answer of its own in time is handed: of a turn the rows that stand before every turn,
  /// the speakers' sheet heads and what is owed, of a step what is owed and not handed yet, of a shared reading
  /// nothing. It reads what that takes, waits for no held brain and records nothing.
  async fn short_recall(
    &self,
    brain_id: i64,
    ask: &RecallAsk,
    purpose: Purpose,
    budget: i64,
  ) -> Held<Recall> {
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    if purpose.reader().is_some() {
      return Ok(nothing(budget));
    }
    let situation = Situation::read(&mut conn, brain_id, ask).await?;
    let (reading, nodes) = self.last_held(brain_id);
    let turned = Turned {
      stems: &situation.stems,
      concepts: &ask.concepts,
      people: situation.people.clone(),
      others: situation.others.clone(),
      declared: reading.declared(),
      muted: reading.muted(),
    };
    let matched = self.matched(nodes, turned, &[]);
    let turn = TurnRead {
      brain_id,
      ask,
      purpose,
      at: now(),
      reading: &reading,
      situation: &situation,
      offering: Offering {
        unsearched: &UNSEARCHED,
        opened_at: ask.session_opened_at,
        allowed: None,
      },
    };
    let owed = self.owed(&mut conn, brain_id, turn.offering.opened_at, &situation.named).await?;
    let mut core = self.instructions(&mut conn, &turn, &matched).await?;
    core.retain(|memory| matched.standing(memory));
    core.retain(|memory| memory.held_by.is_some() || !owed.iter().any(|owed| owed.id == memory.id));
    let mut core_ids: BTreeSet<i64> = core.iter().map(|memory| memory.id).collect();
    if purpose == Purpose::Step && ask.room.is_some() {
      let rows = self.standing_rows(&mut conn, brain_id, situation.room).await?;
      core_ids.extend(rows.into_iter().map(|row| row.id));
    }
    if ask.only != Some(Only::Instructions) {
      let mut heads = self.sheet_heads(&mut conn, brain_id, &situation).await?;
      heads.retain(|memory| !core_ids.contains(&memory.id));
      core_ids.extend(heads.iter().map(|memory| memory.id));
      if purpose == Purpose::Turn {
        core.append(&mut heads);
      }
    }
    core.retain(|memory| turn.takes(memory));
    let marked: BTreeSet<i64> = match &ask.session_key {
      Some(session) => handed_to(&mut conn, brain_id, session).await?,
      None => BTreeSet::new(),
    };
    let cues = Cues::over(&reading, &situation.named, &situation.stems);
    let weighed = |memory: Memory| self.weigh(memory, &reading, &cues);
    let mut must: Vec<Weighed> = owed
      .into_iter()
      .filter(|memory| {
        !core_ids.contains(&memory.id)
          && turn.takes(memory)
          && (!instruction(memory) || matched.attaches(memory))
      })
      .map(weighed)
      .collect();
    must.sort_by(active_before);
    if purpose == Purpose::Step {
      core.retain(|memory| !marked.contains(&memory.id));
      must.retain(|weighed| !marked.contains(&weighed.memory.id));
    }
    let core: Vec<Weighed> = core.into_iter().map(weighed).collect();
    let block = compose(
      &self.rules,
      budget,
      [&core, &must, &[], &[]],
      &marked,
      &Default::default(),
      &BTreeSet::new(),
    );
    Ok(Recall {
      block: block.lines.join("\n"),
      token_count: block.spent,
      chosen: block.chosen,
      ..nothing(budget)
    })
  }

  /// A recall's stages in one transaction, committed early after indexing new rows' words and where the gateway
  /// is waited for: the core's rows, the search, the choice and the record. Where it races for `place`, an
  /// answer that lost takes nothing.
  async fn recalled(
    &self,
    progress: &Progress,
    place: Option<&Place>,
    brain_id: i64,
    ask: &RecallAsk,
    purpose: Purpose,
    budget: i64,
  ) -> Held<Recall> {
    let explain = ask.explain == Some(true);
    // The moment the waits for the gateway end, leaving the rest of the recall its time.
    let waits_end = place.map(|_| progress.started() + self.before_end(self.rules.answer_reserve_ms));
    // The turn's words embedded beside the reading of the brain, on a task of their own that ends with the recall.
    let mut embedding = Embedding {
      whole: JoinSet::new(),
      pieces: JoinSet::new(),
    };
    if purpose != Purpose::Probe {
      let (store, words) = (self.clone(), ask.words.clone());
      embedding.whole.spawn(async move { store.query_vector(&words, Asking::Recall).await });
    }
    let at = now();
    let mut tx = self.begin_recall().await?;
    brain_of(&mut tx, brain_id).await?;
    let reader = purpose.reader();
    if let Some(reader) = reader {
      brain_of(&mut tx, reader).await?;
    }
    if purpose != Purpose::Probe
      && self.vectors.configured()
      && (self.experience.holds(brain_id) || self.has_nodes(&mut tx, brain_id).await?)
    {
      let (store, words) = (self.clone(), ask.words.clone());
      embedding.pieces.spawn(async move { store.piece_vectors(&words).await });
    }
    let situation = Situation::read(&mut tx, brain_id, ask).await?;
    // An explained recall writes nothing, the index of new rows' words included. The rows it indexed are let go
    // of at once, so no writer waits for them while the recall waits for a row that writer holds.
    if !explain && index_words(&mut tx, brain_id).await? {
      self.commit_recall(tx).await?;
      tx = self.begin_recall().await?;
    }
    let (reading, nodes) = self.held_brain(&mut tx, brain_id).await?;

    // What a shared reading may stand on, its room read off the ask: this brain may hold no subject for it.
    let allowed = match reader {
      Some(_) => {
        let room = ask.room.as_ref().filter(|room| room.kind == "room");
        Some(shared::allowed(&mut tx, brain_id, room.map_or("", |room| room.key.as_str())).await?)
      }
      None => None,
    };

    let turn = TurnRead {
      brain_id,
      ask,
      purpose,
      at,
      reading: &reading,
      situation: &situation,
      // The reader writes nothing into this brain, so nothing here is its session's own.
      offering: Offering {
        unsearched: &UNSEARCHED,
        opened_at: ask.session_opened_at.filter(|_| reader.is_none()),
        allowed: allowed.as_ref(),
      },
    };
    let (mut tx, mut found) = self.search(tx, progress, waits_end, embedding, nodes, &turn).await?;

    // The reranker is waited for with nothing of the database held: what the recall has written so far, the rows
    // it released among it, is committed first.
    if !found.standing.is_empty() {
      // With a vector the rows are chosen by score, and the reranker is given those the score is read of.
      if let Some(query) = &found.query {
        self.shortlist(&mut found.standing, |near| {
          self.scored(query, &situation, &found.recollection, at, near);
        });
      }
      let to_rank = self.reranker.configured() && !ask.words.trim().is_empty();
      let rows = if to_rank { self.to_rank(&found.standing, found.query.is_some()) } else { 0 };
      progress.rows(rows, 0);
      let end = self.before_end(self.rules.answer_reserve_ms);
      let left = || end.saturating_sub(progress.elapsed());
      match self.reranker.admit(&ask.words, left()) {
        Some(admitted) => {
          self.commit_recall(tx).await?;
          progress.enter(Stage::Ranking);
          let (answered, ranked) = match &found.query {
            // The rows are asked about in the order of the score they have without the reranker.
            Some(query) => {
              self.scored(query, &situation, &found.recollection, at, &mut found.standing);
              let ranked = self.rerank_each(admitted, &ask.words, &mut found.standing, left).await;
              (ranked > 0, ranked)
            }
            None => {
              let ranked = self.rerank(admitted, &ask.words, &mut found.standing).await;
              (ranked.is_some(), ranked.unwrap_or(0))
            }
          };
          progress.rows(rows, ranked);
          self.reranker.counted(answered);
          if to_rank {
            progress.ranked(found.standing.iter().any(|weighed| weighed.rerank.is_some()));
          }
          progress.enter(Stage::Choosing);
          tx = self.begin_recall().await?;
        }
        None => {
          self.reranker.counted(false);
          if to_rank {
            progress.ranked(false);
          }
        }
      }
    }
    progress.enter(Stage::Choosing);
    let mut scored = Vec::new();
    if let Some(query) = &found.query {
      scored = self.by_score(query, &situation, &found.recollection, at, &mut found.standing);
    }
    let mut question = self.question(&turn, &situation, &scored);
    // An explained ask waits for the reading and keeps nothing of it.
    let mut explained_picks = Vec::new();
    if explain && let Some(question) = &mut question {
      self.commit_recall(tx).await?;
      explained_picks = self.read_now(question, scored.clone()).await;
      tx = self.begin_recall().await?;
    }
    let ending: BTreeSet<i64> = match reader {
      Some(_) => BTreeSet::new(),
      None => found
        .core
        .iter()
        .chain(found.must.iter().chain(&found.standing).map(|weighed| &weighed.memory))
        .filter(|memory| found.matched.ending(memory))
        .map(|memory| memory.id)
        .collect(),
    };
    let core = std::mem::take(&mut found.core);
    let parts = (core, found.must, found.standing);
    let Chosen {
      block,
      offered,
      appended,
    } = self
      .choose(&mut tx, &turn, budget, parts, &explained_picks, &found.cues, &ending)
      .await?;
    // Another brain's nodes are not another agent's to read.
    let explained = (explain && reader.is_none()).then(|| {
      let trail = |memory: &Memory| found.matched.trail(memory, &reading);
      Explained {
        chosen: block
          .chosen
          .iter()
          .filter_map(|choice| {
            offered.iter().flatten().chain(&appended).find(|m| m.memory.id == choice.memory_id)
          })
          .map(|weighed| trail(&weighed.memory))
          .collect(),
        left_out: block
          .left_out
          .iter()
          .map(|(part, place)| trail(&offered[*part][*place].memory))
          .collect(),
      }
    });

    // Whether this brain's consolidation is due is its own agent's to hear.
    let (unconsolidated_importance, consolidation_due) = match reader {
      Some(_) => (0, false),
      None => {
        let importance = self.unconsolidated_importance(&mut tx, brain_id).await?;
        (importance, importance >= self.rules.consolidation_threshold)
      }
    };
    let answer = Recall {
      block: block.lines.join("\n"),
      ending: block.chosen.iter().map(|c| c.memory_id).filter(|id| ending.contains(id)).collect(),
      explain: explained,
      chosen: block.chosen.clone(),
      token_count: block.spent,
      budget_tokens: budget,
      unconsolidated_importance,
      consolidation_due,
    };
    // Another answer left: the transaction is dropped, and with it the claim of what waited.
    if place.is_some_and(|place| !place.offer(&answer)) {
      return Ok(answer);
    }

    let mut kept = None;
    if ask.record.unwrap_or(true) {
      self.record(&mut tx, &turn, &block, found.any).await?;
      if let (Some(question), Some(session)) = (question, &ask.session_key) {
        let handed = lineages(&block, &offered);
        let likeness = Likeness {
          subject_ids: situation.named.clone(),
          only: ask.only,
        };
        let id = self.keep_ask(&mut tx, &question, &likeness, session, &handed, at).await?;
        kept = Some((id, question, likeness));
      }
    }
    self.commit_recall(tx).await?;
    if let Some((id, question, likeness)) = kept {
      self.read_later(id, question, scored, likeness, found.pieces);
    }
    Ok(answer)
  }

  /// What the reading after this answer is asked, where one is to be made: of an agent's own turn or step, with
  /// words and rows scored, either explained or recorded for a session.
  fn question(&self, turn: &TurnRead<'_>, situation: &Situation, scored: &[Scored]) -> Option<Question> {
    let ask = turn.ask;
    let own = matches!(turn.purpose, Purpose::Turn | Purpose::Step);
    let kept = ask.record.unwrap_or(true) && ask.session_key.is_some();
    if !self.reads() || !own || !(ask.explain == Some(true) || kept) {
      return None;
    }
    if ask.words.trim().is_empty() || scored.is_empty() {
      return None;
    }
    Some(Question {
      brain_id: turn.brain_id,
      words: ask.words.clone(),
      moment: ask.moment.unwrap_or(Moment::Step),
      people: situation.speakers.iter().chain(&situation.people).copied().collect(),
      room: situation.room,
      repository: ask
        .subjects
        .iter()
        .find(|subject| subject.kind == "repository")
        .map(|subject| subject.key.clone()),
      candidates: Vec::new(),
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

  /// The rows that stand on every turn of the room where nothing says otherwise: its situation rows by
  /// importance, then what holders left, by their keys (「What a holder leaves」).
  async fn standing_rows(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    room: Option<i64>,
  ) -> Held<Vec<MemoryRow>> {
    let mut rows: Vec<MemoryRow> = Vec::new();
    if let Some(room) = room {
      rows.extend(
        sqlx::query_as::<_, MemoryRow>(&format!(
          "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND status = 'active' AND NOT node \
           AND type = 'situation' AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = $2) \
           ORDER BY importance DESC, id"
        ))
        .bind(brain_id)
        .bind(room)
        .fetch_all(&mut *conn)
        .await?,
      );
    }
    let seen: BTreeSet<i64> = rows.iter().map(|row| row.id).collect();
    rows.extend(held_rows(conn, brain_id).await?.into_iter().filter(|row| !seen.contains(&row.id)));
    Ok(rows)
  }

  /// The head of each speaker's sheet, at most the cap of their facts.
  async fn sheet_heads(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    situation: &Situation,
  ) -> Held<Vec<Memory>> {
    let cap = Some(self.rules.core_fact_cap.max(0));
    let mut rows: Vec<MemoryRow> = Vec::new();
    let mut seen = BTreeSet::new();
    for speaker in &situation.speakers {
      for row in sheet_rows(conn, brain_id, *speaker, situation.room, cap).await? {
        if seen.insert(row.id) {
          rows.push(row);
        }
      }
    }
    self.members(conn, rows).await
  }

  /// The turn's core and searched part. The searched part is the rows the turn's cues reach, the rows near its
  /// words or their last pieces in meaning, the rows tied to the nodes it matches and those sharing a matter with them. Where none
  /// stands, the turn's stems are widened to the brain's stems that share their beginning, and the search by
  /// cues runs once more. A walk from all of them then reaches across the subjects rows share and gives every
  /// candidate its activation.
  async fn search(
    &self,
    mut tx: Transaction<'static, Postgres>,
    progress: &Progress,
    waits_end: Option<Instant>,
    mut embedding: Embedding,
    nodes: Arc<Nodes>,
    turn: &TurnRead<'_>,
  ) -> Held<(Transaction<'static, Postgres>, Search)> {
    let TurnRead {
      brain_id,
      ask,
      purpose,
      at,
      reading,
      situation,
      offering,
    } = *turn;
    let named = &situation.named;
    let mut cues = Cues::over(reading, named, &situation.stems);
    let nobody = BTreeSet::new();
    let mut standing = self.reached(&mut tx, reading, offering, &cues, &nobody).await?;

    // The gateway is waited for with nothing of the database held: what the recall has written so far is
    // committed first.
    let mut answered = embedding.whole.try_join_next();
    let mut pieces = embedding.pieces.try_join_next();
    if answered.is_none() && !embedding.whole.is_empty() || pieces.is_none() && !embedding.pieces.is_empty()
    {
      self.commit_recall(tx).await?;
      progress.enter(Stage::Embedding);
      if answered.is_none() {
        answered = within(waits_end, &mut embedding.whole).await;
      }
      if pieces.is_none() {
        pieces = within(waits_end, &mut embedding.pieces).await;
      }
      progress.enter(Stage::Reading);
      tx = self.begin_recall().await?;
    }
    let failed = |why: tokio::task::JoinError| Fault::Failed(why.to_string());
    let query = answered.transpose().map_err(failed)?.flatten();
    let pieces = pieces.transpose().map_err(failed)?.unwrap_or_default();
    if purpose != Purpose::Probe && self.vectors.configured() && !ask.words.trim().is_empty() {
      progress.meant(query.is_some());
    }
    let turned = Turned {
      stems: &situation.stems,
      concepts: &ask.concepts,
      people: situation.people.clone(),
      others: situation.others.clone(),
      declared: reading.declared(),
      muted: reading.muted(),
    };
    let mut matched = self.matched(nodes, turned, &pieces);

    // What is owed to a named subject is a candidate however the cap on candidates fell.
    let owed = match purpose.reader() {
      Some(_) => Vec::new(),
      None => self.owed(&mut tx, brain_id, offering.opened_at, named).await?,
    };
    let owed_ids: BTreeSet<i64> = owed.iter().map(|memory| memory.id).collect();
    // The instructions given ahead of the search are never among its candidates; one owed to a named subject
    // stays owed, under no budget.
    let mut core = self.instructions(&mut tx, turn, &matched).await?;
    core.retain(|memory| memory.held_by.is_some() || !owed.iter().any(|owed| owed.id == memory.id));
    let mut core_ids: BTreeSet<i64> = core.iter().map(|memory| memory.id).collect();
    if purpose == Purpose::Probe || purpose == Purpose::Step && ask.room.is_some() {
      // A step naming a room follows an opening that handed these rows; a step naming none had no opening.
      let rows = self.standing_rows(&mut tx, brain_id, situation.room).await?;
      core_ids.extend(rows.into_iter().map(|row| row.id));
    }
    if purpose.reader().is_none() && ask.only != Some(Only::Instructions) {
      let mut heads = self.sheet_heads(&mut tx, brain_id, situation).await?;
      heads.retain(|memory| !core_ids.contains(&memory.id));
      core_ids.extend(heads.iter().map(|memory| memory.id));
      if purpose == Purpose::Turn {
        core.append(&mut heads);
      }
    }
    if purpose == Purpose::Probe {
      core.clear();
    }
    core.retain(|memory| turn.takes(memory));
    standing.retain(|weighed| !core_ids.contains(&weighed.memory.id));

    if let Some(query) = &query {
      for (memory, similarity) in self.nearest_offered(&mut tx, turn, query, &pieces, &core_ids).await? {
        match standing.iter_mut().find(|weighed| weighed.memory.id == memory.id) {
          Some(weighed) => weighed.vector = similarity,
          None => {
            let mut weighed = self.weigh(memory, reading, &cues);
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
        standing = self.reached(&mut tx, reading, offering, &cues, &core_ids).await?;
      }
    }
    // The rows the matched nodes lead to, and those across the matters they hold.
    if matched.grouped() {
      let held: BTreeSet<i64> = standing.iter().map(|weighed| weighed.memory.id).collect();
      let tied = matched.tied(reading, offering, CANDIDATES_MOST);
      let new: Vec<i64> =
        tied.iter().copied().filter(|id| !held.contains(id) && !core_ids.contains(id)).collect();
      // A row about someone or something else is not brought by its situation alone, nor crossed from.
      let mut from = Vec::new();
      for weighed in &standing {
        if tied.contains(&weighed.memory.id) && matched.kinds(weighed) > 0 {
          from.push(weighed.memory.id);
        }
      }
      for memory in self.members_of(&mut tx, &new).await? {
        let mut weighed = self.weigh(memory, reading, &cues);
        weighed.led = true;
        if matched.kinds(&weighed) > 0 {
          from.push(weighed.memory.id);
          standing.push(weighed);
        }
      }
      let mut crossed = matched.cross(reading, offering, &from, self.rules.node_hops, CANDIDATES_MOST);
      let held: BTreeSet<i64> = standing.iter().map(|weighed| weighed.memory.id).collect();
      crossed.retain(|id| !held.contains(id) && !core_ids.contains(id));
      for memory in self.members_of(&mut tx, &crossed).await? {
        let mut weighed = self.weigh(memory, reading, &cues);
        weighed.led = true;
        standing.push(weighed);
      }
    }
    for memory in owed {
      if !core_ids.contains(&memory.id) && !standing.iter().any(|weighed| weighed.memory.id == memory.id) {
        standing.push(self.weigh(memory, reading, &cues));
      }
    }
    let recollection = match &query {
      Some(_) => self.recollect(&mut tx, brain_id, &pieces).await?,
      None => Recollection::default(),
    };
    let close = recollection.needed_by_one_like(self.rules.past_close);
    if !close.is_empty() {
      let held: BTreeSet<i64> = standing.iter().map(|weighed| weighed.memory.id).collect();
      for memory in self.needed_before(&mut tx, turn, &close).await? {
        if !held.contains(&memory.id) && !core_ids.contains(&memory.id) && turn.offering.allows(memory.id) {
          standing.push(self.weigh(memory, reading, &cues));
        }
      }
      for weighed in &mut standing {
        weighed.recalled = close.get(&weighed.memory.lineage_id).copied();
        weighed.verified = recollection.verified(weighed.memory.lineage_id);
      }
    }
    let given = Given {
      matched: &matched,
      cues: &cues,
      owed: &owed_ids,
      meant: query.is_some(),
    };
    standing.retain_mut(|weighed| self.offers(turn, &given, weighed));
    let any = !standing.is_empty();
    self.activate(&mut tx, reading, offering, &cues, &core_ids, &mut standing, at).await?;
    // The walk adds rows of its own, held to the same.
    standing.retain_mut(|weighed| self.offers(turn, &given, weighed));

    // What is owed stands first, under no threshold; every other row is at the threshold or above, or a node
    // leads to it.
    let (mut must, mut standing): (Vec<Weighed>, Vec<Weighed>) =
      standing.into_iter().partition(|weighed| owed_ids.contains(&weighed.memory.id));
    standing.retain(|weighed| {
      weighed.vector.is_some()
        || weighed.recalled.is_some()
        || weighed.hops != UNTIED
        || weighed.activation.is_some_and(|a| a >= self.rules.actr_threshold)
        || self.gathering && weighed.matched()
    });
    must.sort_by(active_before);
    standing.sort_by(active_before);
    Ok((
      tx,
      Search {
        cues,
        matched,
        core,
        must,
        standing,
        any,
        query,
        pieces,
        recollection,
      },
    ))
  }

  /// Whether the searched part takes a row: one the ask takes, not an instruction that does not attach, and
  /// where meaning answered, not one the common words alone reach. Its place by what the turn matched of it is
  /// set, where the turn matched any node.
  fn offers(&self, turn: &TurnRead<'_>, given: &Given<'_>, weighed: &mut Weighed) -> bool {
    let memory = &weighed.memory;
    if !turn.takes(memory)
      || turn.purpose.reader().is_none() && instruction(memory) && !given.matched.attaches(memory)
    {
      return false;
    }
    let old_road = instruction(memory) && given.matched.unmigrated(memory);
    weighed.old_road = old_road;
    if given.matched.grouped() {
      weighed.kinds = given.matched.kinds(weighed);
      weighed.hops = match given.matched.hops(weighed.memory.id) {
        _ if weighed.kinds > 0 && given.matched.called(&weighed.memory) => 0,
        Some(hops) => hops,
        None => UNTIED,
      };
    }
    // A row near in meaning is left to its score, and an instruction on its old road is held to nothing its
    // search did not hold it to before nodes.
    !given.meant
      || instruction(&weighed.memory) && given.matched.unmigrated(&weighed.memory)
      || given.owed.contains(&weighed.memory.id)
      || weighed.vector.is_some()
      || weighed.recalled.is_some()
      || weighed.memory.subjects.iter().any(|subject| turn.situation.named.contains(&subject.id))
      || weighed.hops != UNTIED
      || !given.cues.only_common(&weighed.stems, self.rules.common_stem_share)
  }

  /// The searched rows near the turn in meaning, each with its cosine with the words: `recall_nearest` nearest
  /// the words whole, and as many nearest any of their last pieces.
  async fn nearest_offered(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    query: &Query,
    pieces: &[Vec<f32>],
    core_ids: &BTreeSet<i64>,
  ) -> Held<Vec<(Memory, Option<f64>)>> {
    let kept = usize::try_from(self.rules.recall_nearest.max(0)).unwrap_or(0);
    let whole = std::slice::from_ref(&query.unit);
    let by_whole = self.nearest_live(conn, turn.brain_id, whole, kept).await?;
    let by_pieces = self.nearest_live(conn, turn.brain_id, pieces, kept).await?;
    let ids: BTreeSet<i64> = by_whole.iter().chain(&by_pieces).map(|(id, _)| *id).collect();
    let mut rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND id = ANY($2) AND status = 'active' \
       AND NOT node AND NOT (type = ANY($3)) AND ($4::bigint IS NULL OR created_at <= $4)"
    ))
    .bind(turn.brain_id)
    .bind(ids.into_iter().collect::<Vec<i64>>())
    .bind(UNSEARCHED.map(str::to_owned).to_vec())
    .bind(turn.offering.opened_at)
    .fetch_all(&mut *conn)
    .await?;
    let taken: BTreeSet<i64> = rows
      .iter()
      .map(|row| row.id)
      .filter(|id| !core_ids.contains(id) && turn.offering.allows(*id))
      .collect();
    let offered: BTreeSet<i64> = [by_whole, by_pieces]
      .into_iter()
      .flat_map(|near| near.into_iter().map(|(id, _)| id).filter(|id| taken.contains(id)).take(kept))
      .collect();
    rows.retain(|row| offered.contains(&row.id));
    let units = self.units_of(&offered.into_iter().collect::<Vec<i64>>());
    Ok(
      self
        .members(conn, rows)
        .await?
        .into_iter()
        .map(|memory| {
          let cosine = units.get(&memory.id).map(|unit| f64::from(dot(unit, &query.unit)));
          (memory, cosine)
        })
        .collect(),
    )
  }

  /// The live searched rows of these lineages, which past asks close to the turn needed.
  async fn needed_before(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    close: &HashMap<i64, f64>,
  ) -> Held<Vec<Memory>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND lineage_id = ANY($2) AND status = 'active' \
       AND NOT node AND NOT (type = ANY($3)) AND ($4::bigint IS NULL OR created_at <= $4) ORDER BY id"
    ))
    .bind(turn.brain_id)
    .bind(close.keys().copied().collect::<Vec<i64>>())
    .bind(UNSEARCHED.map(str::to_owned).to_vec())
    .bind(turn.offering.opened_at)
    .fetch_all(&mut *conn)
    .await?;
    self.members(conn, rows).await
  }

  /// Each row given its score against the turn and the rows ordered by it.
  fn scored(
    &self,
    query: &Query,
    situation: &Situation,
    past: &Recollection,
    at: i64,
    standing: &mut [Weighed],
  ) {
    let ids: Vec<i64> = standing.iter().map(|weighed| weighed.memory.id).collect();
    let vectors = self.units_of(&ids);
    for weighed in standing.iter_mut() {
      if weighed.vector.is_none() {
        weighed.vector = vectors.get(&weighed.memory.id).map(|mine| f64::from(dot(mine, &query.unit)));
      }
      let signals = signals(&self.rules, weighed, situation, past, at);
      weighed.score = Some(score(&self.rules, &signals));
    }
    standing.sort_by(|a, b| {
      let by = |weighed: &Weighed| weighed.score.unwrap_or(f64::NEG_INFINITY);
      by(b).total_cmp(&by(a)).then(a.memory.id.cmp(&b.memory.id))
    });
  }

  /// The rows scored against the turn and ordered by it, those under the floor and past the most rows cut, or,
  /// measuring, those a reading would not judge;
  /// answers every one of them, cut or not, for the reading that follows.
  fn by_score(
    &self,
    query: &Query,
    situation: &Situation,
    past: &Recollection,
    at: i64,
    standing: &mut Vec<Weighed>,
  ) -> Vec<Scored> {
    self.scored(query, situation, past, at, standing);
    let scored = standing
      .iter()
      .map(|weighed| Scored {
        lineage: weighed.memory.lineage_id,
        signals: signals(&self.rules, weighed, situation, past, at),
        verified: weighed.verified,
      })
      .collect();
    if self.measuring {
      let most = self.rules.read_rows_quiet.min(self.rules.read_rows_busy);
      reading_places(standing, most, |weighed| weighed.verified);
    } else {
      standing.retain(|weighed| weighed.score.is_some_and(|score| score >= self.rules.recall_floor));
      standing.truncate(usize::try_from(self.rules.recall_rows.max(0)).unwrap_or(0));
    }
    scored
  }

  /// The block chosen for the turn, a step's and a shared reading's cut to what the session was not handed
  /// yet, with the rows earlier asks' readings left waiting for the session, and past it the rows of an
  /// explained ask's own reading.
  #[allow(clippy::too_many_arguments)]
  async fn choose(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    budget: i64,
    (mut core, mut must, mut standing): (Vec<Memory>, Vec<Weighed>, Vec<Weighed>),
    explained_picks: &[i64],
    cues: &Cues,
    ending: &BTreeSet<i64>,
  ) -> Held<Chosen> {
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
      Some(session) => handed_to(conn, marks_of, session).await?,
      None => BTreeSet::new(),
    };

    // A step and a shared reading hand only what the session was not handed yet, cut as the whole was.
    if once {
      core.retain(|memory| !marked.contains(&memory.id));
      must.retain(|weighed| !marked.contains(&weighed.memory.id));
      standing.retain(|weighed| !marked.contains(&weighed.memory.id));
    }

    let core: Vec<Weighed> =
      core.into_iter().map(|memory| self.weigh(memory, turn.reading, cues)).collect();

    // What waits is claimed and handed in this transaction, so an answer that never leaves takes nothing.
    let takes_waiting = matches!(turn.purpose, Purpose::Turn | Purpose::Step)
      && turn.ask.record.unwrap_or(true)
      && turn.ask.explain != Some(true);
    let claimed = match session {
      Some(session) if takes_waiting => self.claim_waiting(conn, turn.brain_id, session).await?,
      _ => Vec::new(),
    };
    let mut seen = BTreeSet::new();
    let wanted: Vec<i64> = claimed
      .iter()
      .flat_map(|ask| &ask.lineages)
      .copied()
      .filter(|lineage| seen.insert(*lineage))
      .collect();
    let ahead: BTreeSet<i64> = core.iter().chain(&must).map(|weighed| weighed.memory.id).collect();
    let mut waiting = self.picked(conn, turn, &wanted, cues).await?;
    // What no longer waits whatever this answer prints: a lineage with no live row, or one the session holds.
    let live: BTreeSet<i64> = waiting.iter().map(|weighed| weighed.memory.lineage_id).collect();
    let mut gone: Vec<i64> = wanted.iter().copied().filter(|lineage| !live.contains(lineage)).collect();
    gone.extend(
      waiting
        .iter()
        .filter(|weighed| marked.contains(&weighed.memory.id))
        .map(|weighed| weighed.memory.lineage_id),
    );
    waiting.retain(|weighed| {
      let id = weighed.memory.id;
      !marked.contains(&id) && !ahead.contains(&id) && turn.takes(&weighed.memory)
    });
    standing.retain(|weighed| !waiting.iter().any(|one| one.memory.id == weighed.memory.id));
    let mut appended = self.picked(conn, turn, explained_picks, cues).await?;
    appended
      .retain(|weighed| turn.takes(&weighed.memory) && !(once && marked.contains(&weighed.memory.id)));

    let replacing: Vec<i64> = core
      .iter()
      .chain(&must)
      .chain(&waiting)
      .chain(&standing)
      .chain(&appended)
      .map(|weighed| &weighed.memory)
      .filter(|memory| !marked.contains(&memory.id) && !memory.supersedes.is_empty())
      .map(|memory| memory.id)
      .collect();
    // A replaced row's words were never held to the sharing condition.
    let replacing = if reader.is_some() { Vec::new() } else { replacing };
    let before = self.previous_values(conn, &replacing, turn.at).await?;
    let offered = [core, must, waiting, standing];
    let [core, must, waiting, standing] = &offered;
    let mut block = compose(&self.rules, budget, [core, must, waiting, standing], &marked, &before, ending);
    block.append(&appended, &marked, &before);
    if !claimed.is_empty() {
      self.settle_waiting(conn, &claimed, gone, &offered, &block).await?;
    }
    Ok(Chosen {
      block,
      offered,
      appended,
    })
  }

  /// The live rows of these lineages, weighed, in the lineages' order.
  async fn picked(
    &self,
    conn: &mut PgConnection,
    turn: &TurnRead<'_>,
    lineages: &[i64],
    cues: &Cues,
  ) -> Held<Vec<Weighed>> {
    if lineages.is_empty() {
      return Ok(Vec::new());
    }
    let rows = self.live_of(conn, turn.brain_id, lineages).await?;
    Ok(
      self
        .members(conn, rows)
        .await?
        .into_iter()
        .map(|memory| self.weigh(memory, turn.reading, cues))
        .collect(),
    )
  }

  /// The rows printed now counted as handed and, with those `gone` already, waiting no longer. A row the ask did
  /// not take, or the budget left out, waits on.
  async fn settle_waiting(
    &self,
    conn: &mut PgConnection,
    claimed: &[Waiting],
    mut gone: Vec<i64>,
    offered: &[Vec<Weighed>; 4],
    block: &Block,
  ) -> Held<()> {
    let printed = lineages(block, offered);
    gone.extend(&printed);
    self.drop_waiting(conn, claimed, &gone, &printed).await
  }

  /// A session folded or handed off: its marks cleared, so what it knew may attach to the next, and nothing
  /// left waiting for it.
  pub async fn fold(&self, brain_id: i64, body: &Fold) -> Held<i64> {
    given("sessionKey", &body.session_key)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    // The asks first: a recall holding one of them holds no mark this would wait for.
    sqlx::query(
      "UPDATE asks SET waiting = '{}' WHERE brain_id = $1 AND session_key = $2 \
       AND (waiting IS NULL OR waiting <> '{}')",
    )
    .bind(brain_id)
    .bind(&body.session_key)
    .execute(&mut *tx)
    .await?;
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
