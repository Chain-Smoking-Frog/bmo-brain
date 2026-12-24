//! What a recall reckons with of a brain's live memories and nodes, held in the process (docs/design.md,
//! 「Recall」): read whole once, then only the rows the store noted as changed since the last recall looked.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use regex::Regex;
use sqlx::PgConnection;

use super::matching::Nodes;
use super::words::row_stems;
use super::{Held, Store};

/// The brains held so far.
#[derive(Debug, Default)]
pub(crate) struct Kept {
  brains: Mutex<HashMap<i64, Arc<Entry>>>,
}

#[derive(Debug, Default)]
struct Entry {
  /// Held while the brain is brought up to the store, one at a time.
  turn: tokio::sync::Mutex<()>,
  /// The brain as the last of those left it, read without waiting for the next.
  last: Mutex<Option<Brain>>,
}

impl Entry {
  fn last(&self) -> MutexGuard<'_, Option<Brain>> {
    self.last.lock().unwrap_or_else(PoisonError::into_inner)
  }
}

/// One brain as the last recall of it left it.
#[derive(Debug, Clone)]
struct Brain {
  /// The oldest transaction still running when the changes were last looked for: every change not seen then is
  /// noted under this one or a later one.
  since: String,
  /// The changes noted from then on that are applied already, by transaction and row.
  applied: BTreeSet<(String, i64)>,
  reading: Arc<Reading>,
  nodes: Arc<Nodes>,
}

#[derive(Debug)]
struct Row {
  kind: String,
  held: bool,
  active: bool,
  importance: i16,
  created_at: i64,
  /// Its subjects, lowest id first.
  subjects: Vec<i64>,
  stems: Arc<BTreeSet<String>>,
  /// The recall condition, lowercased as a word is looked for in it.
  condition: Option<String>,
}

/// A row as the store gives it: its id, type, status, importance, time of writing, whether it is held, its stems,
/// its text where it has no stems yet, and its recall condition.
type Stored = (i64, String, String, i16, i64, bool, Option<Vec<String>>, String, Option<String>);

/// One node's call of a row to mind.
#[derive(Debug, Clone, Copy)]
struct Link {
  node: i64,
  declared: bool,
  moved: bool,
}

/// A brain's live memories as a recall reads them.
#[derive(Debug, Default)]
pub(crate) struct Reading {
  rows: BTreeMap<i64, Arc<Row>>,
  /// The calls of active nodes on each live memory, lowest node first.
  links: BTreeMap<i64, Arc<[Link]>>,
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

impl Store {
  /// A brain's live memories and nodes as last read, waiting for nothing; empty ones where it was never read.
  pub(super) fn last_held(&self, brain_id: i64) -> (Arc<Reading>, Arc<Nodes>) {
    let brains = self.reading.brains.lock().unwrap_or_else(PoisonError::into_inner);
    let held = brains
      .get(&brain_id)
      .and_then(|entry| entry.last().as_ref().map(|brain| (brain.reading.clone(), brain.nodes.clone())));
    held.unwrap_or_default()
  }

  /// Every brain of the store held as it stands now, one after another, and the ones deleted let go.
  pub async fn hold_brains(&self) -> Held<usize> {
    let mut conn = self.connection().await?;
    let brains: Vec<i64> =
      sqlx::query_scalar("SELECT id FROM brains ORDER BY id").fetch_all(&mut *conn).await?;
    let standing: BTreeSet<i64> = brains.iter().copied().collect();
    self
      .reading
      .brains
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|id, _| standing.contains(id));
    for brain_id in &brains {
      self.held_brain(&mut conn, *brain_id).await?;
    }
    Ok(brains.len())
  }

  /// Every brain held brought up to now, and the noted changes none of them can still need deleted.
  pub(crate) async fn refresh_held(&self) -> Held<()> {
    // Asked before any brain is brought up: every mark held from here on, one a recall is taking now among them,
    // is at this one or later.
    let floor: String = sqlx::query_scalar("SELECT pg_snapshot_xmin(pg_current_snapshot())::text")
      .fetch_one(&self.pool)
      .await?;
    self.hold_brains().await?;
    sqlx::query("DELETE FROM recall_changes WHERE xid < $1::text::xid8")
      .bind(floor)
      .execute(&self.pool)
      .await?;
    Ok(())
  }

