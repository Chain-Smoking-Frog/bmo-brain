//! The nodes memories are tied to (docs/design.md, 「Nodes」): a node is a memory row marked `node`, a situation
//! or a matter, found by its phrasings; a link ties a memory to it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bmo_brain_client::{
  Brain, Memory, NewNode, NodeLink, NodeLinking, NodeRef, NodeWant, Phrasing, PhrasingQuery, Relation,
  Standing, UnlinkQuery,
};
use sqlx::{FromRow, PgConnection};

use super::brains::{brain_of, event_scope, given};
use super::orgs::{Marks, about_row, heads_only, judged};
use super::rows::{NewRow, insert_row, keyed_row};
use super::vectors::{dot, unit};
use super::versions::{DEFAULT_IMPORTANCE, MemoryRow};
use super::words::stems;
use super::{Fault, Held, Store, now, publish};

pub(crate) const SITUATION: &str = "situation";
pub(crate) const MATTER: &str = "matter";

/// The key of the one node whose memories stand before every turn.
pub(crate) const ALWAYS_KEY: &str = "node:always";

const ALWAYS_TEXT: &str = "Every turn.";

/// The most characters a node's words, and each of its phrasings, hold.
pub(crate) const NODE_TEXT_MOST: usize = 300;

/// The most nodes a likes reading offers.
const OFFERED: usize = 8;

/// The actor a node a declaration or a brain file makes is written by, where none is named.
pub(crate) const NODE_ACTOR: &str = "brain";

/// A link to write from a memory.
#[derive(Debug, Clone)]
pub(crate) struct Link {
  pub node: i64,
  pub relation: Relation,
  /// The node's words as a holder declared them.
  pub declared: Option<String>,
  /// Whether a move gave it to a memory that stood before.
  pub moved: bool,
}

/// The vectors of words embedded before a write, by the words.
pub(crate) type Embedded = HashMap<String, Vec<f32>>;

/// What a node's words come to.
pub(crate) enum Resolved {
  Stands(i64),
  /// No node says it; these are near.
  Near(Vec<NodeRef>),
  /// No node says it or anything near.
  New,
}

pub(crate) fn node_kind(kind: &str) -> Held<()> {
  if kind == SITUATION || kind == MATTER {
    Ok(())
  } else {
    Err(Fault::BadRequest(format!("A node's type is {kind:?}; it is {SITUATION} or {MATTER}.")))
  }
}

pub(crate) fn node_text(field: &str, value: &str) -> Held<()> {
  super::text(field, value, NODE_TEXT_MOST)
}

