//! What a recall reads of a brain's live memories at once and reckons with in memory (docs/design.md,
//! 「Recall」): each row's type, status, importance and time of writing and its links, read anew each time; its
//! stems and its recall condition, which only a new row changes, kept by the row's id.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use regex::Regex;
use sqlx::PgConnection;

use super::Held;
use super::words::row_stems;

/// What never changes of a row once written.
#[derive(Debug)]
struct Fixed {
  stems: Arc<BTreeSet<String>>,
  /// The recall condition, lowercased as a word is looked for in it.
  condition: Option<String>,
}

/// A row not met before: its id, its stems, its text where it holds none yet, and its recall condition.
type Unkept = (i64, Option<Vec<String>>, String, Option<String>);

/// The rows' fixed parts read so far, by brain and row.
#[derive(Debug, Default)]
pub(crate) struct Kept {
  brains: Mutex<HashMap<i64, HashMap<i64, Arc<Fixed>>>>,
  /// The unit vector of each phrasing of a brain's nodes read so far, by its words.
  phrases: Mutex<HashMap<i64, Phrases>>,
}

type Phrases = HashMap<String, Arc<Vec<f32>>>;

impl Kept {
  pub(crate) fn phrases(&self, brain_id: i64) -> PhraseGuard<'_> {
    let mut held = self.phrases.lock().unwrap_or_else(PoisonError::into_inner);
    held.entry(brain_id).or_default();
    PhraseGuard { held, brain_id }
  }
}

/// One brain's kept phrasing vectors, held under their lock.
pub(crate) struct PhraseGuard<'a> {
  held: MutexGuard<'a, HashMap<i64, Phrases>>,
  brain_id: i64,
}

impl Deref for PhraseGuard<'_> {
  type Target = Phrases;

  fn deref(&self) -> &Phrases {
    &self.held[&self.brain_id]
  }
}

impl DerefMut for PhraseGuard<'_> {
  fn deref_mut(&mut self) -> &mut Phrases {
    self.held.entry(self.brain_id).or_default()
  }
}

struct Row {
  kind: String,
  held: bool,
  active: bool,
  importance: i16,
  created_at: i64,
  /// Its subjects, lowest id first.
  subjects: Vec<i64>,
  fixed: Arc<Fixed>,
}

/// A brain's live memories as one recall reads them.
pub(crate) struct Reading {
  rows: BTreeMap<i64, Row>,
  /// The rows about each subject, lowest id first.
  about: HashMap<i64, Vec<i64>>,
  /// The nodes that call each row to mind, and the rows each node calls, lowest id first.
  ties: HashMap<i64, Vec<i64>>,
  tied: HashMap<i64, Vec<i64>>,
  /// The rows a holder declared tied to a node that calls them.
  declared: BTreeSet<i64>,
  /// The ties a move gave an instruction, as (row, node): no road to it.
  muted: BTreeSet<(i64, i64)>,
}

/// Which rows a search or a walk may stand on: the active ones of a searched type, none written after the
/// asking session opened, and for a shared reading only those it may be handed.
#[derive(Clone, Copy)]
pub(crate) struct Offering<'a> {
  pub unsearched: &'a [&'a str],
  pub opened_at: Option<i64>,
  pub allowed: Option<&'a BTreeSet<i64>>,
}

impl Offering<'_> {
  pub(crate) fn allows(&self, id: i64) -> bool {
    self.allowed.is_none_or(|allowed| allowed.contains(&id))
  }

  fn holds(&self, id: i64, row: &Row) -> bool {
    row.active
      && self.allows(id)
      && !self.unsearched.contains(&row.kind.as_str())
      && self.opened_at.is_none_or(|at| row.created_at <= at)
  }
}

