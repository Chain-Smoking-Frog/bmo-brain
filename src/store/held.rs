//! What a holder leaves in the brains of a deployment (docs/design.md, 「What a holder leaves」): one key's
//! standing set declared whole, written into the brains its reach names (every agent's brain where it names
//! none) and into each brain made later that the reach takes in, refused to every write that would change or
//! close a row of it, and withdrawn by that key alone.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{
  BrainKind, BrainsHeld, Declaration, Declared, DeclaredMemory, Holder, HolderReach, HoldersQuery, Labels,
  NewMemory, Page, Relation, SubjectKey, SubjectRef,
};
use sqlx::PgConnection;

use super::brains::{brain_of, event_scope};
use super::nodes::{
  ALWAYS_KEY, Embedded, Link, MATTER, NODE_TEXT_MOST, SITUATION, hold_nodes, links_by_row, node_text,
  standing_node,
};
use super::rows::keyed_row;
use super::sheets::written_type;
use super::subjects::own_keys;
use super::versions::{DEFAULT_IMPORTANCE, MemoryRow, importance, subjects_by_row};
use super::{Fault, Held, Store, TEXT_MOST};
use super::{key as key_rule, now, publish, text as text_rule};

/// The reason a withdrawal records on every row it closes, and the reason a declaration records on a row of its
/// own holder that the new set no longer stands for.
pub const HOLDER_WITHDRAWN: &str = "holder-withdrawn";
pub const HOLDER_REPLACED: &str = "holder-replaced";

/// The most rows one holder may declare at once.
const DECLARED_MOST: usize = 100;

/// The row a declared set stands for in one brain, with its subjects as the holder's words for them.
struct Standing {
  id: i64,
  kind: String,
  text: String,
  importance: i16,
  recall_condition: Option<String>,
  release_condition: Option<String>,
  labels: Labels,
  subjects: Vec<(String, String)>,
  /// The nodes the holder declared it tied to.
  nodes: BTreeSet<i64>,
}

/// Why a write that would change or close a row a holder left is refused; nothing where the row is the brain's
/// own. Every write that versions, merges, moves or restores a row asks here (docs/design.md,
/// 「What a holder leaves」).
pub(crate) fn held(row: &MemoryRow, what: &str) -> Held<()> {
  let Some(holder) = &row.held_by else {
    return Ok(());
  };
  Err(Fault::Conflict(format!(
    "Memory {id} is held by {holder:?}, which {what} may neither change nor close; only that holder's next \
     declaration or a withdrawal of its key ends it.",
    id = row.id
  )))
}

/// Why a write that would change or close a fixed row is refused; nothing where the row is not fixed. Every
/// write that versions, merges or moves a row asks here (docs/design.md, 「Versions」).
pub(crate) fn fixed(row: &MemoryRow, what: &str) -> Held<()> {
  if !row.fixed {
    return Ok(());
  }
  Err(Fault::Conflict(format!(
    "Memory {id} is fixed, which {what} may neither change nor close; it changes only once a person lifts the \
     fix in the console.",
    id = row.id
  )))
}

/// Whether the row already stands as the holder declares it: its words, its type, its weight, its conditions,
/// its labels and the subjects it is about. When it does, a declaration leaves it where it stands. A weight the
/// holder left out is asked for by the same default a row is written with, so a set declared twice answers that
/// nothing changed.
fn stands_as(
  declared: &DeclaredMemory,
  about: &[(String, String)],
  tied: Option<&Vec<Option<i64>>>,
  row: &Standing,
) -> bool {
  // The pairs as a set: the holder gives them in any order, and a row stands with each one once.
  let as_set = |pairs: Vec<(String, String)>| {
    let mut sorted = pairs;
    sorted.sort();
    sorted.dedup();
    sorted
  };
  let holds = as_set(row.subjects.clone());
  let asked = as_set(about.to_vec());

  declared.kind == row.kind
    && declared.text == row.text
    && declared.importance.unwrap_or(i64::from(DEFAULT_IMPORTANCE)) == i64::from(row.importance)
    && declared.recall_condition == row.recall_condition
    && declared.release_condition == row.release_condition
    && declared.labels == row.labels
    && asked == holds
    // A declaration that names no node leaves the ties as they are.
    && tied.is_none_or(|tied| {
      tied.iter().all(Option::is_some) && tied.iter().flatten().copied().collect::<BTreeSet<_>>() == row.nodes
    })
}

