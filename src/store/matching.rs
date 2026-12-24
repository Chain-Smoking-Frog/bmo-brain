//! The nodes a turn matches and what they bring (docs/design.md, 「Recall」): the turn's words cut into pieces and
//! held to every node's phrasings, the kinds and steps a row stands at, and which instructions attach.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bmo_brain_client::{Memory, NodeRef, Relation, Trail};
use sqlx::PgConnection;

use super::nodes::{ALWAYS_KEY, MATTER, SITUATION};
use super::ranking::Weighed;
use super::reading::{Offering, Reading};
use super::rules::Rules;
use super::vectors::{dot, unit};
use super::words::stems;
use super::{Held, Store};

/// The most characters of one piece of a turn's words.
const PIECE_MOST: usize = 300;

/// How many of the turn's last pieces are looked for nodes.
const PIECES: usize = 4;

/// The most rows crossed to from one node.
const FAN_MOST: usize = 50;

/// The hops of a row no node or named subject leads to.
pub(super) const UNTIED: u8 = u8::MAX;

/// The words as pieces of at most `PIECE_MOST` characters, cut after a sentence or at a space where one stands,
/// the last `PIECES` of them.
pub(super) fn pieces(words: &str) -> Vec<String> {
  let chars: Vec<char> = words.trim().chars().collect();
  let mut out = Vec::new();
  let mut start = 0;
  while start < chars.len() {
    let mut end = (start + PIECE_MOST).min(chars.len());
    if end < chars.len() {
      let window = &chars[start..end];
      let sentence = window.iter().rposition(|c| matches!(c, '.' | '?' | '!' | '\n' | '。' | '？' | '！'));
      let cut = sentence
        .filter(|at| *at >= PIECE_MOST / 2)
        .or_else(|| window.iter().rposition(|c| c.is_whitespace()));
      if let Some(at) = cut.filter(|at| *at > 0) {
        end = start + at + 1;
      }
    }
    let piece: String = chars[start..end].iter().collect();
    if !piece.trim().is_empty() {
      out.push(piece.trim().to_owned());
    }
    start = end;
  }
  out.split_off(out.len().saturating_sub(PIECES))
}

#[derive(Debug)]
struct Phrase {
  stems: BTreeSet<String>,
  vector: Option<Vec<f32>>,
}

#[derive(Debug)]
struct Node {
  kind: String,
  text: String,
  always: bool,
  phrases: Vec<Phrase>,
}

/// A node's phrasing as the store gives it: the node's id, type and text, whether it is the node of every turn,
/// the phrasing and its vector where the current model made one.
type Stored = (i64, String, String, bool, String, Option<Vec<f32>>);

/// A brain's live nodes as a recall reads them.
#[derive(Debug, Default)]
pub(super) struct Nodes {
  by_id: BTreeMap<i64, Arc<Node>>,
}

impl Nodes {
  /// These nodes with the changed ones read again, or every node of the brain where none are named; the same
  /// ones where no node is among the changed.
  pub(super) async fn after(
    self: &Arc<Self>,
    conn: &mut PgConnection,
    brain_id: i64,
    model: &str,
    changed: Option<&[i64]>,
  ) -> Held<Arc<Self>> {
    let only = changed.map_or("", |_| "AND m.id = ANY($4)");
    let sql = format!(
      "SELECT m.id, m.type, m.text, COALESCE(m.key = $3, false), p.text, \
       CASE WHEN p.model = $2 THEN p.vector END FROM memories m JOIN node_phrasings p ON p.node_id = m.id \
       WHERE m.brain_id = $1 AND m.node AND m.status = 'active' {only} ORDER BY m.id, p.text"
    );
    let mut query = sqlx::query_as(&sql).bind(brain_id).bind(model).bind(ALWAYS_KEY);
    if let Some(changed) = changed {
      query = query.bind(changed);
    }
    let found: Vec<Stored> = query.fetch_all(&mut *conn).await?;
    let changed = changed.unwrap_or_default();
    if found.is_empty() && !changed.iter().any(|id| self.by_id.contains_key(id)) {
      return Ok(self.clone());
    }
    let mut read: BTreeMap<i64, Node> = BTreeMap::new();
    for (id, kind, text, always, phrasing, vector) in found {
      read
        .entry(id)
        .or_insert_with(|| Node {
          kind,
          text,
          always,
          phrases: Vec::new(),
        })
        .phrases
        .push(Phrase {
          stems: stems(&phrasing),
          vector: vector.and_then(|vector| unit(&vector)),
        });
    }
    let mut by_id = self.by_id.clone();
    for id in changed {
      by_id.remove(id);
    }
    by_id.extend(read.into_iter().map(|(id, node)| (id, Arc::new(node))));
    Ok(Arc::new(Self { by_id }))
  }
}

