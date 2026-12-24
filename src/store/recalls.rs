//! How the recalls of the last quarter hour went (docs/design.md, 「Recall」): each turn's and step's recall kept
//! as it ends, a cut one among them, with the time each of its stages took, and the state the health answer says.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bmo_brain_client::{RecallHealth, RecallState, RecallTimes};
use tokio::time::Instant;

use super::Store;
use super::recall_times::Timed;

/// How long a recall counts in the health answer after it ended.
const WINDOW: Duration = Duration::from_secs(15 * 60);

/// The fewest recalls in the window that say anything but `well`.
const JUDGED_LEAST: usize = 5;

/// What a recall spends its time on.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Stage {
  Reading,
  /// The wait for the words' vector left once the brain is read.
  Embedding,
  Ranking,
  Choosing,
}

#[derive(Debug)]
struct Ended {
  at: Instant,
  took: Duration,
  stages: [Duration; 4],
  cut: bool,
  /// Whether it was handed a short answer, its own not ready in time.
  short: bool,
  /// Whether the reranker ranked its rows; none where there was nothing for one to rank.
  ranked: Option<bool>,
  /// Whether it searched by meaning; none where it was not to.
  meant: Option<bool>,
}

/// The recalls that ended within the window.
#[derive(Debug, Default)]
pub(crate) struct Recalls {
  ended: Mutex<VecDeque<Ended>>,
  /// The readings that ended, each by when and whether it judged the rows.
  readings: Mutex<VecDeque<(Instant, bool)>>,
}

/// Where a recall under way stands.
#[derive(Debug)]
struct Marks {
  entered: Instant,
  stage: Stage,
  stages: [Duration; 4],
  ranked: Option<bool>,
  meant: Option<bool>,
  /// The rows the reranker was to score, and those it did.
  rows_to_rank: usize,
  rows_ranked: usize,
}

/// What a recall's own task says of it as it goes, read by its caller, which may answer before the task ends.
#[derive(Debug, Clone)]
pub(crate) struct Progress {
  started: Instant,
  marks: Arc<Mutex<Marks>>,
}

impl Progress {
  /// When the recall started.
  pub(crate) fn started(&self) -> Instant {
    self.started
  }

  /// The time since the recall started.
  pub(crate) fn elapsed(&self) -> Duration {
    self.started.elapsed()
  }

  fn marks(&self) -> MutexGuard<'_, Marks> {
    self.marks.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  /// The stage under way closed and this one begun; a stage entered again adds to its time.
  pub(crate) fn enter(&self, stage: Stage) {
    let now = Instant::now();
    let mut marks = self.marks();
    let (under, since) = (marks.stage as usize, marks.entered);
    marks.stages[under] += now - since;
    (marks.entered, marks.stage) = (now, stage);
  }

  pub(crate) fn ranked(&self, ranked: bool) {
    self.marks().ranked = Some(ranked);
  }

  pub(crate) fn rows(&self, to_rank: usize, ranked: usize) {
    let mut marks = self.marks();
    (marks.rows_to_rank, marks.rows_ranked) = (to_rank, ranked);
  }

  pub(crate) fn meant(&self, meant: bool) {
    self.marks().meant = Some(meant);
  }
}

/// One recall under way, held by its caller. It is counted as it goes: finished, failed, or cut where it is
/// dropped first.
pub(crate) struct Watch<'a> {
  recalls: &'a Recalls,
  progress: Progress,
  counted: bool,
  cut: bool,
  short: bool,
  failed: bool,
  /// Where its times are kept, the brain it read and what for.
  kept: Option<(Store, i64, &'static str)>,
}

impl Watch<'_> {
  pub(crate) fn progress(&self) -> &Progress {
    &self.progress
  }

  /// The recall came to an answer or a failure of its own.
  pub(crate) fn ended(&mut self) {
    self.cut = false;
  }

  /// The recall's times are kept as it ends.
  pub(crate) fn keeping(&mut self, store: Store, brain_id: i64, purpose: &'static str) {
    self.kept = Some((store, brain_id, purpose));
  }

  /// The recall came to a failure.
  pub(crate) fn failed(&mut self) {
    self.ended();
    self.failed = true;
  }

  /// The recall is handed a short answer.
  pub(crate) fn short(&mut self) {
    self.short = true;
  }

  /// The recall is not one to count: what it was asked was refused.
  pub(crate) fn refused(&mut self) {
    self.counted = false;
  }
}

