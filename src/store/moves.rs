//! Standing memories moved onto nodes (docs/design.md, 「Moving memories onto nodes」): the rows a proposal is made
//! from, a proposal applied with what each row was kept in `node_moves`, and a run undone from it.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use bmo_brain_client::{Brain, BrainKind, MemoryMerge, Relation, SubjectKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};

use super::brains::{brain_of, event_scope};
use super::nodes::{ALWAYS_KEY, Link, NODE_ACTOR, hold_brain, link, standing_node, unlinked};
use super::rows::{link_subjects, subject_ids_of};
use super::schedules::{hand_on_schedule, refresh_schedule};
use super::subjects::{subject_found_or_made, subject_id};
use super::vectors::{dot, unit};
use super::versions::MemoryRow;
use super::{Fault, Held, Store, now, publish, rows_of};

const EMBEDDED_AT_ONCE: usize = 32;
const EMBEDDING_PATIENCE: Duration = Duration::from_secs(60);

/// The writer a move's new rows name.
const MOVER: &str = "nodes-move";

/// The types no move reads: a persona and a sheet are rendered whole, a name heads a person's sheet.
const UNMOVED: [&str; 3] = ["persona", "sheet", "name"];

/// The types a move ties but never merges: a merge keeps one row's type and condition alone.
const UNMERGED: [&str; 2] = ["rule", "situation"];

/// A node a proposal makes, named in its rows by `ref`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProposedNode {
  pub brain: i64,
  #[serde(rename = "ref")]
  pub name: String,
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  #[serde(default)]
  pub phrasings: Vec<String>,
}

/// What one memory is to be tied to. A node is a proposal's `ref`, or `#<id>` for one that stands.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProposedRow {
  pub brain: i64,
  pub memory: i64,
  /// The fingerprint of the words the memory held when it was judged.
  pub was: String,
  #[serde(default)]
  pub situations: Vec<String>,
  #[serde(default)]
  pub matters: Vec<String>,
  #[serde(default)]
  pub ends: Vec<String>,
  #[serde(default)]
  pub always: bool,
  /// The keys of the person subjects it is about besides those it has.
  #[serde(default)]
  pub people: Vec<String>,
  /// The numbers of the work items its words name.
  #[serde(default)]
  pub items: Vec<String>,
  /// The type an older situation row takes.
  #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
  pub kind: Option<String>,
}

/// Memories that say the same, merged into one holding the words of `keep`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProposedSame {
  pub brain: i64,
  pub keep: i64,
  /// Each merged memory, `keep` among them, with its fingerprint.
  pub memories: Vec<(i64, String)>,
}

/// A proposal read whole.
#[derive(Clone, Debug, Default)]
pub struct Proposal {
  pub nodes: Vec<ProposedNode>,
  pub rows: Vec<ProposedRow>,
  pub same: Vec<ProposedSame>,
}

/// The people a proposal may offer, the agent itself left out.
#[derive(Clone, Debug)]
pub struct PersonNames {
  /// Each person subject's key with a name it goes by.
  pub names: Vec<(String, String)>,
  /// An agent's brain in which nobody was taken for the agent.
  pub self_unfound: bool,
}

/// A memory as a proposal reads it.
#[derive(Clone, Debug)]
pub struct Movable {
  pub id: i64,
  pub kind: String,
  pub text: String,
  pub condition: Option<String>,
  pub ending_condition: Option<String>,
  pub held: bool,
  /// Each subject's type and key.
  pub subjects: Vec<(String, String)>,
}

impl Movable {
  pub fn was(&self) -> String {
    fingerprint(&self.text, self.condition.as_deref())
  }
}

fn fingerprint(text: &str, condition: Option<&str>) -> String {
  let mut hash = Sha256::new();
  hash.update(text.as_bytes());
  hash.update([0]);
  hash.update(condition.unwrap_or_default().as_bytes());
  hash.finalize().iter().take(12).map(|byte| format!("{byte:02x}")).collect()
}