/// A turn held to a brain's nodes.
#[derive(Default)]
pub(super) struct Matched {
  nodes: Arc<Nodes>,
  /// Each node's score, the best of its phrasings; none where it could not be measured.
  scores: BTreeMap<i64, Option<f64>>,
  match_at: f64,
  instruction_at: f64,
  /// The named subjects that are a person or a room.
  people: BTreeSet<i64>,
  /// The other named subjects, an episode aside.
  others: BTreeSet<i64>,
  /// The rows a holder declared tied to a node.
  declared: BTreeSet<i64>,
  /// The ties a move gave an instruction, no road to it.
  muted: BTreeSet<(i64, i64)>,
  /// Each row a step or more away: the hops, the row it was crossed to from and the node crossed.
  reached: HashMap<i64, (u8, i64, i64)>,
}

/// Whether a row is an instruction: what a holder left, a rule, or a situation row of before.
pub(super) fn instruction(memory: &Memory) -> bool {
  memory.held_by.is_some() || memory.kind == "rule" || memory.kind == SITUATION
}

impl Matched {
  /// Whether any node was matched, so rows are grouped by what the turn matched of them.
  pub(super) fn grouped(&self) -> bool {
    self.scores.values().any(|score| score.is_some_and(|score| score >= self.match_at))
  }

  fn hit(&self, node: i64) -> bool {
    self.scores.get(&node).copied().flatten().is_some_and(|score| score >= self.match_at)
  }

  fn always(&self, node: i64) -> bool {
    self.nodes.by_id.get(&node).is_some_and(|node| node.always)
  }

  fn matter(&self, node: i64) -> bool {
    self.nodes.by_id.get(&node).is_some_and(|node| node.kind == MATTER)
  }

  fn calls<'a>(&'a self, memory: &'a Memory) -> impl Iterator<Item = i64> + 'a {
    let id = memory.id;
    memory
      .nodes
      .iter()
      .filter(|tie| tie.relation == Relation::Calls)
      .map(|tie| tie.id)
      .filter(move |node| !self.muted.contains(&(id, *node)))
  }

  /// Whether a row is still reached as before nodes: an instruction no holder declared on nodes, a row tied to
  /// none, or one carrying a condition no situation tie stands for yet. Its ties only add to that road.
  pub(super) fn unmigrated(&self, memory: &Memory) -> bool {
    if instruction(memory) && !self.declared.contains(&memory.id) {
      return true;
    }
    let mut calls = memory.nodes.iter().filter(|tie| tie.relation == Relation::Calls).peekable();
    calls.peek().is_none() || memory.recall_condition.is_some() && !calls.any(|tie| tie.kind == SITUATION)
  }

  /// Whether a row stands before every turn whatever it says: an instruction of before nodes, or one tied to
  /// the node of every turn.
  pub(super) fn standing(&self, memory: &Memory) -> bool {
    self.unmigrated(memory) || self.always_tied(memory)
  }

  /// Whether an instruction bound to rooms is bound to the turn's.
  fn in_room(&self, memory: &Memory) -> bool {
    let mut rooms = memory.subjects.iter().filter(|subject| subject.kind == "room").peekable();
    rooms.peek().is_none() || rooms.any(|subject| self.people.contains(&subject.id))
  }

  /// Whether an instruction attaches to this turn: always as before nodes, else in its rooms alone where it
  /// stands before every turn or a node it is tied to is matched at the lower score or could not be measured; one
  /// about a person, a room or a matter only where one of those is the turn's as well.
  pub(super) fn attaches(&self, memory: &Memory) -> bool {
    if self.unmigrated(memory) {
      return true;
    }
    if !self.in_room(memory) {
      return false;
    }
    if self.always_tied(memory) {
      return true;
    }
    let may = |node: i64| {
      self
        .scores
        .get(&node)
        .copied()
        .flatten()
        .is_none_or(|score| score >= self.instruction_at)
    };
    let about: Vec<i64> = memory
      .subjects
      .iter()
      .filter(|subject| matches!(subject.kind.as_str(), "person" | "room"))
      .map(|subject| subject.id)
      .collect();
    let matters: Vec<i64> = self.calls(memory).filter(|node| self.matter(*node)).collect();
    let restricted = !about.is_empty() || !matters.is_empty();
    let theirs = about.iter().any(|id| self.people.contains(id)) || matters.iter().any(|node| may(*node));
    self.calls(memory).any(may) && (!restricted || theirs)
  }

  /// Whether a row is tied to the node of every turn.
  pub(super) fn always_tied(&self, memory: &Memory) -> bool {
    self.calls(memory).any(|node| self.always(node))
  }

  /// Whether a node calls a row to mind at the score that matches it.
  pub(super) fn called(&self, memory: &Memory) -> bool {
    self.calls(memory).any(|node| self.hit(node))
  }