/// The ties a row declares, each a node's type and words; none where it says nothing of when it is needed. A
/// row saying it by a recall condition alone is tied to the condition as a situation, where a node holds that
/// many words, and stands before every turn.
fn declared_ties(memory: &DeclaredMemory) -> Option<Vec<(&'static str, &str)>> {
  if memory.situations.is_none() && memory.matters.is_none() && memory.always.is_none() {
    let condition = memory.recall_condition.as_deref()?;
    let situation = (condition.chars().count() <= NODE_TEXT_MOST).then_some((SITUATION, condition));
    return Some(situation.into_iter().chain([(SITUATION, ALWAYS_KEY)]).collect());
  }
  let situations = memory.situations.iter().flatten().map(|words| (SITUATION, words.as_str()));
  let matters = memory.matters.iter().flatten().map(|words| (MATTER, words.as_str()));
  let always = memory.always.filter(|always| *always).map(|_| (SITUATION, ALWAYS_KEY));
  Some(situations.chain(matters).chain(always).collect())
}

/// The shape a declaration's body must answer before anything is stood: one holder key, its rows keyed once
/// each, and every field of every row within what a row takes.
fn declared_rule(body: &Declaration) -> Held<()> {
  key_rule("heldBy", &body.held_by)?;
  if body.memories.is_empty() || body.memories.len() > DECLARED_MOST {
    return Err(Fault::BadRequest(format!(
      "memories holds {}; a declaration holds 1 to {DECLARED_MOST}.",
      body.memories.len()
    )));
  }

  let mut named: BTreeSet<&str> = BTreeSet::new();
  for memory in &body.memories {
    key_rule("key", &memory.key)?;
    if !named.insert(memory.key.as_str()) {
      return Err(Fault::BadRequest(format!("memories names the key {:?} twice.", memory.key)));
    }
    written_type(&memory.kind)?;
    text_rule("text", &memory.text, TEXT_MOST)?;
    for (field, words) in [
      ("recallCondition", memory.recall_condition.as_deref()),
      ("releaseCondition", memory.release_condition.as_deref()),
    ] {
      if let Some(words) = words {
        text_rule(field, words, super::CONDITION_MOST)?;
      }
    }
    importance(memory.importance)?;
    for (_, words) in declared_ties(memory).unwrap_or_default() {
      node_text("situations and matters", words)?;
    }
    if let Some(key) = &memory.actor_name {
      text_rule("actorName", key, TEXT_MOST)?;
    }
    for subject in &memory.subjects {
      key_rule("subjects.type", &subject.kind)?;
      key_rule("subjects.key", &subject.key)?;
    }
  }
  Ok(())
}