/// Words with each run of whitespace one space, in lower case.
pub(crate) fn folded(words: &str) -> String {
  words.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Whether two ways of saying a node are one: the same words, or for a matter the same stems. A situation's
/// stems drop the words that say who did what and whether it happened, so they only put it near.
fn same_words(kind: &str, a: &str, b: &str) -> bool {
  if folded(a) == folded(b) {
    return true;
  }
  let (x, y) = (stems(a), stems(b));
  kind == MATTER && !x.is_empty() && x == y
}

fn stem_overlap(a: &str, b: &str) -> f64 {
  let (a, b) = (stems(a), stems(b));
  let shared = a.intersection(&b).count() as f64;
  let all = a.union(&b).count() as f64;
  if all == 0.0 { 0.0 } else { shared / all }
}

#[derive(FromRow)]
struct Said {
  id: i64,
  node_text: String,
  phrasing: String,
  vector: Option<Vec<f32>>,
}

/// Every phrasing of a brain's live nodes of a type, the `always` node aside, with its vector under the model.
async fn said(conn: &mut PgConnection, brain_id: i64, kind: &str, model: &str) -> Held<Vec<Said>> {
  Ok(
    sqlx::query_as(
      "SELECT m.id, m.text AS node_text, p.text AS phrasing, CASE WHEN p.model = $4 THEN p.vector END AS vector \
       FROM memories m JOIN node_phrasings p ON p.node_id = m.id WHERE m.brain_id = $1 AND m.node AND m.type = $2 \
       AND m.status = 'active' AND m.key IS DISTINCT FROM $3 ORDER BY m.id, p.text",
    )
    .bind(brain_id)
    .bind(kind)
    .bind(ALWAYS_KEY)
    .bind(model)
    .fetch_all(&mut *conn)
    .await?,
  )
}

/// Each node's score against some words and their vectors, the best of its phrasings: the greater of the cosine
/// and the share of stems.
fn scored(said: &[Said], words: &[&str], vectors: &[&[f32]]) -> Vec<(f64, f64, i64, String)> {
  let mut best: BTreeMap<i64, (f64, f64, &str)> = BTreeMap::new();
  for one in said {
    let overlap = words.iter().map(|w| stem_overlap(w, &one.phrasing)).fold(0.0, f64::max);
    let cosine = one
      .vector
      .as_deref()
      .and_then(unit)
      .map_or(0.0, |mine| vectors.iter().map(|v| f64::from(dot(&mine, v))).fold(0.0, f64::max));
    let entry = best.entry(one.id).or_insert((0.0, 0.0, &one.node_text));
    entry.0 = entry.0.max(cosine);
    entry.1 = entry.1.max(overlap);
  }
  let mut out: Vec<(f64, f64, i64, String)> = best
    .into_iter()
    .map(|(id, (cosine, overlap, text))| (cosine, overlap, id, text.to_owned()))
    .collect();
  out.sort_by(|a, b| {
    b.0
      .max(b.1)
      .partial_cmp(&a.0.max(a.1))
      .unwrap_or(std::cmp::Ordering::Equal)
      .then(a.2.cmp(&b.2))
  });
  out
}

/// The node of a brain saying any of these words.
pub(crate) async fn standing_node(
  conn: &mut PgConnection,
  brain_id: i64,
  kind: &str,
  words: &[&str],
) -> Held<Option<i64>> {
  let said = said(conn, brain_id, kind, "").await?;
  // The same words before the same stems, so a node's own words find that node first.
  let exact = said.iter().find(|one| words.iter().any(|w| folded(w) == folded(&one.phrasing)));
  Ok(
    exact
      .or_else(|| said.iter().find(|one| words.iter().any(|w| same_words(kind, w, &one.phrasing))))
      .map(|one| one.id),
  )
}

/// A brain held against every other writer that takes it until the transaction ends, so two writers make one node.
/// A write that changes a standing row or a schedule takes it too, before it locks a row or publishes an event.
pub(crate) async fn hold_brain(conn: &mut PgConnection, brain_id: i64) -> Held<()> {
  sqlx::query("SELECT id FROM brains WHERE id = $1 FOR NO KEY UPDATE")
    .bind(brain_id)
    .execute(&mut *conn)
    .await?;
  Ok(())
}

/// Several brains held as `hold_brain` holds one, in the order of their ids, so two such writers never wait on
/// each other.
pub(crate) async fn hold_each_brain(
  conn: &mut PgConnection,
  brain_ids: impl IntoIterator<Item = i64>,
) -> Held<()> {
  for brain_id in brain_ids.into_iter().collect::<BTreeSet<_>>() {
    hold_brain(&mut *conn, brain_id).await?;
  }
  Ok(())
}

pub(crate) async fn phrasings_of(conn: &mut PgConnection, node_id: i64) -> Held<Vec<String>> {
  Ok(
    sqlx::query_scalar("SELECT text FROM node_phrasings WHERE node_id = $1 ORDER BY text")
      .bind(node_id)
      .fetch_all(&mut *conn)
      .await?,
  )
}

/// Ways of saying a node kept on it, those it holds already left as they are.
pub(crate) async fn say(
  conn: &mut PgConnection,
  node_id: i64,
  words: &[&str],
  embedded: &Embedded,
  model: Option<&str>,
) -> Held<()> {
  for text in words {
    let vector = embedded.get(*text);
    sqlx::query(
      "INSERT INTO node_phrasings (node_id, text, model, vector) VALUES ($1, $2, $3, $4) \
       ON CONFLICT (node_id, text) DO NOTHING",
    )
    .bind(node_id)
    .bind(text)
    .bind(vector.and(model))
    .bind(vector)
    .execute(&mut *conn)
    .await?;
  }
  Ok(())
}

/// The links of each of these rows to nodes that stand, by row id.
pub(crate) async fn links_by_row(
  conn: &mut PgConnection,
  ids: &[i64],
) -> Held<BTreeMap<i64, Vec<NodeLink>>> {
  let rows: Vec<(i64, i64, String, String, String, bool)> = sqlx::query_as(
    "SELECT l.memory_id, n.id, n.type, n.text, l.relation, l.declared IS NOT NULL FROM memory_links l JOIN memories n ON n.id = l.node_id \
     WHERE l.memory_id = ANY($1) AND n.status IN ('active', 'pending') ORDER BY l.memory_id, n.id, l.relation",
  )
  .bind(ids)
  .fetch_all(&mut *conn)
  .await?;
  let mut by_row: BTreeMap<i64, Vec<NodeLink>> = BTreeMap::new();
  for (memory, id, kind, text, relation, declared) in rows {
    let relation = if relation == Relation::Ends.name() { Relation::Ends } else { Relation::Calls };
    by_row.entry(memory).or_default().push(NodeLink {
      id,
      kind,
      text,
      relation,
      declared,
    });
  }
  Ok(by_row)
}

/// Links written from a memory, one it has already left as it is.
pub(crate) async fn link(conn: &mut PgConnection, memory_id: i64, links: &[Link]) -> Held<()> {
  for link in links {
    sqlx::query(
      "INSERT INTO memory_links (memory_id, node_id, relation, declared, moved) VALUES ($1, $2, $3, $4, $5) \
       ON CONFLICT DO NOTHING",
    )
    .bind(memory_id)
    .bind(link.node)
    .bind(link.relation.name())
    .bind(&link.declared)
    .bind(link.moved)
    .execute(&mut *conn)
    .await?;
  }
  Ok(())
}

/// The links of these rows given to another, those of a `type:relation` in `dropped` left behind.
pub(crate) async fn inherit(
  conn: &mut PgConnection,
  from: &[i64],
  to: i64,
  dropped: &[String],
) -> Held<()> {
  sqlx::query(
    "INSERT INTO memory_links (memory_id, node_id, relation, declared, moved) \
     SELECT $2, l.node_id, l.relation, l.declared, l.moved FROM memory_links l JOIN memories n ON n.id = l.node_id \
     WHERE l.memory_id = ANY($1) AND n.status IN ('active', 'pending') \
     AND NOT ((n.type || ':' || l.relation) = ANY($3)) ORDER BY l.memory_id DESC ON CONFLICT DO NOTHING",
  )
  .bind(from)
  .bind(to)
  .bind(dropped)
  .execute(&mut *conn)
  .await?;
  Ok(())
}

/// The links and phrasings of nodes moved to the node that replaces them, their words kept as phrasings of it.
pub(crate) async fn succeed(conn: &mut PgConnection, from: &[i64], to: i64) -> Held<()> {
  sqlx::query(
    "INSERT INTO memory_links (memory_id, node_id, relation, declared, moved) \
     SELECT memory_id, $2, relation, declared, moved FROM memory_links WHERE node_id = ANY($1) ON CONFLICT DO NOTHING",
  )
  .bind(from)
  .bind(to)
  .execute(&mut *conn)
  .await?;
  sqlx::query("DELETE FROM memory_links WHERE node_id = ANY($1)")
    .bind(from)
    .execute(&mut *conn)
    .await?;
  sqlx::query(
    "INSERT INTO node_phrasings (node_id, text, model, vector) \
     SELECT $2, text, model, vector FROM node_phrasings WHERE node_id = ANY($1) ON CONFLICT DO NOTHING",
  )
  .bind(from)
  .bind(to)
  .execute(&mut *conn)
  .await?;
  sqlx::query(
    "INSERT INTO node_phrasings (node_id, text) SELECT $2, text FROM memories WHERE id = ANY($1) OR id = $2 \
     ON CONFLICT DO NOTHING",
  )
  .bind(from)
  .bind(to)
  .execute(&mut *conn)
  .await?;
  sqlx::query("DELETE FROM node_phrasings WHERE node_id = ANY($1)")
    .bind(from)
    .execute(&mut *conn)
    .await?;
  Ok(())
}

/// Why a node may not be closed: live memories are still tied to it.
pub(crate) async fn unlinked(conn: &mut PgConnection, node_id: i64) -> Held<()> {
  let tied: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM memory_links l JOIN memories m ON m.id = l.memory_id \
     WHERE l.node_id = $1 AND m.status IN ('active', 'pending')",
  )
  .bind(node_id)
  .fetch_one(&mut *conn)
  .await?;
  if tied > 0 {
    return Err(Fault::Conflict(format!(
      "Node {node_id} has {tied} memories tied to it; untie them or merge it into another node."
    )));
  }
  Ok(())
}

