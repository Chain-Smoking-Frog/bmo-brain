//! The reading that follows an answer (docs/design.md, 「Recall」): the best rows of an ask put to the chat model
//! in small questions asked at once, the ask kept with what was needed, and what the answer did not carry handed
//! at the session's next ask. Asks past those read at once wait in a line the process holds.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use bmo_brain_client::{Moment, Only};
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgConnection;
use tokio::time::Instant;

use super::score::{Signals, score};
use super::sheets::sheet_names;
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::{Held, Store, now};
use crate::base::ClassifierConfig;
use crate::classifier::Model;

/// The answer's ceiling, over what the numbers of one question's rows take.
const ANSWER_TOKENS: i64 = 100;
/// How often one question is asked before its rows go unjudged.
const TRIES: usize = 2;
/// The longest the client waits for any answer, past what a rule makes a reading wait.
const PATIENCE: Duration = Duration::from_secs(24 * 60 * 60);

/// The model the rows are read by, if any, and the asks being read and waiting to be.
#[derive(Debug, Default)]
pub(super) struct Readings {
  model: Option<Model>,
  line: Mutex<Line>,
}

/// The asks read at once, and those that wait for one of them to end, the newest last.
#[derive(Debug, Default)]
struct Line {
  running: i64,
  waiting: VecDeque<Job>,
}

/// A kept ask to be read.
#[derive(Debug)]
struct Job {
  ask_id: i64,
  question: Question,
  scored: Vec<Scored>,
  likeness: Likeness,
  pieces: Vec<Vec<f32>>,
  queued: Instant,
}

impl Readings {
  pub(super) fn new(config: Option<ClassifierConfig>) -> Self {
    let model = config.and_then(|config| {
      Model::new(config, PATIENCE)
        .map_err(|why| eprintln!("bmo-brain: no ask is read: {why}"))
        .ok()
    });
    Self {
      model,
      line: Mutex::default(),
    }
  }

  /// The model named, if any.
  pub(super) fn config(&self) -> Option<&ClassifierConfig> {
    self.model.as_ref().map(|model| &model.config)
  }

  fn line(&self) -> MutexGuard<'_, Line> {
    self.line.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
  }
}

/// A place among the asks read at once, taken by an explained ask and passed on when it is dropped.
struct Place<'a>(&'a Store);

impl Drop for Place<'_> {
  fn drop(&mut self) {
    let next = self.0.next_job();
    if let Some(job) = next {
      self.0.read_from(job);
    }
  }
}

/// One row a reading judges.
#[derive(Debug)]
pub(super) struct Candidate {
  pub(super) lineage: i64,
  pub(super) kind: String,
  pub(super) created_at: i64,
  /// Its text.
  pub(super) text: String,
}

/// A row an answer scored, for the reading to choose its candidates from.
#[derive(Debug, Clone)]
pub(super) struct Scored {
  pub(super) lineage: i64,
  pub(super) signals: Signals,
  /// Whether the checked ask closest to the turn verified it.
  pub(super) verified: bool,
}

/// The rows cut to the places of a reading, in the order they stand: the verified ones first take them, then the
/// others.
pub(super) fn reading_places<T>(rows: &mut Vec<T>, most: i64, verified: impl Fn(&T) -> bool) {
  let most = usize::try_from(most.max(0)).unwrap_or(0);
  let mut marked = rows.iter().filter(|row| verified(row)).count().min(most);
  let mut others = most - marked;
  rows.retain(|row| {
    let left = if verified(row) { &mut marked } else { &mut others };
    let kept = *left > 0;
    *left = left.saturating_sub(1);
    kept
  });
}

/// What a reading is asked of one ask.
#[derive(Debug)]
pub(super) struct Question {
  pub(super) brain_id: i64,
  pub(super) words: String,
  pub(super) moment: Moment,
  /// The persons the turn names, its speakers first, among other subjects.
  pub(super) people: Vec<i64>,
  pub(super) room: Option<i64>,
  pub(super) repository: Option<String>,
  pub(super) candidates: Vec<Candidate>,
}

/// What tells two asks apart for one taking the other's result.
#[derive(Debug)]
pub(super) struct Likeness {
  pub(super) subject_ids: Vec<i64>,
  pub(super) only: Option<Only>,
}

/// What a reading came to, by lineage; a row of a question that did not answer is in neither.
struct Judged {
  needed: Vec<i64>,
  passed: Vec<i64>,
  /// Whether every question answered.
  complete: bool,
}