/// A text lowercased one character for one, as the database matches without case.
fn lowered(text: &str) -> String {
  text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

impl Reading {
  /// The brain's active and pending rows, the fixed parts of the ones not met before read and kept.
  pub(crate) async fn of(conn: &mut PgConnection, kept: &Kept, brain_id: i64) -> Held<Self> {
    let found: Vec<(i64, String, String, i16, i64, bool)> = sqlx::query_as(
      "SELECT id, type, status, importance, created_at, held_by IS NOT NULL FROM memories WHERE brain_id = $1 \
       AND NOT node AND status IN ('active', 'pending')",
    )
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
    let links: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT ms.memory_id, ms.subject_id FROM memory_subjects ms JOIN memories m ON m.id = ms.memory_id \
       WHERE m.brain_id = $1 AND m.status IN ('active', 'pending')",
    )
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut known: HashMap<i64, Arc<Fixed>> = {
      let brains = kept.brains.lock().unwrap_or_else(PoisonError::into_inner);
      let held = brains.get(&brain_id);
      found.iter().filter_map(|row| Some((row.0, held?.get(&row.0)?.clone()))).collect()
    };
    let missing: Vec<i64> = found.iter().map(|row| row.0).filter(|id| !known.contains_key(id)).collect();
    let mut unkept = BTreeSet::new();
    if !missing.is_empty() {
      let read: Vec<Unkept> = sqlx::query_as(
        "SELECT id, words, CASE WHEN words IS NULL THEN text ELSE '' END, recall_condition \
         FROM memories WHERE id = ANY($1)",
      )
      .bind(&missing)
      .fetch_all(&mut *conn)
      .await?;
      for (id, words, text, condition) in read {
        // A row written since this recall indexed the brain's words holds none yet: they are not kept.
        let stems = match words {
          Some(words) => words.into_iter().collect(),
          None => {
            unkept.insert(id);
            row_stems(&text, condition.as_deref())
          }
        };
        let fixed = Fixed {
          stems: Arc::new(stems),
          condition: condition.as_deref().map(lowered),
        };
        known.insert(id, Arc::new(fixed));
      }
    }
    let held = known
      .iter()
      .filter(|(id, _)| !unkept.contains(*id))
      .map(|(id, fixed)| (*id, fixed.clone()))
      .collect();
    kept.brains.lock().unwrap_or_else(PoisonError::into_inner).insert(brain_id, held);

    let mut rows: BTreeMap<i64, Row> = found
      .into_iter()
      .filter_map(|(id, kind, status, importance, created_at, held)| {
        let row = Row {
          kind,
          held,
          active: status == "active",
          importance,
          created_at,
          subjects: Vec::new(),
          fixed: known.remove(&id)?,
        };
        Some((id, row))
      })
      .collect();
    let mut about: HashMap<i64, Vec<i64>> = HashMap::new();
    for (memory, subject) in links {
      if let Some(row) = rows.get_mut(&memory) {
        row.subjects.push(subject);
        about.entry(subject).or_default().push(memory);
      }
    }
    let called: Vec<(i64, i64, bool, bool)> = sqlx::query_as(
      "SELECT l.memory_id, l.node_id, l.declared IS NOT NULL, l.moved FROM memory_links l JOIN memories m ON m.id = l.memory_id \
       JOIN memories n ON n.id = l.node_id WHERE m.brain_id = $1 AND m.status IN ('active', 'pending') \
       AND n.status = 'active' AND l.relation = 'calls' ORDER BY l.memory_id, l.node_id",
    )
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
    let (mut ties, mut tied): (HashMap<i64, Vec<i64>>, HashMap<i64, Vec<i64>>) = Default::default();
    let (mut declared, mut muted) = (BTreeSet::new(), BTreeSet::new());
    for (memory, node, by_holder, moved) in called {
      if by_holder {
        declared.insert(memory);
      }
      let instruction = rows
        .get(&memory)
        .is_some_and(|row| row.held || matches!(row.kind.as_str(), "rule" | "situation"));
      if moved && instruction {
        muted.insert((memory, node));
        continue;
      }
      ties.entry(memory).or_default().push(node);
      tied.entry(node).or_default().push(memory);
    }
    rows.values_mut().for_each(|row| row.subjects.sort_unstable());
    about.values_mut().for_each(|memories| memories.sort_unstable());
    Ok(Self {
      rows,
      about,
      ties,
      tied,
      declared,
      muted,
    })
  }

  /// The nodes that call a row to mind.
  pub(crate) fn ties_of(&self, id: i64) -> &[i64] {
    self.ties.get(&id).map_or(&[], Vec::as_slice)
  }

  /// The rows a holder declared tied to a node.
  pub(crate) fn declared(&self) -> &BTreeSet<i64> {
    &self.declared
  }

  /// The ties a move gave an instruction.
  pub(crate) fn muted(&self) -> &BTreeSet<(i64, i64)> {
    &self.muted
  }

  /// The rows a node calls to mind.
  pub(crate) fn tied_to(&self, node: i64) -> &[i64] {
    self.tied.get(&node).map_or(&[], Vec::as_slice)
  }

  /// Whether a search may stand on a row.
  pub(crate) fn offered(&self, id: i64, offering: Offering<'_>) -> bool {
    self.rows.get(&id).is_some_and(|row| offering.holds(id, row))
  }

  /// The importance of a live row.
  pub(crate) fn importance(&self, id: i64) -> i16 {
    self.rows.get(&id).map_or(0, |row| row.importance)
  }

  /// The stems of a live row.
  pub(crate) fn stems(&self, id: i64) -> Option<Arc<BTreeSet<String>>> {
    self.rows.get(&id).map(|row| row.fixed.stems.clone())
  }

  /// How many live rows stand, and their mean number of stems.
  pub(crate) fn size(&self) -> (i64, f64) {
    let total: usize = self.rows.values().map(|row| row.fixed.stems.len()).sum();
    let mean = if self.rows.is_empty() { 0.0 } else { total as f64 / self.rows.len() as f64 };
    (self.rows.len() as i64, mean)
  }

  /// How many live rows are about a subject.
  pub(crate) fn subject_fan(&self, subject: i64) -> i64 {
    self.about.get(&subject).map_or(0, |memories| memories.len() as i64)
  }

  /// How many live rows hold each of these stems.
  pub(crate) fn stem_fans(&self, stems: &BTreeSet<String>) -> BTreeMap<String, i64> {
    let mut fans: HashMap<&str, i64> = stems.iter().map(|stem| (stem.as_str(), 0)).collect();
    for row in self.rows.values() {
      for stem in row.fixed.stems.iter() {
        if let Some(fan) = fans.get_mut(stem.as_str()) {
          *fan += 1;
        }
      }
    }
    fans.into_iter().map(|(stem, fan)| (stem.to_owned(), fan)).collect()
  }

  /// The rows a turn's cues reach or whose condition it may say, at most `most`: a condition one of the turn's
  /// words is in first, then the sum of the weights of the cues the row holds, then importance, then the id.
  /// The cues come in one order, their weights beside them.
  pub(crate) fn candidates(
    &self,
    offering: Offering<'_>,
    (stems, stem_weights): (&[String], &[f64]),
    (subjects, subject_weights): (&[i64], &[f64]),
    asked: &BTreeSet<String>,
    most: usize,
  ) -> Vec<i64> {
    let stem_at: HashMap<&str, usize> =
      stems.iter().enumerate().map(|(at, stem)| (stem.as_str(), at)).collect();
    let subject_at: HashMap<i64, usize> = subjects.iter().enumerate().map(|(at, id)| (*id, at)).collect();
    let pattern = (!asked.is_empty()).then(|| {
      let any: Vec<String> = asked.iter().map(|word| regex::escape(&lowered(word))).collect();
      Regex::new(&any.join("|"))
    });
    // Words too many for one pattern are looked for one by one.
    let says = |condition: &str| match &pattern {
      Some(Ok(pattern)) => pattern.is_match(condition),
      Some(Err(_)) => asked.iter().any(|word| condition.contains(&lowered(word))),
      None => false,
    };
    // The weights of the cues held, added in the cues' order.
    let sum = |held: &mut Vec<usize>, weights: &[f64]| {
      held.sort_unstable();
      held.iter().fold(0.0, |total, at| total + weights[*at])
    };
    let (mut held_stems, mut held_subjects) = (Vec::new(), Vec::new());
    let mut found: Vec<(bool, f64, i16, i64)> = Vec::new();
    for (id, row) in self.rows.iter().filter(|(id, row)| offering.holds(**id, row)) {
      held_stems.clear();
      held_stems.extend(row.fixed.stems.iter().filter_map(|stem| stem_at.get(stem.as_str()).copied()));
      held_subjects.clear();
      held_subjects.extend(row.subjects.iter().filter_map(|subject| subject_at.get(subject).copied()));
      let said = row.fixed.condition.as_deref().is_some_and(says);
      if !said && held_stems.is_empty() && held_subjects.is_empty() {
        continue;
      }
      let weight = sum(&mut held_stems, stem_weights) + sum(&mut held_subjects, subject_weights);
      found.push((said, weight, row.importance, *id));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)).then(b.2.cmp(&a.2)).then(b.3.cmp(&a.3)));
    found.into_iter().take(most).map(|(_, _, _, id)| id).collect()
  }

  /// The subjects of a live row, where it has any and at most `most`.
  pub(crate) fn subjects_of(&self, id: i64, most: usize) -> Option<&[i64]> {
    let subjects = self.rows.get(&id)?.subjects.as_slice();
    (!subjects.is_empty() && subjects.len() <= most).then_some(subjects)
  }

  /// The offered rows about a subject, where it has any and at most `most`.
  pub(crate) fn rows_about(&self, subject: i64, offering: Offering<'_>, most: usize) -> Option<Vec<i64>> {
    let rows: Vec<i64> = self
      .about
      .get(&subject)?
      .iter()
      .copied()
      .filter(|id| self.rows.get(id).is_some_and(|row| offering.holds(*id, row)))
      .take(most.saturating_add(1))
      .collect();
    (!rows.is_empty() && rows.len() <= most).then_some(rows)
  }
}