/// The `always` node is neither rewritten, merged nor closed.
pub(crate) fn not_always(row: &MemoryRow) -> Held<()> {
  if row.node && row.key.as_deref() == Some(ALWAYS_KEY) {
    return Err(Fault::Conflict(format!(
      "Node {} is the one for every turn; it stays as it is.",
      row.id
    )));
  }
  Ok(())
}

impl Store {
  pub(crate) fn embedding_model(&self) -> Option<&str> {
    self.vectors.config.as_ref().map(|config| config.model.as_str())
  }

  /// A node written with its words and phrasings, published as any row written.
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn create_node(
    &self,
    conn: &mut PgConnection,
    brain: &Brain,
    kind: &str,
    text: &str,
    phrasings: &[String],
    embedded: &Embedded,
    actor: &str,
    key: Option<&str>,
    at: i64,
  ) -> Held<i64> {
    node_text("text", text)?;
    for phrasing in phrasings {
      node_text("phrasings", phrasing)?;
    }
    self.place_node(conn, brain, kind, text, phrasings, embedded, actor, key, at).await
  }

  /// A node written as it stands, its words held to no length.
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn place_node(
    &self,
    conn: &mut PgConnection,
    brain: &Brain,
    kind: &str,
    text: &str,
    phrasings: &[String],
    embedded: &Embedded,
    actor: &str,
    key: Option<&str>,
    at: i64,
  ) -> Held<i64> {
    let id = insert_row(
      &mut *conn,
      NewRow {
        brain_id: brain.id,
        key,
        kind,
        text,
        status: "active",
        valid_from: at,
        importance: DEFAULT_IMPORTANCE,
        actor_name: actor,
        created_at: at,
        marks: Marks::injected(brain.kind, None),
        node: true,
        ..Default::default()
      },
    )
    .await?;
    let words: Vec<&str> = std::iter::once(text).chain(phrasings.iter().map(String::as_str)).collect();
    say(&mut *conn, id, &words, embedded, self.embedding_model()).await?;
    let memory = self.member_of(&mut *conn, brain.id, id).await?;
    publish(&mut *conn, "memory.written", Some(&event_scope(brain.id)), &memory).await?;
    Ok(id)
  }

