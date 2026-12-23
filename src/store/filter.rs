//! The conditions and the order of a memory list (docs/design.md, 「Memories」), which a tally reads too.

use bmo_brain_client::{MemoriesQuery, MemoryStatus};
use sqlx::types::Json;
use sqlx::{Postgres, QueryBuilder};

use super::{Fault, Held, holding, listed, shared};

/// The rows that held at the moment `$AT` stands for, whatever their status now: their span covers it, or,
/// with no end to their span, nothing closed them before it; a retracted row never held.
pub(crate) const HELD_AT: &str = "(status <> 'retracted' AND valid_from <= $AT AND CASE WHEN valid_to IS NULL \
  THEN superseded_at IS NULL OR $AT < superseded_at ELSE $AT < valid_to END)";

/// The filters a memory list and a tally share, read from the query and checked.
#[derive(Clone)]
pub(crate) struct Filter {
  kinds: Vec<String>,
  statuses: Vec<MemoryStatus>,
  excluded: Vec<String>,
  layer_id: Option<i64>,
  unfiled: bool,
  subject_id: Option<i64>,
  key: Option<String>,
  lineage_id: Option<i64>,
  ids: Option<Vec<i64>>,
  superseded_by: Option<Vec<i64>>,
  held: Option<bool>,
  label: Option<String>,
  pub(super) words: Option<String>,
  situation: Option<String>,
  /// The nodes alone where true; no node otherwise.
  node: bool,
  node_id: Option<i64>,
  /// The rows some node ends alone, where true.
  ends: bool,
  as_of: Option<i64>,
  /// The room's key of a shared reading, empty where it is in none; none for a brain's own reading.
  pub(super) sharing: Option<String>,
}

/// The ids a comma-separated list names, or why one does not read.
fn ids_listed(field: &str, value: Option<&str>) -> Held<Option<Vec<i64>>> {
  value
    .map(|value| {
      listed(Some(value))
        .iter()
        .map(|id| {
          id.parse()
            .map_err(|_| Fault::BadRequest(format!("{field} names {id:?}, which is no id.")))
        })
        .collect()
    })
    .transpose()
}

impl Filter {
  /// Whether the list is an explicit read: by key, subject, type or words.
  pub(crate) fn is_explicit(&self) -> bool {
    self.key.is_some()
      || self.subject_id.is_some()
      || !self.kinds.is_empty()
      || self.words.is_some()
      || self.situation.is_some()
  }

  /// The filters a memory list's query names.
  pub(crate) fn of(query: &MemoriesQuery) -> Held<Self> {
    let statuses = listed(query.status.as_deref())
      .iter()
      .map(|name| {
        MemoryStatus::named(name)
          .ok_or_else(|| Fault::BadRequest(format!("status names {name:?}, which is no status.")))
      })
      .collect::<Held<Vec<_>>>()?;
    Ok(Self {
      kinds: listed(query.kind.as_deref()),
      statuses,
      excluded: listed(query.exclude_types.as_deref()),
      layer_id: query.layer_id,
      unfiled: query.unfiled.unwrap_or(false),
      subject_id: query.subject_id,
      key: query.key.clone(),
      lineage_id: query.lineage_id,
      ids: ids_listed("ids", query.ids.as_deref())?,
      superseded_by: ids_listed("supersededBy", query.superseded_by.as_deref())?,
      held: query.held,
      label: query.label.clone(),
      words: query.q.clone(),
      situation: query.situation.clone(),
      node: query.node.unwrap_or(false),
      node_id: query.node_id,
      ends: query.ends.unwrap_or(false),
      as_of: query.as_of,
      sharing: None,
    })
  }

