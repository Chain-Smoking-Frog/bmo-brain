//! A brain's memories counted by group (docs/boundary-api.md, 「Memories」): how many stand in each status,
//! type, layer or subject under the memory list's filters, how important and how used they are on average,
//! and when one was used last.

use std::collections::BTreeMap;

use bmo_brain_client::{MemoriesQuery, TalliesQuery, Tally, TallyBy};
use sqlx::{FromRow, Postgres, QueryBuilder};

use super::brains::brain_of;
use super::filter::Filter;
use super::{Held, Store, listed};

#[derive(FromRow)]
struct Counted {
  grouped: Option<String>,
  importance: i16,
  hits: i64,
  last_hit_at: Option<i64>,
  valid_from: i64,
}

/// What a group gathers as its rows are read.
#[derive(Default)]
struct Sums {
  count: i64,
  importance: f64,
  uses: f64,
  last_used_at: Option<i64>,
  latest_valid_from: i64,
}

impl Store {
  /// The groups of a brain's memories under the filters the query names, the largest first.
  pub async fn tallies(&self, brain_id: i64, query: &TalliesQuery) -> Held<Vec<Tally>> {
    let filter = Filter::of(&MemoriesQuery {
      kind: query.kind.clone(),
      status: query.status.clone(),
      exclude_types: query.exclude_types.clone(),
      layer_id: query.layer_id,
      unfiled: query.unfiled,
      subject_id: query.subject_id,
      node: query.node,
      node_id: query.node_id,
      key: query.key.clone(),
      lineage_id: query.lineage_id,
      ids: query.ids.clone(),
      superseded_by: query.superseded_by.clone(),
      label: query.label.clone(),
      q: query.q.clone(),
      ..MemoriesQuery::default()
    })?;
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let (grouped, joined) = match query.by {
      TallyBy::Status => ("m.status", ""),
      TallyBy::Type => ("m.type", ""),
      TallyBy::Layer => ("m.layer_id::text", ""),
      TallyBy::Subject => ("ms.subject_id::text", " LEFT JOIN memory_subjects ms ON ms.memory_id = m.id"),
    };
    let asked = listed(query.groups.as_deref());
    let mut sql = QueryBuilder::<Postgres>::new(format!(
      "SELECT {grouped} AS grouped, m.importance, m.hits, m.last_hit_at, m.valid_from \
       FROM (SELECT * FROM memories WHERE brain_id = "
    ));
    sql.push_bind(brain_id);
    filter.push(&mut sql);
    // A caller that names the groups it is standing on asks for those alone: the brain narrows the rows to them
    // before counting, rather than counting every group of the brain and handing the rest back to be dropped.
    if !asked.is_empty() {
      match query.by {
        TallyBy::Status => sql.push(" AND status = ANY(").push_bind(asked).push(")"),
        TallyBy::Type => sql.push(" AND type = ANY(").push_bind(asked).push(")"),
        TallyBy::Layer => sql.push(" AND layer_id::text = ANY(").push_bind(asked).push(")"),
        TallyBy::Subject => sql
          .push(" AND id IN (SELECT memory_id FROM memory_subjects WHERE subject_id::text = ANY(")
          .push_bind(asked)
          .push("))"),
      };
    }
    sql.push(format!(") m{joined}"));
    let rows: Vec<Counted> = sql.build_query_as().fetch_all(&mut *conn).await?;
    let mut groups: BTreeMap<Option<String>, Sums> = BTreeMap::new();
    for row in rows {
      let sums = groups.entry(row.grouped).or_default();
      sums.count += 1;
      sums.importance += f64::from(row.importance);
      sums.uses += row.hits as f64;
      sums.last_used_at = sums.last_used_at.max(row.last_hit_at);
      sums.latest_valid_from = sums.latest_valid_from.max(row.valid_from);
    }
    let mut tallies: Vec<Tally> = groups
      .into_iter()
      .map(|(group, sums)| {
        let count = sums.count as f64;
        Tally {
          group,
          count: sums.count,
          importance: sums.importance / count,
          use_count: sums.uses / count,
          last_used_at: sums.last_used_at,
          latest_valid_from: sums.latest_valid_from,
        }
      })
      .collect();
    tallies.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.group.cmp(&b.group)));
    Ok(tallies)
  }
}