impl Store {
  /// A holder's whole set stood in every agent's brain: what stands as declared is left, what does not stand is
  /// written, and what the set no longer carries or stands otherwise is closed. The act is the same again where
  /// nothing differs.
  pub async fn declare(&self, body: &Declaration) -> Held<Declared> {
    declared_rule(body)?;

    let holder = body.held_by.as_str();
    let at = now();
    let mut asked: BTreeMap<&str, &DeclaredMemory> = BTreeMap::new();
    for memory in &body.memories {
      asked.insert(memory.key.as_str(), memory);
    }

    let mut tx = self.begin().await?;
    let brains = reached_brains(&mut tx, body.within.as_ref()).await?;
    if brains.is_empty() {
      return Err(Fault::Conflict(match &body.within {
        None => "No brain of the kind agent stands, so nothing holds a declaration; it is declared again once one \
                 does."
          .to_owned(),
        Some(_) => "No brain the declaration's reach names stands, so nothing holds it; it is declared again once \
                    one does."
          .to_owned(),
      }));
    }

    // Every brain's nodes held before anything is published, the order every writer of a node takes its locks in.
    for brain_id in &brains {
      hold_nodes(&mut tx, *brain_id).await?;
    }

    // The set leaves every brain its reach no longer takes in, and the reach is kept for a brain made later.
    let outside: Vec<i64> = sqlx::query_scalar(
      "SELECT DISTINCT brain_id FROM memories WHERE held_by = $1 AND status IN ('active', 'pending') \
       AND NOT (brain_id = ANY($2)) ORDER BY brain_id",
    )
    .bind(holder)
    .bind(&brains)
    .fetch_all(&mut *tx)
    .await?;
    let mut closed_outside = 0;
    for brain_id in outside {
      for row in self.standing_of(&mut tx, brain_id, holder).await?.values() {
        self.close_held(&mut tx, brain_id, row.id, HOLDER_WITHDRAWN, at).await?;
        closed_outside += 1;
      }
    }
    keep_reach(&mut tx, holder, body.within.as_ref(), at).await?;

    let mut declared = Declared {
      held_by: body.held_by.clone(),
      brains: brains.len() as i64,
      closed: closed_outside,
      ..Default::default()
    };
    for brain_id in brains {
      let standing = self.standing_of(&mut tx, brain_id, &body.held_by).await?;
      // Each declared row's subjects as this brain keys them.
      let mut about: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
      // And the nodes its declared words name among those that stand.
      let mut tied: BTreeMap<&str, Vec<Option<i64>>> = BTreeMap::new();
      for memory in &body.memories {
        about.insert(memory.key.as_str(), own_keys(&mut tx, brain_id, &memory.subjects).await?);
        if let Some(ties) = declared_ties(memory) {
          let mut found = Vec::with_capacity(ties.len());
          for (kind, words) in ties {
            found.push(declared_node(&mut tx, brain_id, kind, words).await?);
          }
          tied.insert(memory.key.as_str(), found);
        }
      }

      for (key, row) in &standing {
        let keep = asked
          .get(key.as_str())
          .is_some_and(|memory| stands_as(memory, &about[key.as_str()], tied.get(key.as_str()), row));
        if !keep {
          let reason = if asked.contains_key(key.as_str()) { HOLDER_REPLACED } else { HOLDER_WITHDRAWN };
          self.close_held(&mut tx, brain_id, row.id, reason, at).await?;
          declared.closed += 1;
        }
      }

      for memory in &body.memories {
        let held = standing.get(memory.key.as_str());
        let key = memory.key.as_str();
        if held.is_some_and(|row| stands_as(memory, &about[key], tied.get(key), row)) {
          continue;
        }
        let written = NewMemory {
          key: Some(memory.key.clone()),
          kind: memory.kind.clone(),
          text: memory.text.clone(),
          actor_name: memory.actor_name.clone().unwrap_or_else(|| holder.to_owned()),
          subjects: memory.subjects.clone(),
          importance: Some(i64::from(importance(memory.importance)?)),
          valid_from: memory.valid_from,
          recall_condition: memory.recall_condition.clone(),
          release_condition: memory.release_condition.clone(),
          schedule: None,
          labels: memory.labels.clone(),
          ..Default::default()
        };
        let links = match declared_ties(memory) {
          Some(ties) => self.declared_links(&mut tx, brain_id, &ties, holder, at).await?,
          None => vec![],
        };
        let id = self.add_held_in(&mut tx, brain_id, &written, at, holder, &links).await?;
        // The row it replaces hands on the ties the brain's own writers gave it, and every tie where the
        // declaration names none.
        if let Some(old) = held {
          inherit_held(&mut tx, old.id, id, declared_ties(memory).is_some()).await?;
          let row = self.member_of(&mut tx, brain_id, id).await?;
          publish(&mut tx, "memory.marked", Some(&event_scope(brain_id)), &row).await?;
        }
        declared.written += 1;
      }
    }

    declared.memories = sqlx::query_scalar::<_, i64>(
      "SELECT COUNT(*) FROM memories WHERE held_by = $1 AND status IN ('active', 'pending')",
    )
    .bind(&body.held_by)
    .fetch_one(&mut *tx)
    .await?;
    self.commit(tx).await?;
    Ok(declared)
  }

