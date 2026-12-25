//! The brain file (docs/design.md, 「Export and injection」): a brain, or the layers named, written as a
//! SQLite database in the brain's own shape, and such a file read into a brain as new versions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use bmo_brain_client::{Brain, Injected, Labels, MemoryStatus, NearSource, Relation, Schedule, SubjectKey};
use rusqlite::{Connection, params};
use sqlx::PgConnection;

use super::brains::{brain_of, event_scope};
use super::conflicts::{ORDER_TYPES, Said, held_saying, held_wordings, reopen_as, said, said_by};
use super::nodes::{
  ALWAYS_KEY, Embedded, Link, SITUATION, hold_brain, inherit, link, links_by_row, node_kind, node_text,
  say, standing_node,
};
use super::orgs::{About, Marks, PERSON, person_rule};
use super::rows::{NewRow, insert_row, keyed_row, link_subjects};
use super::schedules::{leans_back, moves, name_anew, refresh_schedule};
use super::subjects::subject_found_or_made;
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::{Fault, Held, Store, now, publish};

/// The version of the file's shape, written in every file and checked on every read; a file of shape 2 to 8
/// holds a memory's conditions in words, read into ties to situation nodes, a file of shape 1 or 2 holds a storage strength, which is not
/// read, a file of shape 1 to 3 holds no org memory's marks, a file of shape 4 no `shared` mark, a file of
/// shape 1 to 5 no `fixed` flag, its rows read unfixed, a file of shape 1 to 6 no node, its rows read as
/// no node and tied to none, a file of shape 1 to 7 no schedule, a row it supersedes keeping its own, and a file
/// of shape 1 to 9 neither a row's reason nor who held it back.
pub const SHAPE: i64 = 10;

/// The shapes holding a memory's conditions in words.
const CONDITION_SHAPES: std::ops::RangeInclusive<i64> = 2..=8;

/// The first shape holding a row's reason and who held it back.
const HOLD_SHAPE: i64 = 10;

/// The first shape holding the schedules of memories.
const SCHEDULE_SHAPE: i64 = 8;

/// The first shape holding nodes, their phrasings and the links to them.
const NODE_SHAPE: i64 = 7;

/// The first shape holding an org memory's marks.
const MARKED_SHAPE: i64 = 4;

/// The first shape holding the `shared` mark.
const SHARED_SHAPE: i64 = 5;

/// The first shape holding the `fixed` flag.
const FIXED_SHAPE: i64 = 6;

/// The oldest shape this brain still reads.
const OLDEST_SHAPE: i64 = 1;

const FILE_TABLES: &str = "
CREATE TABLE brain_file (shape INTEGER NOT NULL, exported_at INTEGER NOT NULL, name TEXT NOT NULL);
CREATE TABLE subjects (id INTEGER PRIMARY KEY, type TEXT NOT NULL, key TEXT NOT NULL, description TEXT NOT NULL);
CREATE TABLE layers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL, position INTEGER NOT NULL);
CREATE TABLE memories (id INTEGER PRIMARY KEY, key TEXT, type TEXT NOT NULL, text TEXT NOT NULL, layer_id INTEGER, \
  position INTEGER NOT NULL, status TEXT NOT NULL, lineage_id INTEGER NOT NULL, superseded_by INTEGER, \
  valid_from INTEGER NOT NULL, valid_to INTEGER, importance INTEGER NOT NULL, hits INTEGER NOT NULL, \
  last_hit_at INTEGER, last_confirmed_at INTEGER, actor_name TEXT NOT NULL, \
  labels TEXT NOT NULL, created_at INTEGER NOT NULL, \
  locked INTEGER NOT NULL, internal_only INTEGER NOT NULL, shared INTEGER NOT NULL, fixed INTEGER NOT NULL, \
  node INTEGER NOT NULL, schedule TEXT, reason TEXT, pending_by TEXT);
CREATE TABLE memory_links (memory_id INTEGER NOT NULL, node_id INTEGER NOT NULL, relation TEXT NOT NULL, moved INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (memory_id, node_id, relation));
CREATE TABLE node_phrasings (node_id INTEGER NOT NULL, text TEXT NOT NULL, PRIMARY KEY (node_id, text));
CREATE TABLE memory_subjects (memory_id INTEGER NOT NULL, subject_id INTEGER NOT NULL, PRIMARY KEY (memory_id, subject_id));
";

fn failed(why: impl std::fmt::Display) -> Fault {
  Fault::Failed(format!("The brain file: {why}."))
}

/// A path of this process's own under the temporary directory.
fn scratch(what: &str) -> std::path::PathBuf {
  static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
  let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
  std::env::temp_dir().join(format!("bmo-brain-{what}-{}-{n}.sqlite", std::process::id()))
}

/// What a file reads as: its subjects, its layers and its live memories.
struct FileRead {
  subjects: Vec<(i64, String, String, String)>,
  layers: Vec<(i64, String, String, i64)>,
  memories: Vec<FileMemory>,
  /// Whether the file's shape holds nodes, so that its links are the whole of a memory's.
  tied: bool,
  /// Whether the file's shape holds schedules, so that a row's is the whole of a memory's.
  scheduled: bool,
}