  /// The conditions pushed onto a query over `memories` already narrowed to one brain.
  pub(crate) fn push(&self, sql: &mut QueryBuilder<'_, Postgres>) {
    sql.push(if self.node { " AND node" } else { " AND NOT node" });
    if let Some(node) = self.node_id {
      sql
        .push(" AND id IN (SELECT memory_id FROM memory_links WHERE node_id = ")
        .push_bind(node)
        .push(")");
    }
    if self.ends {
      sql.push(" AND id IN (SELECT memory_id FROM memory_links WHERE relation = 'ends')");
    }
    if !self.kinds.is_empty() {
      sql.push(" AND type = ANY(").push_bind(self.kinds.clone()).push(")");
    }
    if !self.statuses.is_empty() {
      let names: Vec<&str> = self.statuses.iter().map(|status| status.name()).collect();
      sql.push(" AND status = ANY(").push_bind(names).push(")");
    }
    if !self.excluded.is_empty() {
      sql.push(" AND NOT (type = ANY(").push_bind(self.excluded.clone()).push("))");
    }
    if let Some(layer) = self.layer_id {
      sql.push(" AND layer_id = ").push_bind(layer);
    }
    if self.unfiled {
      sql.push(" AND layer_id IS NULL");
    }
    if let Some(subject) = self.subject_id {
      sql
        .push(" AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = ")
        .push_bind(subject)
        .push(")");
    }
    if let Some(key) = &self.key {
      sql.push(" AND key = ").push_bind(key.clone());
    }
    if let Some(lineage) = self.lineage_id {
      sql.push(" AND lineage_id = ").push_bind(lineage);
    }
    if let Some(ids) = &self.ids {
      sql.push(" AND id = ANY(").push_bind(ids.clone()).push(")");
    }
    if let Some(ids) = &self.superseded_by {
      sql.push(" AND superseded_by = ANY(").push_bind(ids.clone()).push(")");
    }
    // The rows a holder left, or the brain's own, or both where the query does not say.
    if let Some(held) = self.held {
      sql.push(if held { " AND held_by IS NOT NULL" } else { " AND held_by IS NULL" });
    }
    if let Some(label) = &self.label {
      match label.split_once('=') {
        Some((key, value)) => {
          sql.push(" AND labels @> ").push_bind(Json(serde_json::json!({ key: value })))
        }
        None => sql.push(" AND labels ? ").push_bind(label.clone()),
      };
    }
    if let Some(words) = &self.words {
      sql.push(" AND text ILIKE ").push_bind(holding(words));
    }
    if let Some(words) = &self.situation {
      sql.push(" AND (recall_condition ILIKE ").push_bind(holding(words));
      // A node's words may come from a row that is not shared, so a shared reading goes by the row's own.
      if self.sharing.is_none() {
        sql
          .push(
            " OR id IN (SELECT l.memory_id FROM memory_links l JOIN memories n ON n.id = l.node_id \
             JOIN node_phrasings p ON p.node_id = n.id WHERE l.relation = 'calls' AND n.type = 'situation' \
             AND n.status = 'active' AND p.text ILIKE ",
          )
          .push_bind(holding(words))
          .push(")");
      }
      sql.push(")");
    }
    if let Some(at) = self.as_of {
      sql.push(" AND ").push(HELD_AT.replace("$AT", &at.to_string()));
    }
    if let Some(room) = &self.sharing {
      sql.push(" AND ").push(shared::head()).push_bind(room.clone()).push(shared::TAIL);
    }
  }
}

/// The column a memory list is ordered by and whether it runs descending, as `order` names it.
pub(crate) fn order(asked: Option<&str>) -> Held<(&'static str, bool)> {
  let asked = asked.map(str::trim).unwrap_or("id");
  let (name, descending) = match asked.strip_prefix('-') {
    Some(name) => (name, true),
    None => (asked, false),
  };
  let column = match name {
    "id" => "id",
    "position" => "position",
    "validFrom" => "valid_from",
    "importance" => "importance",
    "useCount" => "hits",
    // A row never confirmed stands before every confirmed one.
    "lastConfirmedAt" => "COALESCE(last_confirmed_at, 0)",
    _ => {
      return Err(Fault::BadRequest(format!(
        "order is {asked:?}; it is id, position, validFrom, importance, useCount or lastConfirmedAt, descending with a leading -."
      )));
    }
  };
  Ok((column, descending))
}

/// The page's walk pushed onto a query of one brain's memories: the order the list stands in, the field then id,
/// from past the row last seen.
pub(crate) fn push_page(
  sql: &mut QueryBuilder<'_, Postgres>,
  brain_id: i64,
  (field, descending): (&'static str, bool),
  after: Option<i64>,
) {
  let (beyond, direction) = if descending { ("<", "DESC") } else { (">", "") };
  if let Some(after) = after {
    if field == "id" {
      sql.push(format!(" AND id {beyond} ")).push_bind(after);
    } else {
      sql
        .push(format!(
          " AND ({field}, id) {beyond} (SELECT {field}, id FROM memories WHERE brain_id = "
        ))
        .push_bind(brain_id)
        .push(" AND id = ")
        .push_bind(after)
        .push(")");
    }
  }
  if field == "id" {
    sql.push(format!(" ORDER BY id {direction}"));
  } else {
    sql.push(format!(" ORDER BY {field} {direction}, id {direction}"));
  }
}