#[derive(Deserialize)]
struct Picked {
  #[serde(default)]
  needed: Vec<Value>,
}

/// An ask waiting to hand its rows over.
pub(super) struct Waiting {
  pub(super) ask_id: i64,
  pub(super) lineages: Vec<i64>,
}

fn only_part(only: Option<Only>) -> Option<&'static str> {
  only.map(|only| match only {
    Only::Instructions => "instructions",
    Only::Memories => "memories",
  })
}

/// The opening of a question: whose assistant reads, and the words as the moment they are.
pub(super) fn head(question: &Question, name: &str, speaker: Option<&str>) -> String {
  let words = &question.words;
  match question.moment {
    Moment::Message => {
      let who = speaker.unwrap_or("someone");
      let about = question.repository.as_ref().map(|key| format!(" (about the repository {key})"));
      format!(
        "{name} is a chat assistant that also runs its owner's software platform. In a chat room, {who} just \
         sent it this message: \"{words}\"{}",
        about.unwrap_or_default()
      )
    }
    Moment::Step => {
      let about = question.repository.as_ref().map(|key| format!(" in the repository {key}"));
      format!(
        "{name} is an assistant that runs its owner's software platform; its worker agents write code. One of \
         its agents is at this step of its work (a tool call, or a system notice it received): \"{words}\"{}",
        about.unwrap_or_default()
      )
    }
  }
}

/// One question over these rows, numbered from one.
pub(super) fn prompt(head: &str, name: &str, rows: &[&Candidate], most_chars: usize) -> String {
  format!(
    "{head}\nBelow are {} of its stored memories. A memory is NEEDED where it changes what {name} should do or \
     say right now: a rule, lesson or trap for exactly this kind of work, a fact or arrangement the answer rests \
     on, the live state asked about. A memory on a like subject that changes nothing here, old news, or a rule of \
     another repository, room or person is NOT needed. Often none is.\n{}\n{ANSWER_FORM}",
    rows.len(),
    listed(rows, most_chars)
  )
}

/// How a question over listed rows is answered.
pub(super) const ANSWER_FORM: &str = "Answer with JSON alone: {\"needed\":[numbers]}";

/// The rows of a question as it lists them, numbered from one.
pub(super) fn listed(rows: &[&Candidate], most_chars: usize) -> String {
  let lines: Vec<String> = rows
    .iter()
    .enumerate()
    .map(|(at, row)| {
      let written = chrono::DateTime::from_timestamp_millis(row.created_at)
        .map(|at| at.format("%m-%d").to_string())
        .unwrap_or_default();
      let text: String = row.text.chars().take(most_chars).collect();
      format!("{}. ({} {written}) {text}", at + 1, row.kind).replace('\n', " ")
    })
    .collect();
  lines.join("\n")
}

impl Store {
  /// How many asks stand in line to be read.
  pub(super) fn reads_waiting(&self) -> i64 {
    i64::try_from(self.readings.line().waiting.len()).unwrap_or(i64::MAX)
  }

  /// The most rows a reading that begins now judges.
  pub(super) fn rows_to_read(&self) -> i64 {
    if self.reads_waiting() == 0 {
      self.rules.read_rows_quiet
    } else {
      self.rules.read_rows_busy
    }
  }

  /// Whether an answered ask is read again.
  pub(super) fn reads(&self) -> bool {
    self.readings.model.is_some()
  }

  /// The lineages of the rows an ask needs, read now and kept nowhere; none where it could not be read.
  pub(super) async fn read_now(&self, question: &mut Question, scored: Vec<Scored>) -> Vec<i64> {
    {
      let mut line = self.readings.line();
      if line.running >= self.rules.reads_at_once {
        return Vec::new();
      }
      line.running += 1;
    }
    let _place = Place(self);
    let wait = self.rules.read_ms;
    self
      .judged(question, scored, wait)
      .await
      .map(|judged| judged.needed)
      .unwrap_or_default()
  }

  /// The ask kept, its session's next one to be handed what the reading picks beside `handed`.
  pub(super) async fn keep_ask(
    &self,
    conn: &mut PgConnection,
    question: &Question,
    likeness: &Likeness,
    session: &str,
    handed: &[i64],
    at: i64,
  ) -> Held<i64> {
    Ok(
      sqlx::query_scalar(
        "INSERT INTO asks (brain_id, at, words, subject_ids, only_part, session_key, handed, moment) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
      )
      .bind(question.brain_id)
      .bind(at)
      .bind(&question.words)
      .bind(&likeness.subject_ids)
      .bind(only_part(likeness.only))
      .bind(session)
      .bind(handed)
      .bind(match question.moment {
        Moment::Message => "message",
        Moment::Step => "step",
      })
      .fetch_one(conn)
      .await?,
    )
  }