/// A memory as the file holds it.
struct FileMemory {
  id: i64,
  key: Option<String>,
  kind: String,
  text: String,
  layer_id: Option<i64>,
  position: i64,
  status: String,
  valid_from: i64,
  importance: i64,
  actor_name: String,
  labels: Labels,
  /// What an older file says calls the row to mind and what ends it, in words.
  conditions: [(Relation, Option<String>); 2],
  /// The marks, where the file's shape holds them.
  marks: Option<Marks>,
  fixed: bool,
  subject_ids: Vec<i64>,
  node: bool,
  reason: Option<String>,
  pending_by: Option<String>,
  /// The file's node ids it is tied to, each with its relation.
  links: Vec<(i64, String, bool)>,
  /// The ways it is said, where it is a node.
  phrasings: Vec<String>,
  schedule: Option<Schedule>,
}

/// What an export writes: the brain's name, its subjects, layers, memories and their links.
struct Exported {
  name: String,
  subjects: Vec<(i64, String, String, String)>,
  layers: Vec<(i64, String, String, i64)>,
  memories: Vec<MemoryRow>,
  links: Vec<(i64, i64)>,
  node_links: Vec<(i64, i64, String, bool)>,
  phrasings: Vec<(i64, String)>,
}

/// The rows written as a SQLite database at the path, answered as its bytes.
fn write_file(path: &Path, held: &Exported) -> Held<Vec<u8>> {
  let Exported {
    name,
    subjects,
    layers,
    memories,
    links,
    node_links,
    phrasings,
  } = held;
  let file = Connection::open(path).map_err(failed)?;
  file.execute_batch(FILE_TABLES).map_err(failed)?;
  file
    .execute(
      "INSERT INTO brain_file (shape, exported_at, name) VALUES (?1, ?2, ?3)",
      params![SHAPE, now(), name],
    )
    .map_err(failed)?;
  for (id, kind, key, description) in subjects {
    file
      .execute(
        "INSERT INTO subjects (id, type, key, description) VALUES (?1, ?2, ?3, ?4)",
        params![id, kind, key, description],
      )
      .map_err(failed)?;
  }
  for (id, name, description, position) in layers {
    file
      .execute(
        "INSERT INTO layers (id, name, description, position) VALUES (?1, ?2, ?3, ?4)",
        params![id, name, description, position],
      )
      .map_err(failed)?;
  }
  for row in memories {
    let labels = serde_json::to_string(&row.labels.0).map_err(failed)?;
    let schedule = row.schedule.as_ref().map(|schedule| serde_json::to_string(&schedule.0));
    let schedule = schedule.transpose().map_err(failed)?;
    file
      .execute(
        "INSERT INTO memories (id, key, type, text, layer_id, position, status, lineage_id, superseded_by, \
         valid_from, valid_to, importance, hits, last_hit_at, last_confirmed_at, actor_name, labels, \
         created_at, locked, internal_only, shared, fixed, node, schedule, reason, pending_by) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, \
         ?21, ?22, ?23, ?24, ?25, ?26)",
        params![
          row.id,
          row.key,
          row.kind,
          row.text,
          row.layer_id,
          row.position,
          row.status,
          row.lineage_id,
          row.superseded_by,
          row.valid_from,
          row.valid_to,
          i64::from(row.importance),
          row.hits,
          row.last_hit_at,
          row.last_confirmed_at,
          row.actor_name,
          labels,
          row.created_at,
          row.locked,
          row.internal_only,
          row.shared,
          row.fixed,
          row.node,
          schedule,
          row.reason,
          row.pending_by
        ],
      )
      .map_err(failed)?;
  }
  for (memory, subject) in links {
    file
      .execute(
        "INSERT INTO memory_subjects (memory_id, subject_id) VALUES (?1, ?2)",
        params![memory, subject],
      )
      .map_err(failed)?;
  }
  for (memory, node, relation, moved) in node_links {
    file
      .execute(
        "INSERT INTO memory_links (memory_id, node_id, relation, moved) VALUES (?1, ?2, ?3, ?4)",
        params![memory, node, relation, moved],
      )
      .map_err(failed)?;
  }
  for (node, text) in phrasings {
    file
      .execute("INSERT INTO node_phrasings (node_id, text) VALUES (?1, ?2)", params![node, text])
      .map_err(failed)?;
  }
  file.close().map_err(|(_, why)| failed(why))?;
  let bytes = std::fs::read(path).map_err(failed)?;
  let _ = std::fs::remove_file(path);
  Ok(bytes)
}