  /// The times of recalls written before `before` deleted.
  pub(crate) async fn prune_recall_times(&self, before: i64) -> Held<()> {
    sqlx::query("DELETE FROM recall_times WHERE at < $1")
      .bind(before)
      .execute(&self.pool)
      .await?;
    Ok(())
  }

  /// A brain's live memories and nodes as they stand now. The connection's transaction has written nothing of
  /// them, since what is read here is held past it.
  pub(super) async fn held_brain(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
  ) -> Held<(Arc<Reading>, Arc<Nodes>)> {
    let entry = {
      let mut brains = self.reading.brains.lock().unwrap_or_else(PoisonError::into_inner);
      brains.entry(brain_id).or_default().clone()
    };
    let _turn = entry.turn.lock().await;
    let held = entry.last().clone();
    // Asked before any row is read, so a change committed in between is looked at again and never missed.
    let (since, transactions, rows): (String, Vec<String>, Vec<i64>) = sqlx::query_as(
      "SELECT pg_snapshot_xmin(pg_current_snapshot())::text, COALESCE(array_agg(xid::text), '{}'), \
       COALESCE(array_agg(row_id), '{}') FROM recall_changes WHERE brain_id = $1 AND xid >= $2::text::xid8",
    )
    .bind(brain_id)
    .bind(held.as_ref().map(|brain| brain.since.as_str()))
    .fetch_one(&mut *conn)
    .await?;
    let applied: BTreeSet<(String, i64)> = transactions.into_iter().zip(rows).collect();
    let model = self.vectors.model().unwrap_or_default();
    let (reading, nodes) = match held.as_ref() {
      Some(brain) => {
        let changed: BTreeSet<i64> = applied.difference(&brain.applied).map(|(_, row)| *row).collect();
        if changed.is_empty() {
          (brain.reading.clone(), brain.nodes.clone())
        } else {
          let changed: Vec<i64> = changed.into_iter().collect();
          let reading = brain.reading.after(conn, brain_id, Some(&changed)).await?;
          (Arc::new(reading), brain.nodes.after(conn, brain_id, model, Some(&changed)).await?)
        }
      }
      None => {
        let reading = Reading::default().after(conn, brain_id, None).await?;
        (Arc::new(reading), Arc::<Nodes>::default().after(conn, brain_id, model, None).await?)
      }
    };
    *entry.last() = Some(Brain {
      since,
      applied,
      reading: reading.clone(),
      nodes: nodes.clone(),
    });
    Ok((reading, nodes))
  }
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
  /// This reading with the changed rows and the calls on or by them read again, or the brain read whole where
  /// none are named.
  async fn after(&self, conn: &mut PgConnection, brain_id: i64, changed: Option<&[i64]>) -> Held<Self> {
    let (mut rows, mut links) = (self.rows.clone(), self.links.clone());
    if let Some(changed) = changed {
      let gone: BTreeSet<i64> = changed.iter().copied().collect();
      rows.retain(|id, _| !gone.contains(id));
      links.retain(|id, _| !gone.contains(id));
      for calls in links.values_mut() {
        if calls.iter().any(|link| gone.contains(&link.node)) {
          *calls = calls.iter().copied().filter(|link| !gone.contains(&link.node)).collect();
        }
      }
    }

    let only = changed.map_or("", |_| "AND id = ANY($2)");
    let sql = format!(
      "SELECT id, type, status, importance, created_at, held_by IS NOT NULL, words, \
       CASE WHEN words IS NULL THEN text ELSE '' END, recall_condition FROM memories \
       WHERE brain_id = $1 AND NOT node AND status IN ('active', 'pending') {only}"
    );
    let mut query = sqlx::query_as(&sql).bind(brain_id);
    if let Some(changed) = changed {
      query = query.bind(changed);
    }
    let found: Vec<Stored> = query.fetch_all(&mut *conn).await?;

    let only = changed.map_or("", |_| "AND m.id = ANY($2)");
    let sql = format!(
      "SELECT ms.memory_id, ms.subject_id FROM memory_subjects ms JOIN memories m ON m.id = ms.memory_id \
       WHERE m.brain_id = $1 AND m.status IN ('active', 'pending') {only}"
    );
    let mut query = sqlx::query_as(&sql).bind(brain_id);
    if let Some(changed) = changed {
      query = query.bind(changed);
    }
    let linked: Vec<(i64, i64)> = query.fetch_all(&mut *conn).await?;
    let mut subjects: HashMap<i64, Vec<i64>> = HashMap::new();
    for (memory, subject) in linked {
      subjects.entry(memory).or_default().push(subject);
    }

    for (id, kind, status, importance, created_at, held, words, text, condition) in found {
      let stems = match words {
        Some(words) => words.into_iter().collect(),
        None => row_stems(&text, condition.as_deref()),
      };
      let mut about = subjects.remove(&id).unwrap_or_default();
      about.sort_unstable();
      let row = Row {
        kind,
        held,
        active: status == "active",
        importance,
        created_at,
        subjects: about,
        stems: Arc::new(stems),
        condition: condition.as_deref().map(lowered),
      };
      rows.insert(id, Arc::new(row));
    }

    let only = changed.map_or("", |_| "AND (l.memory_id = ANY($2) OR l.node_id = ANY($2))");
    let sql = format!(
      "SELECT l.memory_id, l.node_id, l.declared IS NOT NULL, l.moved FROM memory_links l \
       JOIN memories m ON m.id = l.memory_id JOIN memories n ON n.id = l.node_id WHERE m.brain_id = $1 \
       AND m.status IN ('active', 'pending') AND n.status = 'active' AND l.relation = 'calls' {only}"
    );
    let mut query = sqlx::query_as(&sql).bind(brain_id);
    if let Some(changed) = changed {
      query = query.bind(changed);
    }
    let called: Vec<(i64, i64, bool, bool)> = query.fetch_all(&mut *conn).await?;
    let mut read: HashMap<i64, Vec<Link>> = HashMap::new();
    for (memory, node, declared, moved) in called {
      read.entry(memory).or_default().push(Link {
        node,
        declared,
        moved,
      });
    }
    for (memory, mut calls) in read {
      // A row whose node alone changed keeps its calls by the others.
      calls.extend(links.get(&memory).into_iter().flat_map(|kept| kept.iter().copied()));
      calls.sort_unstable_by_key(|link| link.node);
      links.insert(memory, calls.into());
    }
    Ok(Self::over(rows, links))
  }