  /// The `always` node of a brain, made where none stands.
  pub(crate) async fn always_node(&self, conn: &mut PgConnection, brain: &Brain, at: i64) -> Held<i64> {
    if let Some(row) = keyed_row(&mut *conn, brain.id, ALWAYS_KEY, false).await? {
      return Ok(row.id);
    }
    let embedded = Embedded::new();
    self
      .create_node(conn, brain, SITUATION, ALWAYS_TEXT, &[], &embedded, NODE_ACTOR, Some(ALWAYS_KEY), at)
      .await
  }

  /// The words embedded as a node's are, before a write begins; none where no model answers.
  pub(crate) async fn embed_words(&self, words: Vec<String>) -> Embedded {
    let Some(config) = &self.vectors.config else {
      return Embedded::new();
    };
    if words.is_empty() || self.vectors.unknown_model().is_some() {
      return Embedded::new();
    }
    let patience = std::time::Duration::from_millis(config.query_timeout_ms);
    match self.vectors.embed_within(&words, patience).await {
      Ok(vectors) => words.into_iter().zip(vectors).collect(),
      Err(_) => Embedded::new(),
    }
  }

  /// The node a writer's words name: one that says them, those near them, or none.
  pub(crate) async fn resolve(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    kind: &str,
    want: &NodeWant,
    embedded: &Embedded,
  ) -> Held<Resolved> {
    if let Some(id) = want.id {
      if want.text.is_some() || !want.phrasings.is_empty() {
        return Err(Fault::BadRequest(format!("The node named by id {id} takes no words.")));
      }
      let row = self.row_of(conn, brain_id, id, false).await?;
      if !row.node || row.kind != kind || !row.status()?.is_live() {
        return Err(Fault::BadRequest(format!("Memory {id} is no live {kind} node.")));
      }
      return Ok(Resolved::Stands(id));
    }
    let Some(text) = &want.text else {
      return Err(Fault::BadRequest(format!("A {kind} node is named by its id or its text.")));
    };
    node_text("text", text)?;
    let words: Vec<&str> = std::iter::once(text.as_str())
      .chain(want.phrasings.iter().map(String::as_str))
      .collect();
    if let Some(id) = standing_node(conn, brain_id, kind, &words).await? {
      return Ok(Resolved::Stands(id));
    }
    if want.new {
      return Ok(Resolved::New);
    }
    let said = said(conn, brain_id, kind, self.embedding_model().unwrap_or("")).await?;
    let units: Vec<Vec<f32>> =
      words.iter().filter_map(|w| embedded.get(*w)).filter_map(|v| unit(v)).collect();
    let units: Vec<&[f32]> = units.iter().map(Vec::as_slice).collect();
    let near: Vec<NodeRef> = scored(&said, &words, &units)
      .into_iter()
      .filter(|(cosine, overlap, ..)| {
        *cosine >= self.rules.node_similarity || *overlap >= self.rules.duplicate_word_share
      })
      .take(OFFERED)
      .map(|(_, _, id, text)| NodeRef {
        id,
        kind: kind.to_owned(),
        text,
      })
      .collect();
    Ok(if near.is_empty() { Resolved::New } else { Resolved::Near(near) })
  }