/// The file at the path, read in its own shape.
fn read_file(path: &Path) -> Held<FileRead> {
  let file = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    .map_err(|why| Fault::BadRequest(format!("The body is no brain file: {why}.")))?;
  let shape: i64 = file
    .query_row("SELECT shape FROM brain_file", [], |row| row.get(0))
    .map_err(|why| Fault::BadRequest(format!("The body is no brain file: {why}.")))?;
  if !(OLDEST_SHAPE..=SHAPE).contains(&shape) {
    return Err(Fault::BadRequest(format!(
      "The brain file is of shape {shape}; this brain reads shapes {OLDEST_SHAPE} to {SHAPE}."
    )));
  }
  let subjects = file
    .prepare("SELECT id, type, key, description FROM subjects ORDER BY id")
    .and_then(|mut s| {
      s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<Vec<_>, _>>()
    })
    .map_err(failed)?;
  let layers = file
    .prepare("SELECT id, name, description, position FROM layers ORDER BY position, id")
    .and_then(|mut s| {
      s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<Vec<_>, _>>()
    })
    .map_err(failed)?;
  let mut links: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
  file
    .prepare("SELECT memory_id, subject_id FROM memory_subjects ORDER BY 1, 2")
    .and_then(|mut s| {
      for pair in s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
        let (memory, subject) = pair?;
        links.entry(memory).or_default().push(subject);
      }
      Ok(())
    })
    .map_err(failed)?;
  let conditions = if CONDITION_SHAPES.contains(&shape) {
    "recall_condition, release_condition"
  } else {
    "NULL, NULL"
  };
  let marks = match shape {
    _ if shape >= SHARED_SHAPE => "locked, internal_only, shared",
    _ if shape >= MARKED_SHAPE => "locked, internal_only, NULL",
    _ => "NULL, NULL, NULL",
  };
  let fixed = if shape >= FIXED_SHAPE { "fixed" } else { "0" };
  let node = if shape >= NODE_SHAPE { "node" } else { "0" };
  let schedule = if shape >= SCHEDULE_SHAPE { "schedule" } else { "NULL" };
  let hold = if shape >= HOLD_SHAPE { "reason, pending_by" } else { "NULL, NULL" };
  let mut ties: BTreeMap<i64, Vec<(i64, String, bool)>> = BTreeMap::new();
  let mut phrasings: BTreeMap<i64, Vec<String>> = BTreeMap::new();
  if shape >= NODE_SHAPE {
    file
      .prepare("SELECT memory_id, node_id, relation, moved FROM memory_links ORDER BY 1, 2, 3")
      .and_then(|mut s| {
        for tie in s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))? {
          let (memory, node, relation, moved) = tie?;
          ties.entry(memory).or_default().push((node, relation, moved));
        }
        Ok(())
      })
      .map_err(failed)?;
    file
      .prepare("SELECT node_id, text FROM node_phrasings ORDER BY 1, 2")
      .and_then(|mut s| {
        for said in s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))? {
          let (node, text) = said?;
          phrasings.entry(node).or_default().push(text);
        }
        Ok(())
      })
      .map_err(failed)?;
  }
  let memories = file
    .prepare(&format!(
      "SELECT id, key, type, text, layer_id, position, status, valid_from, importance, actor_name, labels, \
       {conditions}, {marks}, {fixed}, {node}, {schedule}, {hold} FROM memories WHERE status IN ('active', 'pending') ORDER BY id"
    ))
    .and_then(|mut s| {
      s.query_map([], |r| {
        let labels: String = r.get(10)?;
        Ok(FileMemory {
          id: r.get(0)?,
          key: r.get(1)?,
          kind: r.get(2)?,
          text: r.get(3)?,
          layer_id: r.get(4)?,
          position: r.get(5)?,
          status: r.get(6)?,
          valid_from: r.get(7)?,
          importance: r.get(8)?,
          actor_name: r.get(9)?,
          labels: serde_json::from_str(&labels).unwrap_or_default(),
          conditions: [(Relation::Calls, r.get(11)?), (Relation::Ends, r.get(12)?)],
          marks: match (r.get::<_, Option<bool>>(13)?, r.get::<_, Option<bool>>(14)?) {
            (Some(locked), Some(internal_only)) => Some(Marks {
              locked,
              internal_only,
              shared: r.get::<_, Option<bool>>(15)?.unwrap_or(false),
            }),
            _ => None,
          },
          fixed: r.get(16)?,
          subject_ids: vec![],
          node: r.get(17)?,
          schedule: r
            .get::<_, Option<String>>(18)?
            .map(|schedule| serde_json::from_str(&schedule))
            .transpose()
            .map_err(|why| {
              rusqlite::Error::FromSqlConversionFailure(18, rusqlite::types::Type::Text, Box::new(why))
            })?,
          reason: r.get(19)?,
          pending_by: r.get(20)?,
          links: vec![],
          phrasings: vec![],
        })
      })?
      .collect::<Result<Vec<_>, _>>()
    })
    .map_err(failed)?
    .into_iter()
    .map(|mut memory| {
      memory.subject_ids = links.remove(&memory.id).unwrap_or_default();
      memory.links = ties.remove(&memory.id).unwrap_or_default();
      memory.phrasings = phrasings.remove(&memory.id).unwrap_or_default();
      memory
    })
    .collect();
  Ok(FileRead {
    subjects,
    layers,
    memories,
    tied: shape >= NODE_SHAPE,
    scheduled: shape >= SCHEDULE_SHAPE,
  })
}

/// The file's subjects found or made in the brain: the brain's id for each of the file's, and the file's ids of
/// the people among them.
async fn inject_subjects(
  conn: &mut PgConnection,
  brain_id: i64,
  subjects: Vec<(i64, String, String, String)>,
  at: i64,
  injected: &mut Injected,
) -> Held<(BTreeMap<i64, i64>, Vec<i64>)> {
  let mut subject_map: BTreeMap<i64, i64> = BTreeMap::new();
  let mut people: Vec<i64> = vec![];
  for (file_id, kind, key, description) in subjects {
    if kind == PERSON {
      people.push(file_id);
    }
    let named = SubjectKey { kind, key };
    let (new, subject) = subject_found_or_made(&mut *conn, brain_id, &named, "", at).await?;
    if new {
      injected.subjects_added += 1;
      if !description.is_empty() {
        sqlx::query("UPDATE subjects SET description = $2 WHERE id = $1")
          .bind(subject.id)
          .bind(&description)
          .execute(&mut *conn)
          .await?;
      }
    }
    subject_map.insert(file_id, subject.id);
  }
  Ok((subject_map, people))
}