  /// The kept ask read on a task of its own, which no answer waits for; where `reads_at_once` are being read,
  /// put in line, the oldest past `reads_waiting` given up.
  pub(super) fn read_later(
    &self,
    ask_id: i64,
    question: Question,
    scored: Vec<Scored>,
    likeness: Likeness,
    pieces: Vec<Vec<f32>>,
  ) {
    let job = Job {
      ask_id,
      question,
      scored,
      likeness,
      pieces,
      queued: Instant::now(),
    };
    let mut given_up = 0;
    let started = {
      let mut line = self.readings.line();
      if line.running < self.rules.reads_at_once {
        line.running += 1;
        Some(job)
      } else {
        line.waiting.push_back(job);
        let most = usize::try_from(self.rules.reads_waiting).unwrap_or(0);
        while line.waiting.len() > most {
          line.waiting.pop_front();
          given_up += 1;
        }
        None
      }
    };
    for _ in 0..given_up {
      self.recalls.read_ended(false);
    }
    if let Some(job) = started {
      self.read_from(job);
    }
  }

  /// This ask read, and after it the newest in line, until none is left.
  fn read_from(&self, job: Job) {
    let store = self.clone();
    tokio::spawn(async move {
      let mut next = Some(job);
      while let Some(mut job) = next {
        let ask_id = job.ask_id;
        let reading = store.clone();
        // A task of its own, so a reading that panics gives up no place.
        let settled = tokio::spawn(async move {
          let pieces = std::mem::take(&mut job.pieces);
          let scored = std::mem::take(&mut job.scored);
          reading.settle_ask(ask_id, &mut job.question, scored, &job.likeness, pieces).await
        });
        let read = match settled.await {
          Ok(Ok(read)) => read,
          Ok(Err(why)) => {
            eprintln!("bmo-brain: ask {ask_id} is not read: {why}");
            false
          }
          Err(why) => {
            eprintln!("bmo-brain: ask {ask_id} is not read: {why}");
            false
          }
        };
        store.recalls.read_ended(read);
        next = store.next_job();
      }
    });
  }

  /// The newest ask in line, for the place that is free; the place is given back where none waits. An ask that
  /// waited past `read_keep_ms` is given up.
  fn next_job(&self) -> Option<Job> {
    let keep = Duration::from_millis(u64::try_from(self.rules.read_keep_ms).unwrap_or(0));
    let mut given_up = 0;
    let next = {
      let mut line = self.readings.line();
      let mut next = line.waiting.pop_back();
      while next.as_ref().is_some_and(|job| job.queued.elapsed() > keep) {
        given_up += 1;
        next = line.waiting.pop_back();
      }
      if next.is_none() {
        line.running -= 1;
      }
      next
    };
    for _ in 0..given_up {
      self.recalls.read_ended(false);
    }
    next
  }

  /// The ask's vectors and its reading's result written; whether it was read.
  async fn settle_ask(
    &self,
    ask_id: i64,
    question: &mut Question,
    scored: Vec<Scored>,
    likeness: &Likeness,
    mut pieces: Vec<Vec<f32>>,
  ) -> Held<bool> {
    if pieces.is_empty() {
      pieces = self.piece_vectors(&question.words).await;
    }
    let vectors = pieces.concat();
    if !vectors.is_empty() {
      sqlx::query("UPDATE asks SET model = $2, vectors = $3 WHERE id = $1")
        .bind(ask_id)
        .bind(self.vectors.model())
        .bind(&vectors)
        .execute(&self.pool)
        .await?;
    }
    let alike: Option<(Vec<i64>, Vec<i64>)> = sqlx::query_as(
      "SELECT needed, passed FROM asks WHERE brain_id = $1 AND at >= $2 AND words = $3 AND subject_ids = $4 \
       AND only_part IS NOT DISTINCT FROM $5 AND complete ORDER BY at DESC, id DESC LIMIT 1",
    )
    .bind(question.brain_id)
    .bind(now() - self.rules.read_reuse_ms)
    .bind(&question.words)
    .bind(&likeness.subject_ids)
    .bind(only_part(likeness.only))
    .fetch_optional(&self.pool)
    .await?;
    let judged = match alike {
      Some((needed, passed)) => Some(Judged {
        needed,
        passed,
        complete: true,
      }),
      None => self.judged(question, scored, self.rules.read_wait_ms).await,
    };
    let Some(judged) = judged else {
      return Ok(false);
    };
    // A fold that came meanwhile left nothing to wait for.
    let written = sqlx::query(
      "UPDATE asks SET needed = $2, passed = $3, complete = $4, waiting = COALESCE(waiting, ARRAY(SELECT n \
       FROM UNNEST($2::bigint[]) WITH ORDINALITY AS read (n, place) WHERE n <> ALL(handed) ORDER BY place)) \
       WHERE id = $1",
    )
    .bind(ask_id)
    .bind(&judged.needed)
    .bind(&judged.passed)
    .bind(judged.complete)
    .execute(&self.pool)
    .await?;
    // An ask gone while it waited is not held for the asks like it.
    if written.rows_affected() > 0
      && !vectors.is_empty()
      && !(judged.needed.is_empty() && judged.passed.is_empty())
    {
      self.experience.keep(question.brain_id, ask_id, vectors, self.rules.asks_kept);
    }
    Ok(true)
  }