  /// Whether a node a row is tied to was measured at the score an instruction attaches by.
  pub(super) fn measured(&self, memory: &Memory) -> bool {
    self.calls(memory).any(|node| {
      self
        .scores
        .get(&node)
        .copied()
        .flatten()
        .is_some_and(|score| score >= self.instruction_at)
    })
  }

  /// The nodes a row is tied to that an instruction may attach by.
  pub(super) fn attaching_nodes(&self) -> Vec<i64> {
    self
      .nodes
      .by_id
      .keys()
      .copied()
      .filter(|id| self.scores.get(id).copied().flatten().is_none_or(|score| score >= self.instruction_at))
      .collect()
  }

  /// Whether the turn brings about what ends a row.
  pub(super) fn ending(&self, memory: &Memory) -> bool {
    memory.held_by.is_none()
      && !memory.fixed
      && memory.nodes.iter().any(|tie| tie.relation == Relation::Ends && self.hit(tie.id))
  }

  /// How many of the three kinds the turn matched of a row: its situation, the person or room it is about, and
  /// its matter, item or repository. A row about a person, a room or a matter gets nothing by its situation
  /// where none of them matched.
  pub(super) fn kinds(&self, weighed: &Weighed, said: bool) -> u8 {
    let memory = &weighed.memory;
    let about: Vec<i64> = memory
      .subjects
      .iter()
      .filter(|subject| matches!(subject.kind.as_str(), "person" | "room"))
      .map(|subject| subject.id)
      .collect();
    let matters: Vec<i64> = self.calls(memory).filter(|node| self.matter(*node)).collect();
    let person = about.iter().any(|id| self.people.contains(id));
    let unmigrated = self.unmigrated(memory);
    let matter = matters.iter().any(|node| self.hit(*node))
      || memory.subjects.iter().any(|subject| self.others.contains(&subject.id))
      || unmigrated && weighed.vector.is_some_and(|cosine| cosine >= self.match_at);
    let restricted = !about.is_empty() || !matters.is_empty();
    let situation = (!restricted || person || matter)
      && (self.calls(memory).any(|node| !self.matter(node) && self.hit(node)) || unmigrated && said);
    u8::from(situation) + u8::from(person && (situation || matter)) + u8::from(matter)
  }

  /// The rows a matched node calls to mind, at most `most`: those matching more kinds first, then the more
  /// important and the newer.
  pub(super) fn tied(&self, reading: &Reading, offering: Offering<'_>, most: usize) -> Vec<i64> {
    let rows: BTreeSet<i64> = self
      .nodes
      .by_id
      .iter()
      .filter(|(id, node)| !node.always && self.hit(**id))
      .flat_map(|(id, _)| reading.tied_to(*id))
      .copied()
      .filter(|id| reading.offered(*id, offering))
      .collect();
    let mut ranked: Vec<(u8, i16, i64)> = rows
      .into_iter()
      .map(|id| {
        let hit = |matter: bool| {
          reading.ties_of(id).iter().any(|node| self.hit(*node) && self.matter(*node) == matter)
        };
        let subjects = reading.subjects_of(id, usize::MAX).unwrap_or_default();
        let person = subjects.iter().any(|subject| self.people.contains(subject));
        let matter = hit(true) || subjects.iter().any(|subject| self.others.contains(subject));
        let kinds = u8::from(hit(false)) + u8::from(person) + u8::from(matter);
        (kinds, reading.importance(id), id)
      })
      .collect();
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    ranked.into_iter().take(most).map(|(.., id)| id).collect()
  }

  /// The rows a step or more from these across the matters they share, breadth first and at most `most`.
  pub(super) fn cross(
    &mut self,
    reading: &Reading,
    offering: Offering<'_>,
    from: &[i64],
    hops: i64,
    most: usize,
  ) -> Vec<i64> {
    let mut queue: VecDeque<(i64, u8)> = from.iter().map(|id| (*id, 0)).collect();
    let mut seen: BTreeSet<i64> = from.iter().copied().collect();
    let mut crossed = BTreeSet::new();
    let mut found = Vec::new();
    while let Some((row, at)) = queue.pop_front() {
      if i64::from(at) >= hops || at == UNTIED - 1 {
        continue;
      }
      for node in reading.ties_of(row).iter().copied() {
        // A matter very many rows share says too little to cross.
        if !self.matter(node) || !crossed.insert(node) || reading.tied_to(node).len() > FAN_MOST {
          continue;
        }
        let next = reading
          .tied_to(node)
          .iter()
          .copied()
          .filter(|id| !seen.contains(id) && reading.offered(*id, offering))
          .collect::<Vec<_>>();
        for id in next {
          if found.len() >= most {
            return found;
          }
          seen.insert(id);
          self.reached.insert(id, (at + 1, row, node));
          queue.push_back((id, at + 1));
          found.push(id);
        }
      }
    }
    found
  }