  /// The nodes nearest a candidate memory, offered to its writer.
  pub(crate) async fn offered_nodes(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    words: &str,
    vector: Option<&[f32]>,
  ) -> Held<Vec<NodeRef>> {
    let mut all = Vec::new();
    for kind in [SITUATION, MATTER] {
      let said = said(conn, brain_id, kind, self.embedding_model().unwrap_or("")).await?;
      let vectors: Vec<&[f32]> = vector.into_iter().collect();
      all.extend(scored(&said, &[words], &vectors).into_iter().map(|one| (one, kind)));
    }
    all.retain(|((cosine, overlap, ..), _)| *cosine > 0.0 || *overlap > 0.0);
    all.sort_by(|((a, b, ..), _), ((c, d, ..), _)| {
      c.max(*d).partial_cmp(&a.max(*b)).unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(
      all
        .into_iter()
        .take(OFFERED)
        .map(|((_, _, id, text), kind)| NodeRef {
          id,
          kind: kind.to_owned(),
          text,
        })
        .collect(),
    )
  }

  /// A node added by a person or a writer who names it outright; refused where one says its words already.
  pub async fn node_add(&self, brain_id: i64, body: &NewNode) -> Held<Memory> {
    given("actorName", &body.actor_name)?;
    node_kind(&body.kind)?;
    node_text("text", &body.text)?;
    let words: Vec<String> =
      std::iter::once(body.text.clone()).chain(body.phrasings.iter().cloned()).collect();
    let embedded = self.embed_words(words.clone()).await;
    let mut tx = self.begin().await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    heads_only(&brain, body.standing, "node")?;
    hold_brain(&mut tx, brain_id).await?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if let Some(id) = standing_node(&mut tx, brain_id, &body.kind, &words).await? {
      return Err(Fault::Conflict(format!("Node {id} says that already.")));
    }
    let id = self
      .create_node(
        &mut tx,
        &brain,
        &body.kind,
        &body.text,
        &body.phrasings,
        &embedded,
        &body.actor_name,
        None,
        now(),
      )
      .await?;
    let memory = self.member_of(&mut tx, brain_id, id).await?;
    self.commit(tx).await?;
    Ok(memory)
  }

  /// A live node of a brain, the one for every turn aside where it is to be changed.
  async fn node_of(&self, conn: &mut PgConnection, brain_id: i64, node_id: i64) -> Held<MemoryRow> {
    let row = self.row_of(conn, brain_id, node_id, true).await?;
    if !row.node {
      return Err(Fault::NotFound(format!("Brain {brain_id} has no node {node_id}.")));
    }
    if !row.status()?.is_live() {
      return Err(Fault::Conflict(format!("Node {node_id} no longer stands.")));
    }
    Ok(row)
  }

  /// The ways a node is said.
  pub async fn phrasings(&self, brain_id: i64, node_id: i64) -> Held<Vec<String>> {
    let mut conn = self.connection().await?;
    let row = self.row_of(&mut conn, brain_id, node_id, false).await?;
    if !row.node {
      return Err(Fault::NotFound(format!("Brain {brain_id} has no node {node_id}.")));
    }
    phrasings_of(&mut conn, node_id).await
  }

  pub async fn phrasing_add(&self, brain_id: i64, node_id: i64, body: &Phrasing) -> Held<Vec<String>> {
    node_text("text", &body.text)?;
    let mut tx = self.begin().await?;
    self.phrased(&mut tx, brain_id, node_id, body.standing).await?;
    say(&mut tx, node_id, &[&body.text], &Embedded::new(), None).await?;
    let phrasings = phrasings_of(&mut tx, node_id).await?;
    self.commit(tx).await?;
    Ok(phrasings)
  }

  /// A way of saying a node taken off it; its own words stay one.
  pub async fn phrasing_remove(
    &self,
    brain_id: i64,
    node_id: i64,
    query: &PhrasingQuery,
  ) -> Held<Vec<String>> {
    let mut tx = self.begin().await?;
    let row = self.phrased(&mut tx, brain_id, node_id, query.standing).await?;
    if row.text == query.text {
      return Err(Fault::Conflict(format!(
        "That is node {node_id}'s own words; write a version of the node to change them."
      )));
    }
    let done = sqlx::query("DELETE FROM node_phrasings WHERE node_id = $1 AND text = $2")
      .bind(node_id)
      .bind(&query.text)
      .execute(&mut *tx)
      .await?;
    if done.rows_affected() == 0 {
      return Err(Fault::NotFound(format!("Node {node_id} has no such phrasing.")));
    }
    let phrasings = phrasings_of(&mut tx, node_id).await?;
    self.commit(tx).await?;
    Ok(phrasings)
  }

  async fn phrased(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    node_id: i64,
    standing: Option<Standing>,
  ) -> Held<MemoryRow> {
    let brain = brain_of(conn, brain_id).await?;
    heads_only(&brain, standing, "node's phrasing")?;
    let row = self.node_of(conn, brain_id, node_id).await?;
    not_always(&row)?;
    super::held::fixed(&row, "a phrasing")?;
    Ok(row)
  }

  /// The memory whose ties are to change, refused where it is a node, held or fixed.
  async fn tied(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    memory_id: i64,
    standing: Option<Standing>,
  ) -> Held<()> {
    hold_brain(conn, brain_id).await?;
    let brain = brain_of(conn, brain_id).await?;
    let row = self.row_of(conn, brain_id, memory_id, true).await?;
    let about = about_row(conn, &row).await?;
    heads_only(&brain, judged(standing, &[&about]), "link")?;
    super::held::held(&row, "a link")?;
    super::held::fixed(&row, "a link")?;
    if row.node {
      return Err(Fault::Conflict(format!("Memory {memory_id} is a node; nodes are not tied to nodes.")));
    }
    if !row.status()?.is_live() {
      return Err(Fault::Conflict(format!("Memory {memory_id} no longer stands.")));
    }
    Ok(())
  }

  /// A memory tied to a node of its brain.
  pub async fn node_link(&self, brain_id: i64, memory_id: i64, body: &NodeLinking) -> Held<Memory> {
    let mut tx = self.begin().await?;
    self.tied(&mut tx, brain_id, memory_id, body.standing).await?;
    self.node_of(&mut tx, brain_id, body.node_id).await?;
    let done = sqlx::query(
      "INSERT INTO memory_links (memory_id, node_id, relation) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(memory_id)
    .bind(body.node_id)
    .bind(body.relation.name())
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
      return Err(Fault::Conflict(format!(
        "Memory {memory_id} is tied to node {} so already.",
        body.node_id
      )));
    }
    self.marked(tx, brain_id, memory_id).await
  }

  pub async fn node_unlink(
    &self,
    brain_id: i64,
    memory_id: i64,
    node_id: i64,
    query: &UnlinkQuery,
  ) -> Held<Memory> {
    let mut tx = self.begin().await?;
    self.tied(&mut tx, brain_id, memory_id, query.standing).await?;
    let done =
      sqlx::query("DELETE FROM memory_links WHERE memory_id = $1 AND node_id = $2 AND relation = $3")
        .bind(memory_id)
        .bind(node_id)
        .bind(query.relation.name())
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
      return Err(Fault::NotFound(format!("Memory {memory_id} is not tied to node {node_id} so.")));
    }
    self.marked(tx, brain_id, memory_id).await
  }

  async fn marked(
    &self,
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    brain_id: i64,
    memory_id: i64,
  ) -> Held<Memory> {
    let memory = self.member_of(&mut tx, brain_id, memory_id).await?;
    publish(&mut tx, "memory.marked", Some(&event_scope(brain_id)), &memory).await?;
    self.commit(tx).await?;
    Ok(memory)
  }
}

/// The node types and relations a learning's named categories replace on the memory it strengthens.
pub(crate) fn categories(named: &[(&str, Relation, bool)]) -> Vec<String> {
  named
    .iter()
    .filter(|(.., given)| *given)
    .map(|(kind, relation, _)| format!("{kind}:{}", relation.name()))
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect()
}