  /// The `most` of the scored rows a reading judges, verified ones first, ordered by score, those the answer did not rank asked of the reranker now,
  /// `rank_turn` to an ask and one ask of the process at a time; each with the text its live row has.
  async fn best(
    &self,
    brain_id: i64,
    words: &str,
    mut scored: Vec<Scored>,
    most: i64,
  ) -> Held<Vec<Candidate>> {
    let lineages: Vec<i64> = scored.iter().map(|row| row.lineage).collect();
    let mut conn = self.connection().await?;
    let live: HashMap<i64, MemoryRow> = self
      .live_of(&mut conn, brain_id, &lineages)
      .await?
      .into_iter()
      .map(|row| (row.lineage_id, row))
      .collect();
    drop(conn);
    scored.retain(|row| live.contains_key(&row.lineage));
    let text = |lineage: i64| {
      let row = &live[&lineage];
      row.text.clone()
    };
    let size = usize::try_from(self.rules.rank_turn).unwrap_or(1).max(1);
    let mut unranked: Vec<&mut Scored> =
      scored.iter_mut().filter(|row| row.signals.rerank.is_none()).collect();
    for rows in unranked.chunks_mut(size) {
      let documents: Vec<String> = rows.iter().map(|row| text(row.lineage)).collect();
      let _behind = self.reranker.behind().await;
      let Some(turn) = self.reranker.admit(words, Duration::MAX) else {
        break;
      };
      let Some(scores) = self.reranker.scores(turn, words, &documents).await else {
        break;
      };
      for (row, score) in rows.iter_mut().zip(scores) {
        row.signals.rerank = Some(score);
      }
    }
    let by = |row: &Scored| score(&self.rules, &row.signals);
    scored.sort_by(|a, b| by(b).total_cmp(&by(a)));
    reading_places(&mut scored, most, |row| row.verified);
    Ok(
      scored
        .iter()
        .map(|row| Candidate {
          lineage: row.lineage,
          kind: live[&row.lineage].kind.clone(),
          created_at: live[&row.lineage].created_at,
          text: text(row.lineage),
        })
        .collect(),
    )
  }