  /// The holders with live rows, by key.
  pub async fn holders(&self, query: &HoldersQuery) -> Held<Page<Holder>> {
    let limit = super::limit(query.limit)?;
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
      "SELECT held_by, COUNT(DISTINCT brain_id)::BIGINT, COUNT(*)::BIGINT FROM memories \
       WHERE held_by IS NOT NULL AND status IN ('active', 'pending') \
         AND ($1::TEXT IS NULL OR held_by ILIKE $2) AND ($3::TEXT IS NULL OR held_by > $3) \
       GROUP BY held_by ORDER BY held_by LIMIT $4",
    )
    .bind(query.q.as_deref())
    .bind(query.q.as_deref().map(super::holding))
    .bind(query.after.as_deref())
    .bind(limit + 1)
    .fetch_all(&mut *self.connection().await?)
    .await?;
    let items = rows
      .into_iter()
      .map(|(held_by, brains, memories)| Holder {
        held_by,
        brains,
        memories,
      })
      .collect();
    Ok(super::page(items, limit))
  }

  /// What withdrawing one holder's key would close now, nothing changed.
  pub async fn holder_held(&self, holder: &str) -> Held<BrainsHeld> {
    key_rule("holderKey", holder)?;
    let (brains, memories): (i64, i64) = sqlx::query_as(
      "SELECT COUNT(DISTINCT brain_id)::BIGINT, COUNT(*)::BIGINT FROM memories \
       WHERE held_by = $1 AND status IN ('active', 'pending')",
    )
    .bind(holder)
    .fetch_one(&mut *self.connection().await?)
    .await?;
    Ok(BrainsHeld { brains, memories })
  }

  /// Every live row of one holder's key closed in every brain, each with its own `memory.moved` event, in one
  /// transaction; where nothing stands, nothing is done and zeros are answered.
  pub async fn holder_withdraw(&self, holder: &str) -> Held<BrainsHeld> {
    key_rule("holderKey", holder)?;
    let at = now();
    let mut tx = self.begin().await?;
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {} FROM memories WHERE held_by = $1 AND status IN ('active', 'pending') ORDER BY brain_id, id",
      super::versions::MEMORY_COLUMNS
    ))
    .bind(holder)
    .fetch_all(&mut *tx)
    .await?;
    let mut closed = BrainsHeld::default();
    let mut brains: BTreeSet<i64> = BTreeSet::new();
    for row in rows {
      self.close_held(&mut tx, row.brain_id, row.id, HOLDER_WITHDRAWN, at).await?;
      brains.insert(row.brain_id);
      closed.memories += 1;
    }
    closed.brains = brains.len() as i64;
    keep_reach(&mut tx, holder, None, at).await?;
    self.commit(tx).await?;
    Ok(closed)
  }

  /// The rows every standing declaration leaves, written into a brain as it is made, so an agent arriving after
  /// a holder declared knows what the holder left.
  pub(crate) async fn standing_rows_in(&self, tx: &mut PgConnection, brain_id: i64, at: i64) -> Held<()> {
    // Only the holders whose reach takes the new brain in: one with no reach kept reaches every agent's brain,
    // and an account's reach the agents' brains that account owns.
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT DISTINCT ON (held_by, key) {} FROM memories \
       WHERE held_by IS NOT NULL AND status IN ('active', 'pending') \
       AND (NOT EXISTS (SELECT 1 FROM holder_reaches r WHERE r.held_by = memories.held_by) \
            OR EXISTS (SELECT 1 FROM holder_reaches r JOIN brains b ON b.id = $1 \
                       WHERE r.held_by = memories.held_by AND r.kind = 'agent' AND b.kind = 'agent' \
                       AND r.account_key = b.account_key)) \
       ORDER BY held_by, key, id",
      super::versions::MEMORY_COLUMNS
    ))
    .bind(brain_id)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let subjects = subjects_by_row(tx, &ids).await?;
    // The ties the holder declared, in the holder's own words: what the other brain's writers tied or said is
    // theirs.
    let ties: Vec<(i64, String, String)> = sqlx::query_as(
      "SELECT l.memory_id, n.type, l.declared FROM memory_links l JOIN memories n ON n.id = l.node_id \
       WHERE l.memory_id = ANY($1) AND l.declared IS NOT NULL ORDER BY l.memory_id, n.id",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    for row in rows {
      let Some(holder) = &row.held_by else {
        continue;
      };
      let body = NewMemory {
        key: row.key.clone(),
        kind: row.kind.clone(),
        text: row.text.clone(),
        subjects: subjects
          .get(&row.id)
          .cloned()
          .unwrap_or_default()
          .into_iter()
          .map(|subject| SubjectKey {
            kind: subject.kind,
            key: subject.key,
          })
          .collect(),
        importance: Some(i64::from(row.importance)),
        valid_from: Some(row.valid_from),
        recall_condition: row.recall_condition.clone(),
        release_condition: row.release_condition.clone(),
        schedule: None,
        labels: row.labels.0.clone(),
        actor_name: row.actor_name.clone(),
        ..Default::default()
      };
      let declared: Vec<(&str, &str)> = ties
        .iter()
        .filter(|(memory, ..)| *memory == row.id)
        .map(|(_, kind, words)| (kind.as_str(), words.as_str()))
        .collect();
      let links = self.declared_links(tx, brain_id, &declared, holder, at).await?;
      self.add_held_in(tx, brain_id, &body, at, holder, &links).await?;
    }
    Ok(())
  }

  /// The links a declaration's ties come to in a brain, each node made where no node says its words.
  async fn declared_links(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    ties: &[(&str, &str)],
    holder: &str,
    at: i64,
  ) -> Held<Vec<Link>> {
    if ties.is_empty() {
      return Ok(vec![]);
    }
    let brain = brain_of(&mut *tx, brain_id).await?;
    hold_nodes(&mut *tx, brain_id).await?;
    let mut links = Vec::with_capacity(ties.len());
    for (kind, words) in ties {
      let node = match declared_node(&mut *tx, brain_id, kind, words).await? {
        Some(node) => node,
        None if *words == ALWAYS_KEY => self.always_node(&mut *tx, &brain, at).await?,
        None => {
          self
            .create_node(tx, &brain, kind, words, &[], &Embedded::new(), holder, None, at)
            .await?
        }
      };
      links.push(Link {
        node,
        relation: Relation::Calls,
        declared: Some((*words).to_owned()),
        moved: false,
      });
    }
    Ok(links)
  }

  /// The holder's live rows in one brain, by the key the holder gave each.
  async fn standing_of(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    holder: &str,
  ) -> Held<BTreeMap<String, Standing>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
      "SELECT {} FROM memories WHERE brain_id = $1 AND held_by = $2 AND status IN ('active', 'pending') \
       ORDER BY key, id",
      super::versions::MEMORY_COLUMNS
    ))
    .bind(brain_id)
    .bind(holder)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let mut subjects = subjects_by_row(tx, &ids).await?;
    let declared: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT memory_id, node_id FROM memory_links WHERE memory_id = ANY($1) AND declared IS NOT NULL",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let mut standing: BTreeMap<String, Standing> = BTreeMap::new();
    for row in rows {
      let Some(key) = row.key.clone() else {
        continue;
      };
      let mine: Vec<(String, String)> = subjects
        .remove(&row.id)
        .unwrap_or_default()
        .into_iter()
        .map(|subject: SubjectRef| (subject.kind, subject.key))
        .collect();
      standing.insert(
        key,
        Standing {
          id: row.id,
          kind: row.kind,
          text: row.text,
          importance: row.importance,
          recall_condition: row.recall_condition,
          release_condition: row.release_condition,
          labels: row.labels.0,
          subjects: mine,
          nodes: declared.iter().filter(|(memory, _)| *memory == row.id).map(|(_, node)| *node).collect(),
        },
      );
    }
    Ok(standing)
  }

  /// One held row written, within a transaction: the first version's whole shape with the holder's key on it.
  async fn add_held_in(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    body: &NewMemory,
    at: i64,
    holder: &str,
    links: &[Link],
  ) -> Held<i64> {
    Ok(self.write_in(tx, brain_id, body, at, None, Some(holder), links).await?.id)
  }

  /// One held row closed: invalidated, holding until this moment, with its own `memory.moved` event.
  async fn close_held(
    &self,
    tx: &mut PgConnection,
    brain_id: i64,
    id: i64,
    reason: &str,
    at: i64,
  ) -> Held<()> {
    let closed: Option<MemoryRow> = sqlx::query_as::<_, MemoryRow>(&format!(
      "UPDATE memories SET status = 'invalidated', valid_to = $2, superseded_at = $2, reason = $3 \
       WHERE id = $1 AND status IN ('active', 'pending') RETURNING {}",
      super::versions::MEMORY_COLUMNS
    ))
    .bind(id)
    .bind(at)
    .bind(reason)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = closed else {
      return Ok(());
    };
    let ids = [row.id];
    let subjects = subjects_by_row(tx, &ids).await?;
    let nodes = links_by_row(tx, &ids).await?.remove(&ids[0]).unwrap_or_default();
    let member = row.member(subjects.get(&ids[0]).cloned().unwrap_or_default(), vec![], nodes)?;
    publish(tx, "memory.moved", Some(&event_scope(brain_id)), &member).await?;
    Ok(())
  }
}