fn row_fingerprint(row: &MemoryRow) -> String {
  fingerprint(&row.text, row.recall_condition.as_deref())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Applied {
  pub nodes: usize,
  pub tied: usize,
  pub merged: usize,
  /// Rows the proposal left as they are.
  pub left: usize,
  /// Rows changed or gone since they were judged.
  pub changed: usize,
  /// Rows this run had moved already.
  pub done: usize,
  pub failures: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Undone {
  pub unmerged: usize,
  pub untied: usize,
  pub closed: usize,
  /// What changed after the run and was left as it stands.
  pub left: usize,
}

#[derive(FromRow)]
struct Read {
  id: i64,
  #[sqlx(rename = "type")]
  kind: String,
  text: String,
  recall_condition: Option<String>,
  release_condition: Option<String>,
  held: bool,
  subject_types: Vec<String>,
  subject_keys: Vec<String>,
}

async fn moved_already(conn: &mut PgConnection, run: &str, memory: i64, step: &str) -> Held<bool> {
  Ok(
    sqlx::query_scalar(
      "SELECT EXISTS (SELECT 1 FROM node_moves WHERE run_id = $1 AND memory_id = $2 AND before->>'step' = $3)",
    )
    .bind(run)
    .bind(memory)
    .bind(step)
    .fetch_one(&mut *conn)
    .await?,
  )
}

async fn record(conn: &mut PgConnection, run: &str, memory: i64, before: Value) -> Held<()> {
  sqlx::query("INSERT INTO node_moves (run_id, memory_id, before, at) VALUES ($1, $2, $3, $4)")
    .bind(run)
    .bind(memory)
    .bind(before)
    .bind(now())
    .execute(&mut *conn)
    .await?;
  Ok(())
}

/// What is tied to a node and how it is said.
async fn node_held(conn: &mut PgConnection, node: i64) -> Held<Value> {
  Ok(
    sqlx::query_scalar(
      "SELECT jsonb_build_object( \
         'links', (SELECT COALESCE(jsonb_agg(to_jsonb(l)), '[]') FROM memory_links l WHERE l.node_id = $1), \
         'phrasings', (SELECT COALESCE(jsonb_agg(to_jsonb(p)), '[]') FROM node_phrasings p WHERE p.node_id = $1))",
    )
    .bind(node)
    .fetch_one(conn)
    .await?,
  )
}

async fn node_given_back(conn: &mut PgConnection, node: i64, held: &Value) -> Held<()> {
  for (table, part) in [("memory_links", "links"), ("node_phrasings", "phrasings")] {
    sqlx::query(&format!(
      "INSERT INTO {table} SELECT * FROM jsonb_populate_recordset(NULL::{table}, $1) \
       WHERE node_id = $2 ON CONFLICT DO NOTHING"
    ))
    .bind(&held[part])
    .bind(node)
    .execute(&mut *conn)
    .await?;
  }
  Ok(())
}

impl Store {
  /// The brains with a live memory, lowest id first.
  pub async fn movable_brains(&self) -> Held<Vec<i64>> {
    Ok(
      sqlx::query_scalar(
        "SELECT DISTINCT brain_id FROM memories WHERE status IN ('active', 'pending') AND NOT node \
         ORDER BY brain_id",
      )
      .fetch_all(&self.pool)
      .await?,
    )
  }

  /// A brain's live memories tied to no node, in an order spread over its ids, at most `limit`.
  pub async fn movable(&self, brain_id: i64, limit: Option<usize>) -> Held<Vec<Movable>> {
    let limit = limit.map(|most| i64::try_from(most).unwrap_or(i64::MAX));
    let ids: Vec<i64> = sqlx::query_scalar(
      "SELECT m.id FROM memories m WHERE m.brain_id = $1 AND m.status IN ('active', 'pending') AND NOT m.node \
       AND NOT (m.type = ANY($2)) AND NOT EXISTS (SELECT 1 FROM memory_links l WHERE l.memory_id = m.id) \
       ORDER BY md5(m.id::text) LIMIT $3",
    )
    .bind(brain_id)
    .bind(UNMOVED.map(str::to_owned).to_vec())
    .bind(limit)
    .fetch_all(&self.pool)
    .await?;
    self.movable_of(brain_id, &ids).await
  }

  /// These memories of a brain as a proposal reads them, in the order named.
  pub(crate) async fn movable_of(&self, brain_id: i64, ids: &[i64]) -> Held<Vec<Movable>> {
    let rows: Vec<Read> = sqlx::query_as(
      "SELECT m.id, m.type, m.text, m.recall_condition, m.release_condition, m.held_by IS NOT NULL AS held, \
       ARRAY(SELECT s.type FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
         WHERE ms.memory_id = m.id ORDER BY s.id) AS subject_types, \
       ARRAY(SELECT s.key FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
         WHERE ms.memory_id = m.id ORDER BY s.id) AS subject_keys \
       FROM memories m WHERE m.brain_id = $1 AND m.id = ANY($2) ORDER BY array_position($2, m.id)",
    )
    .bind(brain_id)
    .bind(ids)
    .fetch_all(&self.pool)
    .await?;
    Ok(
      rows
        .into_iter()
        .map(|row| Movable {
          id: row.id,
          kind: row.kind,
          text: row.text,
          condition: row.recall_condition,
          ending_condition: row.release_condition,
          held: row.held,
          subjects: row.subject_types.into_iter().zip(row.subject_keys).collect(),
        })
        .collect(),
    )
  }

  /// The names the people of a brain go by. The agent itself is left out under all its names: the people the
  /// `own` keys name, and in an agent's brain whoever is named as the brain or its agent key.
  pub async fn person_names(&self, brain_id: i64, own: &[String]) -> Held<PersonNames> {
    let mut conn = self.connection().await?;
    let brain = brain_of(&mut conn, brain_id).await?;
    let mut selves = HashSet::new();
    for key in own {
      let named = SubjectKey {
        kind: "person".to_owned(),
        key: key.clone(),
      };
      let id = subject_id(&mut conn, brain_id, &named)
        .await?
        .ok_or_else(|| Fault::NotFound(format!("There is no person {key} in brain {brain_id}.")))?;
      selves.insert(id);
    }
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
      "SELECT s.id, s.key, m.text FROM subjects s JOIN memory_subjects ms ON ms.subject_id = s.id \
       JOIN memories m ON m.id = ms.memory_id WHERE s.brain_id = $1 AND s.type = 'person' \
       AND m.type = 'name' AND m.status = 'active' ORDER BY s.key, m.id",
    )
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
    let agent = brain.kind == BrainKind::Agent;
    if agent {
      let folded = |words: &str| words.trim().to_lowercase();
      let called = [folded(&brain.name), folded(&brain.agent_key)];
      selves.extend(rows.iter().filter(|(_, _, name)| called.contains(&folded(name))).map(|row| row.0));
    }
    Ok(PersonNames {
      self_unfound: agent && selves.is_empty(),
      names: rows
        .into_iter()
        .filter(|(id, _, _)| !selves.contains(id))
        .map(|(_, key, name)| (key, name))
        .collect(),
    })
  }

  /// The live nodes of a brain as a proposal names them, the `always` node aside.
  pub async fn standing_nodes(&self, brain_id: i64) -> Held<Vec<ProposedNode>> {
    let rows: Vec<(i64, String, String, Vec<String>)> = sqlx::query_as(
      "SELECT m.id, m.type, m.text, ARRAY(SELECT p.text FROM node_phrasings p WHERE p.node_id = m.id \
       ORDER BY p.text) FROM memories m WHERE m.brain_id = $1 AND m.node AND m.status = 'active' \
       AND m.key IS DISTINCT FROM $2 ORDER BY m.id",
    )
    .bind(brain_id)
    .bind(ALWAYS_KEY)
    .fetch_all(&self.pool)
    .await?;
    Ok(
      rows
        .into_iter()
        .map(|(id, kind, text, phrasings)| ProposedNode {
          brain: brain_id,
          name: format!("#{id}"),
          kind,
          text,
          phrasings,
        })
        .collect(),
    )
  }

  /// The pairs of a brain's live rows that stand close in meaning or words, closest first, that a move may merge.
  pub async fn mergeable_pairs(&self, brain_id: i64) -> Held<Vec<(Movable, Movable)>> {
    let pairs = self.duplicate_pairs(brain_id).await?;
    let ids: Vec<i64> = pairs.iter().flat_map(|(a, b)| [*a, *b]).collect();
    let mut conn = self.connection().await?;
    let rows: BTreeMap<i64, (bool, Movable)> = rows_of(&mut conn, &ids)
      .await?
      .into_iter()
      .filter(|row| {
        row.status == "active" && !row.node && row.key.is_none() && row.held_by.is_none() && !row.fixed
      })
      .filter(|row| !UNMOVED.contains(&row.kind.as_str()) && !UNMERGED.contains(&row.kind.as_str()))
      .map(|row| {
        let promises = row.schedule.is_some();
        let movable = Movable {
          id: row.id,
          kind: row.kind,
          text: row.text,
          condition: row.recall_condition,
          ending_condition: row.release_condition,
          held: false,
          subjects: Vec::new(),
        };
        (row.id, (promises, movable))
      })
      .collect();
    Ok(
      pairs
        .into_iter()
        .filter_map(|(a, b)| {
          let ((first_promises, first), (second_promises, second)) = (rows.get(&a)?, rows.get(&b)?);
          // Two promises are two rows however alike they read.
          (!(*first_promises && *second_promises)).then(|| (first.clone(), second.clone()))
        })
        .collect(),
    )
  }

  /// The vectors of these words, asked a few at a time and waited for as long as a command waits; why not
  /// otherwise.
  pub async fn embed_texts(&self, words: &[String]) -> Result<Vec<Vec<f32>>, String> {
    if self.vectors.config.is_none() {
      return Ok(vec![Vec::new(); words.len()]);
    }
    let mut vectors = Vec::with_capacity(words.len());
    for chunk in words.chunks(EMBEDDED_AT_ONCE) {
      let came = self
        .vectors
        .embed_within(chunk, EMBEDDING_PATIENCE)
        .await
        .map_err(|_| "the words were not embedded".to_owned())?;
      vectors.extend(came);
    }
    Ok(vectors)
  }

  /// The cosine of each of these rows' vectors with each of these, the rows lacking one left out.
  pub fn row_likeness(&self, ids: &[i64], others: &[Vec<f32>]) -> HashMap<i64, Vec<f64>> {
    let others: Vec<Option<Vec<f32>>> = others.iter().map(|other| unit(other)).collect();
    self
      .units_of(ids)
      .into_iter()
      .map(|(id, mine)| {
        let like = others
          .iter()
          .map(|other| other.as_ref().map_or(0.0, |other| f64::from(dot(&mine, other))))
          .collect();
        (id, like)
      })
      .collect()
  }

  /// A proposal applied as one run: applied again it moves nothing more.
  pub async fn apply_moves(&self, run: &str, proposal: &Proposal) -> Held<Applied> {
    let undone: bool = sqlx::query_scalar(
      "SELECT EXISTS (SELECT 1 FROM node_moves WHERE run_id = $1 AND before->>'step' = 'undone')",
    )
    .bind(run)
    .fetch_one(&self.pool)
    .await?;
    if undone {
      return Err(Fault::Conflict(format!("Run {run} was undone; propose again.")));
    }
    let mut came = Applied::default();
    let named: HashMap<(i64, &str), &ProposedNode> =
      proposal.nodes.iter().map(|node| ((node.brain, node.name.as_str()), node)).collect();
    let mut made: HashMap<(i64, String), i64> = HashMap::new();
    let mut brains: HashMap<i64, Brain> = HashMap::new();

    for row in &proposal.rows {
      let brain = match brains.entry(row.brain) {
        Entry::Occupied(held) => held.get().clone(),
        Entry::Vacant(free) => {
          let mut conn = self.connection().await?;
          free.insert(brain_of(&mut conn, row.brain).await?).clone()
        }
      };
      let wanted = [
        (&row.situations, Relation::Calls),
        (&row.matters, Relation::Calls),
        (&row.ends, Relation::Ends),
      ];
      let mut links = Vec::new();
      for (names, relation) in wanted {
        for name in names {
          let key = (row.brain, name.clone());
          let id = match made.get(&key) {
            Some(id) => *id,
            None => match self.node_named(run, &brain, name, &named, &mut came).await {
              Ok(id) => {
                made.insert(key, id);
                id
              }
              Err(why) => {
                came.failures.push(format!("memory {}: node {name}: {why}", row.memory));
                continue;
              }
            },
          };
          links.push(Link {
            node: id,
            relation,
            declared: None,
            moved: true,
          });
        }
      }
      if let Err(why) = self.move_row(run, &brain, row, links, &mut came).await {
        came.failures.push(format!("memory {}: {why}", row.memory));
      }
    }
    for same in &proposal.same {
      if let Err(why) = self.move_same(run, same, &mut came).await {
        came.failures.push(format!("memory {}: the merge: {why}", same.keep));
      }
    }
    Ok(came)
  }

  async fn node_named(
    &self,
    run: &str,
    brain: &Brain,
    name: &str,
    named: &HashMap<(i64, &str), &ProposedNode>,
    came: &mut Applied,
  ) -> Held<i64> {
    if let Some(id) = name.strip_prefix('#').and_then(|id| id.parse::<i64>().ok()) {
      let mut conn = self.connection().await?;
      let row = self.row_of(&mut conn, brain.id, id, false).await?;
      if !row.node || !row.status()?.is_live() {
        return Err(Fault::Conflict(format!("Memory {id} is no live node.")));
      }
      return Ok(id);
    }
    let Some(node) = named.get(&(brain.id, name)) else {
      return Err(Fault::BadRequest("the proposal holds no such node".to_owned()));
    };
    let words: Vec<String> =
      std::iter::once(node.text.clone()).chain(node.phrasings.iter().cloned()).collect();
    let embedded = self.embed_words(words.clone()).await;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain.id).await?;
    if let Some(id) = standing_node(&mut tx, brain.id, &node.kind, &words).await? {
      return Ok(id);
    }
    let id = self
      .create_node(&mut tx, brain, &node.kind, &node.text, &node.phrasings, &embedded, MOVER, None, now())
      .await?;
    record(&mut tx, run, id, json!({ "step": "node" })).await?;
    self.commit(tx).await?;
    came.nodes += 1;
    Ok(id)
  }

  async fn move_row(
    &self,
    run: &str,
    brain: &Brain,
    row: &ProposedRow,
    mut links: Vec<Link>,
    came: &mut Applied,
  ) -> Held<()> {
    let mut tx = self.begin().await?;
    if moved_already(&mut tx, run, row.memory, "row").await? {
      came.done += 1;
      return Ok(());
    }
    hold_brain(&mut tx, row.brain).await?;
    let stands = self.row_of(&mut tx, row.brain, row.memory, true).await?;
    if stands.node || !stands.status()?.is_live() || row_fingerprint(&stands) != row.was {
      came.changed += 1;
      return Ok(());
    }
    if row.always {
      let at = now();
      let stood: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memories WHERE brain_id = $1 AND key = $2 AND status = 'active')",
      )
      .bind(row.brain)
      .bind(ALWAYS_KEY)
      .fetch_one(&mut *tx)
      .await?;
      let always = self.always_node(&mut tx, brain, at).await?;
      if !stood {
        record(&mut tx, run, always, json!({ "step": "node", "actor": NODE_ACTOR })).await?;
        came.nodes += 1;
      }
      links.push(Link {
        node: always,
        relation: Relation::Calls,
        declared: None,
        moved: true,
      });
    }

    let had: Vec<(i64, String)> =
      sqlx::query_as("SELECT node_id, relation FROM memory_links WHERE memory_id = $1")
        .bind(row.memory)
        .fetch_all(&mut *tx)
        .await?;
    links.retain(|one| {
      !had.iter().any(|(node, relation)| *node == one.node && relation == one.relation.name())
    });

    let subjects = subject_ids_of(&mut tx, &[row.memory]).await?;
    let mut added = Vec::new();
    let named = row
      .people
      .iter()
      .map(|key| ("person", key))
      .chain(row.items.iter().map(|key| ("item", key)));
    for (kind, key) in named {
      let subject = SubjectKey {
        kind: kind.to_owned(),
        key: key.clone(),
      };
      let (_, subject) = subject_found_or_made(&mut tx, row.brain, &subject, "", now()).await?;
      if !subjects.contains(&subject.id) && !added.contains(&subject.id) {
        added.push(subject.id);
      }
    }
    let retyped = row.kind.as_deref().filter(|kind| {
      stands.kind == "situation"
        && stands.held_by.is_none()
        && !stands.held_back()
        && ["state", "fact"].contains(kind)
    });

    if links.is_empty() && added.is_empty() && retyped.is_none() {
      came.left += 1;
      return Ok(());
    }
    let ties: Vec<Value> = links.iter().map(|one| json!([one.node, one.relation.name()])).collect();
    record(
      &mut tx,
      run,
      row.memory,
      json!({
        "step": "row",
        "type": stands.kind,
        "typeAfter": retyped,
        "recallCondition": stands.recall_condition,
        "releaseCondition": stands.release_condition,
        "links": had,
        "added": ties,
        "subjects": added,
      }),
    )
    .await?;
    link(&mut tx, row.memory, &links).await?;
    link_subjects(&mut tx, row.memory, &added).await?;
    if let Some(kind) = retyped {
      sqlx::query("UPDATE memories SET type = $2 WHERE id = $1")
        .bind(row.memory)
        .bind(kind)
        .execute(&mut *tx)
        .await?;
    }
    let memory = self.member_of(&mut tx, row.brain, row.memory).await?;
    publish(&mut tx, "memory.marked", Some(&event_scope(row.brain)), &memory).await?;
    self.commit(tx).await?;
    came.tied += 1;
    Ok(())
  }

  pub(crate) async fn move_same(&self, run: &str, same: &ProposedSame, came: &mut Applied) -> Held<()> {
    let mut tx = self.begin().await?;
    if moved_already(&mut tx, run, same.keep, "merge").await? {
      came.done += 1;
      return Ok(());
    }
    hold_brain(&mut tx, same.brain).await?;
    let mut rows = Vec::new();
    for (id, was) in &same.memories {
      let row = self.row_of(&mut tx, same.brain, *id, true).await?;
      if row.status != "active" || row.key.is_some() || row_fingerprint(&row) != *was {
        came.changed += 1;
        return Ok(());
      }
      // The fingerprint holds no type, and a proposal is a file that may name any row.
      if !row.node && UNMERGED.contains(&row.kind.as_str()) {
        return Err(Fault::BadRequest(format!("memory {id} is a {}, which is never merged", row.kind)));
      }
      rows.push(row);
    }
    let Some(keep) = rows.iter().find(|row| row.id == same.keep) else {
      return Err(Fault::BadRequest("keep is not among the merged".to_owned()));
    };
    let body = MemoryMerge {
      memory_ids: rows.iter().map(|row| row.id).collect(),
      kind: keep.kind.clone(),
      text: keep.text.clone(),
      layer_id: keep.layer_id,
      labels: Some(keep.labels.0.clone()),
      recall_condition: keep.recall_condition.clone(),
      release_condition: keep.release_condition.clone(),
      actor_name: MOVER.to_owned(),
      ..Default::default()
    };
    // A node merge moves its ties and phrasings to the new node, so each old node's are kept for the undo.
    let mut held = Vec::with_capacity(rows.len());
    for row in &rows {
      held.push(if row.node { Some(node_held(&mut tx, row.id).await?) } else { None });
    }
    let merged = self.merge_in(&mut tx, same.brain, &body, now()).await?;
    for (row, held) in rows.iter().zip(held) {
      record(
        &mut tx,
        run,
        row.id,
        json!({ "step": "merge", "merged": merged.id, "status": row.status, "validTo": row.valid_to,
          "node": held }),
      )
      .await?;
    }
    self.commit(tx).await?;
    came.merged += rows.len();
    Ok(())
  }

  /// A row as it stands once its brain and the asks that name it are held, as a merge holds them, locked after
  /// them; none where no such row is.
  async fn held_row(&self, conn: &mut PgConnection, id: i64) -> Held<Option<MemoryRow>> {
    let Some(row) = rows_of(&mut *conn, &[id]).await?.pop() else { return Ok(None) };
    hold_brain(&mut *conn, row.brain_id).await?;
    self.hold_asks(&mut *conn, row.brain_id, &[id]).await?;
    Ok(Some(self.row_of(conn, row.brain_id, id, true).await?))
  }

  /// A run undone: its merges taken back, the ties, subjects and types it wrote removed, and the nodes it made
  /// closed where nothing else is tied to them. No row is deleted.
  pub async fn undo_moves(&self, run: &str) -> Held<Undone> {
    let mut came = Undone::default();
    let moves: Vec<(i64, Value)> =
      sqlx::query_as("SELECT memory_id, before FROM node_moves WHERE run_id = $1 ORDER BY at, memory_id")
        .bind(run)
        .fetch_all(&self.pool)
        .await?;
    if moves.is_empty() {
      return Err(Fault::NotFound(format!("No move was recorded for run {run}.")));
    }
    if moves.iter().any(|(_, before)| before["step"] == "undone") {
      return Ok(came);
    }
    let of = |step: &'static str| moves.iter().filter(move |(_, before)| before["step"] == step);

    let mut merges: BTreeMap<i64, Vec<(i64, &Value)>> = BTreeMap::new();
    for (memory, before) in of("merge") {
      if let Some(merged) = before["merged"].as_i64() {
        merges.entry(merged).or_default().push((*memory, before));
      }
    }
    for (merged, olds) in merges.into_iter().rev() {
      let mut tx = self.begin().await?;
      let Some(new) = self.held_row(&mut tx, merged).await? else {
        continue;
      };
      // Already taken back by an undo that stopped midway.
      if new.status == "invalidated" {
        continue;
      }
      if new.status != "active" || new.superseded_by.is_some() {
        came.left += olds.len();
        continue;
      }
      let brain = new.brain_id;
      let taken: Vec<i64> = olds.iter().map(|(old, _)| *old).collect();
      let into: Vec<i64> = rows_of(&mut tx, &taken).await?.iter().map(|row| row.lineage_id).collect();
      self.follow_lineages(&mut tx, brain, &[new.lineage_id], &into).await?;
      let promised = rows_of(&mut tx, &taken).await?.into_iter().find(|row| row.schedule.is_some());
      if let Some(promised) = &promised {
        hand_on_schedule(&mut tx, new.lineage_id, promised.lineage_id).await?;
      }
      sqlx::query(
        "UPDATE memories SET status = 'invalidated', valid_to = $2, superseded_at = $2 WHERE id = $1",
      )
      .bind(merged)
      .bind(now())
      .execute(&mut *tx)
      .await?;
      for (old, before) in &olds {
        sqlx::query(
          "UPDATE memories SET status = $2, valid_to = $3, superseded_by = NULL, superseded_at = NULL \
           WHERE id = $1 AND superseded_by = $4",
        )
        .bind(old)
        .bind(before["status"].as_str().unwrap_or("active"))
        .bind(before["validTo"].as_i64())
        .bind(merged)
        .execute(&mut *tx)
        .await?;
        came.unmerged += 1;
      }
      if new.node {
        for (old, before) in &olds {
          node_given_back(&mut tx, *old, &before["node"]).await?;
        }
        for table in ["memory_links", "node_phrasings"] {
          sqlx::query(&format!("DELETE FROM {table} WHERE node_id = $1"))
            .bind(merged)
            .execute(&mut *tx)
            .await?;
        }
      }
      for lineage in into.iter().copied().chain([new.lineage_id]) {
        refresh_schedule(&mut tx, brain, lineage, now()).await?;
      }
      for id in std::iter::once(merged).chain(olds.iter().map(|(old, _)| *old)) {
        let memory = self.member_of(&mut tx, brain, id).await?;
        publish(&mut tx, "memory.moved", Some(&event_scope(brain)), &memory).await?;
      }
      self.commit(tx).await?;
    }

    for (memory, before) in of("row") {
      let mut tx = self.begin().await?;
      let Some(row) = self.held_row(&mut tx, *memory).await? else {
        continue;
      };
      if !row.status()?.is_live() {
        came.left += 1;
        continue;
      }
      for tie in before["added"].as_array().into_iter().flatten() {
        sqlx::query("DELETE FROM memory_links WHERE memory_id = $1 AND node_id = $2 AND relation = $3")
          .bind(memory)
          .bind(tie[0].as_i64())
          .bind(tie[1].as_str())
          .execute(&mut *tx)
          .await?;
      }
      let subjects: Vec<i64> =
        before["subjects"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
      sqlx::query("DELETE FROM memory_subjects WHERE memory_id = $1 AND subject_id = ANY($2)")
        .bind(memory)
        .bind(&subjects)
        .execute(&mut *tx)
        .await?;
      if let Some(after) = before["typeAfter"].as_str() {
        sqlx::query("UPDATE memories SET type = $3 WHERE id = $1 AND type = $2")
          .bind(memory)
          .bind(after)
          .bind(before["type"].as_str())
          .execute(&mut *tx)
          .await?;
      }
      let member = self.member_of(&mut tx, row.brain_id, *memory).await?;
      publish(&mut tx, "memory.marked", Some(&event_scope(row.brain_id)), &member).await?;
      self.commit(tx).await?;
      came.untied += 1;
    }

    for (node, _) in of("node") {
      let mut tx = self.begin().await?;
      let Some(row) = self.held_row(&mut tx, *node).await? else {
        continue;
      };
      if !row.status()?.is_live() {
        continue;
      }
      if unlinked(&mut tx, *node).await.is_err() {
        came.left += 1;
        continue;
      }
      sqlx::query(
        "UPDATE memories SET status = 'invalidated', valid_to = $2, superseded_at = $2 WHERE id = $1",
      )
      .bind(node)
      .bind(now())
      .execute(&mut *tx)
      .await?;
      let member = self.member_of(&mut tx, row.brain_id, *node).await?;
      publish(&mut tx, "memory.moved", Some(&event_scope(row.brain_id)), &member).await?;
      self.commit(tx).await?;
      came.closed += 1;
    }

    let mut tx = self.begin().await?;
    record(&mut tx, run, moves[0].0, json!({ "step": "undone" })).await?;
    self.commit(tx).await?;
    Ok(came)
  }
}