  /// The rows judged, `read_batch` to a question and every question at once, each question's rows spread over
  /// the order, each question waited for `wait` milliseconds; none where no question answered.
  async fn judged(&self, question: &mut Question, scored: Vec<Scored>, wait: i64) -> Option<Judged> {
    let model = self.readings.model.as_ref()?;
    let most = self.rows_to_read();
    question.candidates = match self.best(question.brain_id, &question.words, scored, most).await {
      Ok(candidates) => candidates,
      Err(why) => {
        eprintln!("bmo-brain: an ask is not read: {why}");
        return None;
      }
    };
    let (name, speaker) = match self.names(question).await {
      Ok(names) => names,
      Err(why) => {
        eprintln!("bmo-brain: an ask is not read: {why}");
        return None;
      }
    };
    let head = head(question, &name, speaker.as_deref());
    let count = question
      .candidates
      .len()
      .div_ceil(usize::try_from(self.rules.read_batch).unwrap_or(1).max(1));
    let most_chars = usize::try_from(self.rules.read_chars).unwrap_or(0);
    let until = Instant::now() + Duration::from_millis(u64::try_from(wait).unwrap_or(0));
    let retry = Duration::from_millis(u64::try_from(self.rules.read_retry_ms).unwrap_or(0));
    let asked = (0..count).map(|first| {
      let rows: Vec<&Candidate> = question.candidates.iter().skip(first).step_by(count).collect();
      let words = prompt(&head, &name, &rows, most_chars);
      async move {
        let mut failure = "no answer in time".to_owned();
        let tries = async {
          for tried in 0..TRIES {
            if tried > 0 {
              tokio::time::sleep(retry).await;
            }
            match model.ask::<Picked>(None, &words, ANSWER_TOKENS).await {
              Ok(picked) => return Some(picked),
              Err(why) => failure = why,
            }
          }
          None
        };
        if let Ok(Some(picked)) = tokio::time::timeout_at(until, tries).await {
          return Some((rows, picked));
        }
        eprintln!("bmo-brain: rows of an ask are not read: {failure}");
        None
      }
    });
    let answered = join_all(asked).await;
    let complete = answered.iter().all(Option::is_some);
    let mut judged: Vec<(i64, bool)> = Vec::new();
    for (rows, picked) in answered.into_iter().flatten() {
      let numbers: Vec<u64> = picked.needed.iter().filter_map(Value::as_u64).collect();
      judged.extend(rows.iter().zip(1..).map(|(row, number)| (row.lineage, numbers.contains(&number))));
    }
    if judged.is_empty() {
      return None;
    }
    let of = |needed: bool| {
      let mine = |lineage: &i64| judged.contains(&(*lineage, needed));
      question.candidates.iter().map(|row| row.lineage).filter(mine).collect()
    };
    Some(Judged {
      needed: of(true),
      passed: of(false),
      complete,
    })
  }

  /// The brain's name and the speaker's, as their `name` memories say it.
  pub(super) async fn names(&self, question: &Question) -> Held<(String, Option<String>)> {
    let mut conn = self.connection().await?;
    let name: String = sqlx::query_scalar("SELECT name FROM brains WHERE id = $1")
      .bind(question.brain_id)
      .fetch_one(&mut *conn)
      .await?;
    let person: Option<i64> = sqlx::query_scalar(
      "SELECT id FROM subjects WHERE id = ANY($1) AND type = 'person' ORDER BY array_position($1, id) LIMIT 1",
    )
    .bind(&question.people)
    .fetch_optional(&mut *conn)
    .await?;
    let speaker = match person {
      Some(person) => sheet_names(&mut conn, question.brain_id, person, question.room)
        .await?
        .into_iter()
        .next()
        .map(|row| row.text.trim().to_owned()),
      None => None,
    };
    Ok((name, speaker))
  }

  /// The session's asks with rows waiting, oldest first, held to this transaction; one another recall of the
  /// session holds is left to it.
  pub(super) async fn claim_waiting(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    session: &str,
  ) -> Held<Vec<Waiting>> {
    let found: Vec<(i64, Vec<i64>)> = sqlx::query_as(
      "SELECT id, waiting FROM asks WHERE brain_id = $1 AND session_key = $2 AND waiting <> '{}' \
       ORDER BY id FOR UPDATE SKIP LOCKED",
    )
    .bind(brain_id)
    .bind(session)
    .fetch_all(conn)
    .await?;
    Ok(found.into_iter().map(|(ask_id, lineages)| Waiting { ask_id, lineages }).collect())
  }

  /// The live row of each of these lineages that has one, in the lineages' order.
  pub(super) async fn live_of(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    lineages: &[i64],
  ) -> Held<Vec<MemoryRow>> {
    Ok(
      sqlx::query_as(&format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND lineage_id = ANY($2) \
         AND status = 'active' ORDER BY array_position($2, lineage_id), id"
      ))
      .bind(brain_id)
      .bind(lineages)
      .fetch_all(conn)
      .await?,
    )
  }

  /// The rows gone from what waits, those of them printed now counted as handed.
  pub(super) async fn drop_waiting(
    &self,
    conn: &mut PgConnection,
    waiting: &[Waiting],
    gone: &[i64],
    printed: &[i64],
  ) -> Held<()> {
    let ids: Vec<i64> = waiting.iter().map(|ask| ask.ask_id).collect();
    sqlx::query(
      "UPDATE asks SET waiting = ARRAY(SELECT n FROM UNNEST(waiting) WITH ORDINALITY AS kept (n, place) \
       WHERE n <> ALL($2) ORDER BY place), \
       handed = handed || ARRAY(SELECT n FROM UNNEST(waiting) AS kept (n) WHERE n = ANY($3)) WHERE id = ANY($1)",
    )
    .bind(ids)
    .bind(gone)
    .bind(printed)
    .execute(conn)
    .await?;
    Ok(())
  }
}