/// The standing node a declared tie names, none where none says its words.
async fn declared_node(tx: &mut PgConnection, brain_id: i64, kind: &str, words: &str) -> Held<Option<i64>> {
  if words == ALWAYS_KEY {
    return Ok(keyed_row(tx, brain_id, ALWAYS_KEY, false).await?.map(|row| row.id));
  }
  standing_node(tx, brain_id, kind, &[words]).await
}

/// The ties of a replaced held row given to the row replacing it: the brain's own where the declaration names
/// its ties, every one where it names none.
async fn inherit_held(tx: &mut PgConnection, from: i64, to: i64, own_alone: bool) -> Held<()> {
  sqlx::query(
    "INSERT INTO memory_links (memory_id, node_id, relation, declared) \
     SELECT $2, node_id, relation, declared FROM memory_links WHERE memory_id = $1 \
     AND ($3 = FALSE OR declared IS NULL) ON CONFLICT DO NOTHING",
  )
  .bind(from)
  .bind(to)
  .bind(own_alone)
  .execute(&mut *tx)
  .await?;
  Ok(())
}

// The brains a reach names: every agent's brain where it names none, the agents' brains an account owns, or one
// org brain by its company and unit keys.
async fn reached_brains(tx: &mut PgConnection, within: Option<&HolderReach>) -> Held<Vec<i64>> {
  let Some(reach) = within else {
    return Ok(
      sqlx::query_scalar("SELECT id FROM brains WHERE kind = 'agent' ORDER BY id")
        .fetch_all(&mut *tx)
        .await?,
    );
  };
  match reach.kind.unwrap_or_default() {
    BrainKind::Agent => Ok(
      sqlx::query_scalar("SELECT id FROM brains WHERE kind = 'agent' AND account_key = $1 ORDER BY id")
        .bind(&reach.account_key)
        .fetch_all(&mut *tx)
        .await?,
    ),
    BrainKind::Org => {
      let Some(unit) = &reach.agent_key else {
        return Err(Fault::BadRequest("An org brain's reach names its unit as agentKey.".to_owned()));
      };
      Ok(
        sqlx::query_scalar(
          "SELECT id FROM brains WHERE kind = 'org' AND account_key = $1 AND agent_key = $2 ORDER BY id",
        )
        .bind(&reach.account_key)
        .bind(unit)
        .fetch_all(&mut *tx)
        .await?,
      )
    }
  }
}

// The holder's reach kept with its key, or forgotten where the declaration names none, so a brain made later is
// given the rows of the holders whose reach takes it in.
async fn keep_reach(
  tx: &mut PgConnection,
  holder: &str,
  within: Option<&HolderReach>,
  at: i64,
) -> Held<()> {
  match within {
    None => {
      sqlx::query("DELETE FROM holder_reaches WHERE held_by = $1")
        .bind(holder)
        .execute(&mut *tx)
        .await?;
    }
    Some(reach) => {
      sqlx::query(
        "INSERT INTO holder_reaches (held_by, kind, account_key, agent_key, declared_at) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (held_by) DO UPDATE SET kind = EXCLUDED.kind, account_key = EXCLUDED.account_key, \
         agent_key = EXCLUDED.agent_key, declared_at = EXCLUDED.declared_at",
      )
      .bind(holder)
      .bind(reach.kind.unwrap_or_default().name())
      .bind(&reach.account_key)
      .bind(&reach.agent_key)
      .bind(at)
      .execute(&mut *tx)
      .await?;
    }
  }
  Ok(())
}