  /// The reading of these rows and calls, with what is looked up across them.
  fn over(rows: BTreeMap<i64, Arc<Row>>, links: BTreeMap<i64, Arc<[Link]>>) -> Self {
    let mut about: HashMap<i64, Vec<i64>> = HashMap::new();
    for (id, row) in &rows {
      for subject in &row.subjects {
        about.entry(*subject).or_default().push(*id);
      }
    }
    let (mut ties, mut tied): (HashMap<i64, Vec<i64>>, HashMap<i64, Vec<i64>>) = Default::default();
    let (mut declared, mut muted) = (BTreeSet::new(), BTreeSet::new());
    for (memory, calls) in &links {
      let instruction = rows
        .get(memory)
        .is_some_and(|row| row.held || matches!(row.kind.as_str(), "rule" | "situation"));
      for link in calls.iter() {
        if link.declared {
          declared.insert(*memory);
        }
        if link.moved && instruction {
          muted.insert((*memory, link.node));
          continue;
        }
        ties.entry(*memory).or_default().push(link.node);
        tied.entry(link.node).or_default().push(*memory);
      }
    }
    Self {
      rows,
      links,
      about,
      ties,
      tied,
      declared,
      muted,
    }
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
    self.rows.get(&id).map(|row| row.stems.clone())
  }

  /// How many live rows stand, and their mean number of stems.
  pub(crate) fn size(&self) -> (i64, f64) {
    let total: usize = self.rows.values().map(|row| row.stems.len()).sum();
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
      for stem in row.stems.iter() {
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
      held_stems.extend(row.stems.iter().filter_map(|stem| stem_at.get(stem.as_str()).copied()));
      held_subjects.clear();
      held_subjects.extend(row.subjects.iter().filter_map(|subject| subject_at.get(subject).copied()));
      let said = row.condition.as_deref().is_some_and(says);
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