/// The file's layers found by name or added: the brain's id for each of the file's.
async fn inject_layers(
  conn: &mut PgConnection,
  brain_id: i64,
  layers: Vec<(i64, String, String, i64)>,
  at: i64,
  injected: &mut Injected,
) -> Held<BTreeMap<i64, i64>> {
  let mut layer_map: BTreeMap<i64, i64> = BTreeMap::new();
  for (file_id, name, description, position) in layers {
    let standing: Option<i64> =
      sqlx::query_scalar("SELECT id FROM layers WHERE brain_id = $1 AND name = $2")
        .bind(brain_id)
        .bind(&name)
        .fetch_optional(&mut *conn)
        .await?;
    let id = match standing {
      Some(id) => id,
      None => {
        injected.layers_added += 1;
        sqlx::query_scalar(
          "INSERT INTO layers (brain_id, name, description, position, created_at) VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(brain_id)
        .bind(&name)
        .bind(&description)
        .bind(position)
        .bind(at)
        .fetch_one(&mut *conn)
        .await?
      }
    };
    layer_map.insert(file_id, id);
  }
  Ok(layer_map)
}

/// Where the file's ids stand in the brain read into, and which of its subjects are people.
struct FileIds {
  subjects: BTreeMap<i64, i64>,
  layers: BTreeMap<i64, i64>,
  people: Vec<i64>,
  /// The brain's node for each of the file's.
  nodes: BTreeMap<i64, i64>,
  /// Whether the file's links are the whole of a memory's.
  tied: bool,
  /// Whether the file's schedules are.
  scheduled: bool,
  /// The ways each of the file's situations is said, by its id there, the one of every turn aside.
  situations: BTreeMap<i64, Vec<String>>,
  /// What the file's orders say, by their keys: what a held back order of such a key says once the file is in.
  orders: BTreeMap<String, Said>,
}

/// What a memory of the file says, about the brain's subjects. `situations` are the ways each situation of the file
/// is said, by its id there.
fn says(
  memory: &FileMemory,
  subjects: &BTreeMap<i64, i64>,
  situations: &BTreeMap<i64, Vec<String>>,
) -> Said {
  let about = memory.subject_ids.iter().filter_map(|id| subjects.get(id).copied());
  let tied = memory
    .links
    .iter()
    .filter(|(_, relation, moved)| relation == Relation::Calls.name() && !moved)
    .filter_map(|(node, ..)| situations.get(node))
    .flatten()
    .map(String::as_str);
  let conditions = memory
    .conditions
    .iter()
    .filter(|(relation, _)| *relation == Relation::Calls)
    .filter_map(|(_, words)| words.as_deref());
  said(&memory.kind, &memory.text, tied, conditions, about)
}

/// The file's nodes found by their words or made in the brain, and their phrasings added: the brain's id for
/// each of the file's.
async fn inject_nodes(
  store: &Store,
  conn: &mut PgConnection,
  brain: &Brain,
  nodes: &[FileMemory],
  at: i64,
) -> Held<BTreeMap<i64, i64>> {
  let mut map = BTreeMap::new();
  if nodes.is_empty() {
    return Ok(map);
  }
  hold_brain(conn, brain.id).await?;
  for node in nodes {
    node_kind(&node.kind)?;
    for text in &node.phrasings {
      node_text("phrasings", text)?;
    }
    let words: Vec<&str> = std::iter::once(node.text.as_str())
      .chain(node.phrasings.iter().map(String::as_str))
      .collect();
    let id = if node.key.as_deref() == Some(ALWAYS_KEY) {
      store.always_node(conn, brain, at).await?
    } else {
      match standing_node(conn, brain.id, &node.kind, &words).await? {
        Some(id) => id,
        None => {
          let none = Embedded::new();
          store
            .create_node(conn, brain, &node.kind, &node.text, &[], &none, &node.actor_name, None, at)
            .await?
        }
      }
    };
    let said: Vec<&str> = node.phrasings.iter().map(String::as_str).collect();
    say(conn, id, &said, &Embedded::new(), None).await?;
    map.insert(node.id, id);
  }
  Ok(map)
}

/// The row of the brain that stands for a memory of the file.
struct StandsFor {
  row: Option<i64>,
  /// Whether a live promise near the memory may follow another row here: the memory was passed over and no live
  /// row of its key says the same, its row waits for approval, or a rule of its own is near such a one.
  elsewhere: bool,
}

/// One live memory of the file applied: it supersedes the live row of its key where it differs from it, and is
/// added where no row holds its key. Passed over are a pending row of a live row's key, a row that would be held
/// back and is of no order's type, and a row that would stand, not held back itself, in words an order the brain
/// holds back says or said, `held`, unless the row of its key says the same already. Answered is the row that
/// stands for it; for one passed over, the live row of its key where that says the same, else the held back order
/// that says the same once the file is in, else none. `elsewhere` are the rows that stand for the memories its
/// rules are near and that stand `elsewhere`, none for one the brain has no row for. A live row the file's memory
/// is written over keeps its own schedule where those would move its promise, or where a rule of the file's would
/// lean back on the memory itself: the file holds no circle, so a row of the brain closes it.
#[allow(clippy::too_many_arguments)]
async fn inject_memory(
  store: &Store,
  conn: &mut PgConnection,
  brain: &Brain,
  memory: FileMemory,
  elsewhere: &[Option<i64>],
  maps: &FileIds,
  held: &[Said],
  at: i64,
  injected: &mut Injected,
) -> Held<StandsFor> {
  let status = MemoryStatus::named(&memory.status).ok_or_else(|| {
    Fault::Failed(format!(
      "The brain file's memory {} holds no known status: {}.",
      memory.id, memory.status
    ))
  })?;
  let layer_id = memory.layer_id.and_then(|id| maps.layers.get(&id).copied());
  let subject_ids: Vec<i64> =
    memory.subject_ids.iter().filter_map(|id| maps.subjects.get(id).copied()).collect();
  let marks = Marks::injected(brain.kind, memory.marks);
  person_rule(
    brain,
    &About {
      people: memory.subject_ids.iter().copied().filter(|id| maps.people.contains(id)).collect(),
      shared: marks.shared,
    },
  )?;
  let ties: Vec<Link> = memory
    .links
    .iter()
    .filter_map(|(node, relation, moved)| {
      Some(Link {
        node: *maps.nodes.get(node)?,
        relation: if relation == Relation::Ends.name() { Relation::Ends } else { Relation::Calls },
        declared: None,
        moved: *moved,
      })
    })
    .collect();
  let holder = match &memory.key {
    Some(key) => keyed_row(conn, brain.id, key, true).await?,
    None => None,
  };
  if let Some(old) = &holder {
    super::held::held(old, "a brain file's injection")?;
    super::held::fixed(old, "a brain file's injection")?;
    if old.node {
      return Err(Fault::Conflict(format!("Memory {} is a node, which holds the key.", old.id)));
    }
  }
  // The brain's own hold on the row stands, else the file's: who held it back, and why.
  let brains = holder
    .as_ref()
    .and_then(|old| Some((old.pending_by.as_deref()?, old.reason.as_deref())));
  let files = memory.pending_by.as_deref().filter(|_| status == MemoryStatus::Pending);
  let hold = brains.or_else(|| Some((files?, memory.reason.as_deref())));
  let over_live = match &holder {
    Some(old) => old.status()? == MemoryStatus::Active,
    None => false,
  };
  let words = says(&memory, &maps.subjects, &maps.situations);
  let says_same = match &holder {
    Some(old) => said_by(conn, old.id).await?.same(&words),
    None => false,
  };
  let revives = hold.is_none() && held.iter().any(|said| said.same(&words)) && !says_same;
  let holds_no_order = hold.is_some() && !ORDER_TYPES.contains(&memory.kind.as_str());
  if (over_live && status == MemoryStatus::Pending) || holds_no_order || revives {
    injected.memories_passed_over += 1;
    let row = match holder.filter(|_| says_same) {
      Some(old) => Some(old.id),
      None => held_saying(conn, brain.id, &words, &maps.orders).await?,
    };
    return Ok(StandsFor {
      row,
      elsewhere: !says_same,
    });
  }
  let worded = condition_ties(store, conn, brain, &memory, &ties, at).await?;
  let fixed = memory.fixed && hold.is_none();
  // Answered alike whether this reading of the file added the row or an earlier one did.
  let waits = match &holder {
    Some(old) => old.status()? == MemoryStatus::Pending,
    None => status == MemoryStatus::Pending,
  };
  let stands_elsewhere = waits || !elsewhere.is_empty();
  let row = match &holder {
    Some(old) => {
      let moved = match &old.schedule {
        Some(own) => moves(conn, brain.id, &own.0, memory.schedule.as_ref(), elsewhere).await?,
        None => false,
      };
      let scheduled = maps.scheduled
        && !moved
        && match &memory.schedule {
          Some(schedule) => !leans_back(conn, brain.id, schedule, old.lineage_id).await?,
          None => true,
        };
      let mine = links_by_row(conn, &[old.id]).await?.remove(&old.id).unwrap_or_default();
      let same_ties = !maps.tied
        || mine.iter().map(|link| (link.id, link.relation.name())).collect::<BTreeSet<_>>()
          == ties.iter().map(|link| (link.node, link.relation.name())).collect::<BTreeSet<_>>();
      let holds = |tie: &Link| mine.iter().any(|link| (link.id, link.relation) == (tie.node, tie.relation));
      if same_ties
        && worded.iter().all(holds)
        && old.text == memory.text
        && old.kind == memory.kind
        && old.layer_id == layer_id
        && Marks::of(old) == marks
        && old.fixed == fixed
        && old.pending_by.as_deref() == hold.map(|(by, _)| by)
        && (!scheduled || old.schedule.as_ref().map(|schedule| &schedule.0) == memory.schedule.as_ref())
      {
        return Ok(StandsFor {
          row: Some(old.id),
          elsewhere: stands_elsewhere,
        });
      }
      let schedule = if scheduled {
        match &memory.schedule {
          Some(schedule) => Some(store.carried(conn, brain, schedule, Some(old.lineage_id), at).await?),
          None => None,
        }
      } else {
        old.schedule.as_ref().map(|schedule| schedule.0.clone())
      };
      sqlx::query("UPDATE memories SET status = 'superseded', valid_to = $2 WHERE id = $1")
        .bind(old.id)
        .bind(at)
        .execute(&mut *conn)
        .await?;
      let new_id = insert_row(
        &mut *conn,
        NewRow {
          brain_id: brain.id,
          key: old.key.as_deref(),
          kind: &memory.kind,
          text: &memory.text,
          layer_id,
          position: memory.position,
          status: old.status()?.name(),
          lineage_id: Some(old.lineage_id),
          valid_from: at,
          importance: memory.importance.clamp(1, 10) as i16,
          hits: old.hits,
          hit_times: &old.hit_times,
          last_hit_at: old.last_hit_at,
          last_confirmed_at: old.last_confirmed_at,
          actor_name: &memory.actor_name,
          labels: Some(&memory.labels),
          created_at: at,
          marks,
          fixed,
          schedule: schedule.as_ref(),
          reason: hold.and_then(|(_, reason)| reason),
          pending_by: hold.map(|(by, _)| by),
          ..Default::default()
        },
      )
      .await?;
      sqlx::query("UPDATE memories SET superseded_by = $2, superseded_at = $3 WHERE id = $1")
        .bind(old.id)
        .bind(new_id)
        .bind(at)
        .execute(&mut *conn)
        .await?;
      link_subjects(&mut *conn, new_id, &subject_ids).await?;
      reopen_as(&mut *conn, &[old.id], new_id).await?;
      if maps.tied {
        link(&mut *conn, new_id, &ties).await?;
      } else {
        inherit(&mut *conn, &[old.id], new_id, &[]).await?;
      }
      link(&mut *conn, new_id, &worded).await?;
      refresh_schedule(conn, brain.id, old.lineage_id, at).await?;
      injected.memories_superseded += 1;
      new_id
    }
    None => {
      let schedule = match &memory.schedule {
        Some(schedule) => Some(store.carried(conn, brain, schedule, None, at).await?),
        None => None,
      };
      let id = insert_row(
        &mut *conn,
        NewRow {
          brain_id: brain.id,
          key: memory.key.as_deref(),
          kind: &memory.kind,
          text: &memory.text,
          layer_id,
          position: memory.position,
          status: status.name(),
          valid_from: memory.valid_from,
          importance: memory.importance.clamp(1, 10) as i16,
          actor_name: &memory.actor_name,
          labels: Some(&memory.labels),
          created_at: at,
          marks,
          fixed,
          schedule: schedule.as_ref(),
          reason: memory.reason.as_deref(),
          pending_by: hold.map(|(by, _)| by),
          ..Default::default()
        },
      )
      .await?;
      link_subjects(&mut *conn, id, &subject_ids).await?;
      link(&mut *conn, id, &ties).await?;
      link(&mut *conn, id, &worded).await?;
      if schedule.is_some() {
        refresh_schedule(conn, brain.id, id, at).await?;
      }
      injected.memories_added += 1;
      id
    }
  };
  Ok(StandsFor {
    row: Some(row),
    elsewhere: stands_elsewhere,
  })
}

/// The ties an older file's conditions ask for beyond the row's own: a condition no tie of its relation
/// stands for becomes a situation node, and a rule whose recall condition no node says stands before every turn.
async fn condition_ties(
  store: &Store,
  conn: &mut PgConnection,
  brain: &Brain,
  memory: &FileMemory,
  ties: &[Link],
  at: i64,
) -> Held<Vec<Link>> {
  let mut worded = Vec::new();
  let instruction = matches!(memory.kind.as_str(), "rule" | SITUATION);
  for (relation, words) in &memory.conditions {
    let Some(words) = words.as_deref().filter(|words| !words.trim().is_empty()) else {
      continue;
    };
    let tied: Vec<i64> = ties.iter().filter(|tie| tie.relation == *relation).map(|tie| tie.node).collect();
    let said: bool = sqlx::query_scalar(
      "SELECT EXISTS (SELECT 1 FROM memories WHERE id = ANY($1) AND lower(text) = lower($2))",
    )
    .bind(&tied)
    .bind(words)
    .fetch_one(&mut *conn)
    .await?;
    if said {
      continue;
    }
    let every_turn = memory.kind == "rule" && *relation == Relation::Calls;
    if tied.is_empty() {
      hold_brain(conn, brain.id).await?;
      let node = match standing_node(conn, brain.id, SITUATION, &[words]).await? {
        Some(node) => node,
        None => {
          let none = Embedded::new();
          store
            .place_node(conn, brain, SITUATION, words, &[], &none, &memory.actor_name, None, at)
            .await?
        }
      };
      worded.push(Link {
        node,
        relation: *relation,
        declared: None,
        moved: !instruction,
      });
    }
    if every_turn {
      let node = store.always_node(conn, brain, at).await?;
      worded.push(Link {
        node,
        relation: *relation,
        declared: None,
        moved: false,
      });
    }
  }
  Ok(worded)
}

/// The memories a `near` rule of the file's row names, by the file's ids.
fn leans(memory: &FileMemory) -> impl Iterator<Item = i64> {
  let rules = memory.schedule.iter().flat_map(|schedule| &schedule.rules);
  rules.filter_map(|rule| match rule.near.as_ref()?.of {
    NearSource::Memory(id) => Some(id),
    NearSource::Anchor { .. } => None,
  })
}

/// The file's memories applied, each after those its promise stands near, whose numbers in the brain it then
/// names. A rule near a memory no row of the brain stands for is left out of a new row, and a schedule left empty
/// with it.
#[allow(clippy::too_many_arguments)]
async fn inject_memories(
  store: &Store,
  conn: &mut PgConnection,
  brain: &Brain,
  mut waiting: Vec<FileMemory>,
  maps: &FileIds,
  held: &[Said],
  at: i64,
  injected: &mut Injected,
) -> Held<()> {
  let mut written: BTreeMap<i64, StandsFor> = BTreeMap::new();
  while !waiting.is_empty() {
    let (ready, later): (Vec<FileMemory>, Vec<FileMemory>) = waiting
      .into_iter()
      .partition(|memory| leans(memory).all(|id| written.contains_key(&id)));
    if ready.is_empty() {
      return Err(Fault::BadRequest(
        "The brain file holds a promise near a memory it does not hold, or a circle of them.".to_owned(),
      ));
    }

    for mut memory in ready {
      let mut elsewhere = vec![];
      if let Some(schedule) = &mut memory.schedule {
        schedule.rules.retain_mut(|rule| match rule.near.as_mut().map(|near| &mut near.of) {
          Some(NearSource::Memory(id)) => {
            let stands = &written[id];
            if stands.elsewhere || stands.row.is_none() {
              elsewhere.push(stands.row);
            }
            stands.row.map(|row| *id = row).is_some()
          }
          _ => true,
        });
      }
      memory
        .schedule
        .take_if(|schedule| schedule.rules.is_empty() && schedule.also.is_empty());
      let file_id = memory.id;
      let stands = inject_memory(store, conn, brain, memory, &elsewhere, maps, held, at, injected).await?;
      written.insert(file_id, stands);
    }
    waiting = later;
  }
  Ok(())
}

impl Store {
  /// The brain, or the layers named, as a brain file's bytes.
  pub async fn export(&self, brain_id: i64, layers: &[String]) -> Held<Vec<u8>> {
    let held = self.file_rows(brain_id, layers).await?;
    let path = scratch("export");
    let written = tokio::task::spawn_blocking({
      let path = path.clone();
      move || write_file(&path, &held)
    })
    .await
    .map_err(failed)?;
    let _ = std::fs::remove_file(&path);
    written
  }

  /// The rows a file of the brain, or of the layers named, carries.
  async fn file_rows(&self, brain_id: i64, layers: &[String]) -> Held<Exported> {
    let mut conn = self.connection().await?;
    let brain = brain_of(&mut conn, brain_id).await?;
    let layer_rows: Vec<(i64, String, String, i64)> = if layers.is_empty() {
      sqlx::query_as(
        "SELECT id, name, description, position FROM layers WHERE brain_id = $1 ORDER BY position, id",
      )
      .bind(brain_id)
      .fetch_all(&mut *conn)
      .await?
    } else {
      let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
        "SELECT id, name, description, position FROM layers WHERE brain_id = $1 AND name = ANY($2) ORDER BY position, id",
      )
      .bind(brain_id)
      .bind(layers)
      .fetch_all(&mut *conn)
      .await?;
      for name in layers {
        if !rows.iter().any(|(_, standing, _, _)| standing == name) {
          return Err(Fault::NotFound(format!("Brain {brain_id} has no layer {name:?}.")));
        }
      }
      rows
    };
    // What a holder left never travels in a file: it comes back from its declaration, in every agent's brain at
    // once (docs/design.md, 「What a holder leaves」).
    let memories: Vec<MemoryRow> = if layers.is_empty() {
      sqlx::query_as(&format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND held_by IS NULL ORDER BY id"
      ))
      .bind(brain_id)
      .fetch_all(&mut *conn)
      .await?
    } else {
      let ids: Vec<i64> = layer_rows.iter().map(|(id, ..)| *id).collect();
      sqlx::query_as(&format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND layer_id = ANY($2) \
         AND held_by IS NULL AND status IN ('active', 'pending') ORDER BY id"
      ))
      .bind(brain_id)
      .bind(&ids)
      .fetch_all(&mut *conn)
      .await?
    };
    let mut memories = memories;
    let mut memory_ids: Vec<i64> = memories.iter().map(|row| row.id).collect();
    // A node stands in no layer: the ones the layers' memories are tied to travel with them.
    if !layers.is_empty() {
      let tied: Vec<MemoryRow> = sqlx::query_as(&format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND node AND status IN ('active', 'pending') \
         AND NOT (id = ANY($2)) AND id IN (SELECT node_id FROM memory_links WHERE memory_id = ANY($2)) ORDER BY id"
      ))
      .bind(brain_id)
      .bind(&memory_ids)
      .fetch_all(&mut *conn)
      .await?;
      memory_ids.extend(tied.iter().map(|row| row.id));
      memories.extend(tied);
    }
    let node_links: Vec<(i64, i64, String, bool)> = sqlx::query_as(
      "SELECT memory_id, node_id, relation, moved FROM memory_links WHERE memory_id = ANY($1) AND node_id = ANY($1) \
       ORDER BY 1, 2, 3",
    )
    .bind(&memory_ids)
    .fetch_all(&mut *conn)
    .await?;
    let phrasings: Vec<(i64, String)> =
      sqlx::query_as("SELECT node_id, text FROM node_phrasings WHERE node_id = ANY($1) ORDER BY 1, 2")
        .bind(&memory_ids)
        .fetch_all(&mut *conn)
        .await?;
    let links: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT memory_id, subject_id FROM memory_subjects WHERE memory_id = ANY($1) ORDER BY 1, 2",
    )
    .bind(&memory_ids)
    .fetch_all(&mut *conn)
    .await?;
    let subjects: Vec<(i64, String, String, String)> = if layers.is_empty() {
      sqlx::query_as("SELECT id, type, key, description FROM subjects WHERE brain_id = $1 ORDER BY id")
        .bind(brain_id)
        .fetch_all(&mut *conn)
        .await?
    } else {
      let ids: Vec<i64> = links.iter().map(|(_, subject)| *subject).collect();
      sqlx::query_as("SELECT id, type, key, description FROM subjects WHERE id = ANY($1) ORDER BY id")
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await?
    };
    // An import applies the live rows alone.
    let live = memories
      .iter()
      .filter(|row| MemoryStatus::named(&row.status).is_some_and(MemoryStatus::is_live));
    let held: BTreeSet<i64> = live.map(|row| row.id).collect();
    for row in &mut memories {
      if let Some(schedule) = &mut row.schedule {
        name_anew(&mut conn, brain_id, &mut schedule.0).await?;
        // A turn near a memory no import brings, a closed one or another layer's, cannot be carried.
        schedule.0.rules.retain(|rule| match rule.near.as_ref().map(|near| &near.of) {
          Some(NearSource::Memory(id)) => held.contains(id),
          _ => true,
        });
      }
      row
        .schedule
        .take_if(|schedule| schedule.0.rules.is_empty() && schedule.0.also.is_empty());
    }
    Ok(Exported {
      name: brain.name,
      subjects,
      layers: layer_rows,
      memories,
      links,
      node_links,
      phrasings,
    })
  }

  /// A brain file read into a brain: layers and subjects reused by name and by type and key, a keyed row
  /// superseding the live row of its key, every other live row added; nothing overwritten, and no order the brain
  /// holds back revived.
  pub async fn inject(&self, brain_id: i64, bytes: Vec<u8>) -> Held<Injected> {
    if bytes.is_empty() {
      return Err(Fault::BadRequest("The body holds no brain file.".to_owned()));
    }
    let path = scratch("inject");
    std::fs::write(&path, &bytes).map_err(failed)?;
    let read = tokio::task::spawn_blocking({
      let path = path.clone();
      move || read_file(&path)
    })
    .await
    .map_err(failed)?;
    let _ = std::fs::remove_file(&path);
    self.apply_file(brain_id, read?).await
  }

  /// What a file holds written into the brain in one transaction.
  async fn apply_file(&self, brain_id: i64, read: FileRead) -> Held<Injected> {
    let FileRead {
      subjects,
      layers,
      memories,
      tied,
      scheduled,
    } = read;
    for memory in &memories {
      if let Some(key) = &memory.key {
        super::key("key", key)?;
      }
      if memory.kind == super::sheets::SHEET {
        return Err(Fault::BadRequest(format!(
          "The brain file holds the live sheet {}; a person's sheet is rendered from their facts.",
          memory.id
        )));
      }
    }

    let at = now();
    let mut tx = self.begin().await?;
    hold_brain(&mut tx, brain_id).await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    let mut injected = Injected {
      subjects_added: 0,
      layers_added: 0,
      memories_added: 0,
      memories_superseded: 0,
      memories_passed_over: 0,
    };
    let (subject_map, people) = inject_subjects(&mut tx, brain_id, subjects, at, &mut injected).await?;
    let (nodes, memories): (Vec<FileMemory>, Vec<FileMemory>) =
      memories.into_iter().partition(|memory| memory.node);
    let situations = nodes
      .iter()
      .filter(|node| node.kind == SITUATION && node.key.as_deref() != Some(ALWAYS_KEY))
      .map(|node| (node.id, node.phrasings.clone()))
      .collect();
    let orders = memories
      .iter()
      .filter(|memory| ORDER_TYPES.contains(&memory.kind.as_str()))
      .filter_map(|memory| Some((memory.key.clone()?, says(memory, &subject_map, &situations))))
      .collect();
    let ids = FileIds {
      situations,
      orders,
      nodes: inject_nodes(self, &mut tx, &brain, &nodes, at).await?,
      tied,
      scheduled,
      subjects: subject_map,
      layers: inject_layers(&mut tx, brain_id, layers, at, &mut injected).await?,
      people,
    };
    let held = held_wordings(&mut tx, brain_id).await?;
    inject_memories(self, &mut tx, &brain, memories, &ids, &held, at, &mut injected).await?;
    publish(&mut tx, "brain.injected", Some(&event_scope(brain_id)), &injected).await?;
    self.commit(tx).await?;
    Ok(injected)
  }
}