impl Drop for Watch<'_> {
  fn drop(&mut self) {
    if !self.counted {
      return;
    }
    let now = Instant::now();
    let marks = self.progress.marks();
    let mut stages = marks.stages;
    stages[marks.stage as usize] += now - marks.entered;
    if let Some((store, brain_id, purpose)) = self.kept.take() {
      let outcome = match () {
        () if self.cut => "cut",
        () if self.failed => "failed",
        () if self.short => "short",
        () => "whole",
      };
      store.keep_recall_time(Timed {
        brain_id,
        purpose,
        total_ms: millis(now - self.progress.started),
        stages: stages.map(millis),
        to_rank: marks.rows_to_rank,
        ranked: marks.rows_ranked,
        by_meaning: marks.meant,
        outcome,
      });
    }
    let mut ended = self.recalls.ended.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    prune(&mut ended);
    ended.push_back(Ended {
      at: now,
      took: now - self.progress.started,
      stages,
      cut: self.cut,
      short: self.short,
      ranked: marks.ranked,
      meant: marks.meant,
    });
  }
}

fn millis(time: Duration) -> i64 {
  i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

fn prune(ended: &mut VecDeque<Ended>) {
  while ended.front().is_some_and(|recall| recall.at.elapsed() > WINDOW) {
    ended.pop_front();
  }
}

fn prune_readings(readings: &mut VecDeque<(Instant, bool)>) {
  while readings.front().is_some_and(|(at, _)| at.elapsed() > WINDOW) {
    readings.pop_front();
  }
}

impl Recalls {
  /// A recall starting now, counted where `counted` says so.
  pub(crate) fn watch(&self, counted: bool) -> Watch<'_> {
    let now = Instant::now();
    let marks = Marks {
      entered: now,
      stage: Stage::Reading,
      stages: [Duration::ZERO; 4],
      ranked: None,
      meant: None,
      rows_to_rank: 0,
      rows_ranked: 0,
    };
    Watch {
      recalls: self,
      progress: Progress {
        started: now,
        marks: Arc::new(Mutex::new(marks)),
      },
      counted,
      cut: true,
      short: false,
      failed: false,
      kept: None,
    }
  }

  /// A reading after an answer ended, its result kept where `read` says so.
  pub(crate) fn read_ended(&self, read: bool) {
    let mut readings = self.readings.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_readings(&mut readings);
    readings.push_back((Instant::now(), read));
  }

  /// What the window's recalls came to, a recall being late where it ran past `kept_to` or was handed a short answer.
  pub(crate) fn health(&self, kept_to: Duration) -> RecallHealth {
    let mut ended = self.ended.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    prune(&mut ended);
    let count = |holds: &dyn Fn(&Ended) -> bool| ended.iter().filter(|recall| holds(recall)).count();
    let late = count(&|recall| recall.short || recall.took > kept_to);
    let to_rank = count(&|recall| recall.ranked.is_some());
    let unranked = count(&|recall| recall.ranked == Some(false));
    let to_mean = count(&|recall| recall.meant.is_some());
    let words_only = count(&|recall| recall.meant == Some(false));
    let mut readings = self.readings.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_readings(&mut readings);
    let read = readings.iter().filter(|(_, read)| *read).count();
    let unread = readings.len() - read;
    let state = if ended.len() < JUDGED_LEAST {
      RecallState::Well
    } else if late * 5 > ended.len() {
      RecallState::Late
    } else if unranked * 2 > to_rank {
      RecallState::Unranked
    } else if words_only * 2 > to_mean {
      RecallState::WordsOnly
    } else {
      RecallState::Well
    };
    let longest = ended.iter().max_by_key(|recall| recall.took).map(|recall| {
      let [reading, embedding, ranking, choosing] = recall.stages.map(millis);
      RecallTimes {
        total_ms: millis(recall.took),
        cut: recall.cut,
        reading_ms: reading,
        embedding_ms: embedding,
        ranking_ms: ranking,
        choosing_ms: choosing,
      }
    });
    let number = |count: usize| i64::try_from(count).unwrap_or(i64::MAX);
    RecallHealth {
      state,
      recalls: number(ended.len()),
      late: number(late),
      unranked: number(unranked),
      words_only: number(words_only),
      read: number(read),
      unread: number(unread),
      longest,
    }
  }
}