  /// The hops a row was crossed to at.
  pub(super) fn hops(&self, id: i64) -> Option<u8> {
    self.reached.get(&id).map(|(hops, ..)| *hops)
  }

  fn node_ref(&self, id: i64) -> Option<NodeRef> {
    self.nodes.by_id.get(&id).map(|node| NodeRef {
      id,
      kind: node.kind.clone(),
      text: node.text.clone(),
    })
  }

  /// How a row came to the turn: the matched nodes the first row of its path is tied to, the named subjects the
  /// row is about and the matters crossed to it.
  pub(super) fn trail(&self, memory: &Memory, reading: &Reading) -> Trail {
    let mut crossed = Vec::new();
    let mut at = memory.id;
    while let Some((_, from, node)) = self.reached.get(&at) {
      crossed.push(*node);
      at = *from;
    }
    let mut through: Vec<NodeRef> = reading
      .ties_of(at)
      .iter()
      .filter(|node| self.hit(**node))
      .filter_map(|node| self.node_ref(*node))
      .collect();
    through.extend(
      memory
        .subjects
        .iter()
        .filter(|subject| self.people.contains(&subject.id) || self.others.contains(&subject.id))
        .map(|subject| NodeRef {
          id: subject.id,
          kind: subject.kind.clone(),
          text: subject.key.clone(),
        }),
    );
    let tied = !through.is_empty() || !crossed.is_empty();
    through.extend(crossed.into_iter().rev().filter_map(|node| self.node_ref(node)));
    Trail {
      memory_id: memory.id,
      hops: tied.then(|| i64::from(self.hops(memory.id).unwrap_or(0))),
      through,
    }
  }
}

/// What a turn names and says, as its nodes are held to it.
pub(super) struct Turned<'a> {
  pub stems: &'a BTreeSet<String>,
  pub concepts: &'a [String],
  pub people: BTreeSet<i64>,
  pub others: BTreeSet<i64>,
  pub declared: &'a BTreeSet<i64>,
  pub muted: &'a BTreeSet<(i64, i64)>,
}

impl Store {
  /// Whether a brain holds a live node.
  pub(super) async fn has_nodes(&self, conn: &mut PgConnection, brain_id: i64) -> Held<bool> {
    Ok(
      sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memories WHERE brain_id = $1 AND node AND status = 'active')",
      )
      .bind(brain_id)
      .fetch_one(&mut *conn)
      .await?,
    )
  }

  /// The pieces of a turn's words embedded with no instruction, apart from the words whole and uncounted; none
  /// where the model gave no vectors in time.
  pub(super) async fn piece_vectors(&self, words: &str) -> Vec<Vec<f32>> {
    let pieces = pieces(words);
    let Some(patience) = self.vectors.patience() else {
      return Vec::new();
    };
    if pieces.is_empty() || self.vectors.unknown_model().is_some() {
      return Vec::new();
    }
    match self.vectors.embed_within(&pieces, patience.max(Duration::from_millis(1))).await {
      Ok(vectors) => vectors.iter().filter_map(|vector| unit(vector)).collect(),
      Err(_) => Vec::new(),
    }
  }

  /// Every node scored against the turn: the greatest cosine of a piece with a phrasing, a matter also matched
  /// where the turn holds every stem of a phrasing or names it as a concept.
  pub(super) fn matched(&self, nodes: Arc<Nodes>, turn: Turned<'_>, vectors: &[Vec<f32>]) -> Matched {
    let rules: &Rules = &self.rules;
    let concepts: Vec<BTreeSet<String>> = turn.concepts.iter().map(|phrase| stems(phrase)).collect();
    let scores = nodes
      .by_id
      .iter()
      .filter(|(_, node)| !node.always)
      .map(|(id, node)| {
        let said = node.kind == MATTER
          && node.phrases.iter().any(|phrase| {
            let mine = &phrase.stems;
            !mine.is_empty() && (mine.is_subset(turn.stems) || concepts.contains(mine))
          });
        let cosine = node
          .phrases
          .iter()
          .filter_map(|phrase| phrase.vector.as_ref())
          .flat_map(|mine| vectors.iter().map(|piece| f64::from(dot(mine, piece))))
          .reduce(f64::max);
        (*id, if said { Some(1.0) } else { cosine })
      })
      .collect();
    Matched {
      scores,
      match_at: rules.node_match,
      instruction_at: rules.node_instruction,
      people: turn.people,
      others: turn.others,
      declared: turn.declared.clone(),
      muted: turn.muted.clone(),
      reached: HashMap::new(),
      nodes,
    }
  }
}
