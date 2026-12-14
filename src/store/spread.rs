//! Recall's personalized PageRank (docs/design.md, 「Recall」) over the bipartite graph of the live memories
//! and their subjects, by local push (Andersen, Chung and Lang 2006): from the turn's seeds, across the
//! subjects rows share, to rows the turn's words and subjects never name.

use std::collections::BTreeMap;

use sqlx::PgConnection;

use super::{Held, Store};

/// A node of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Node {
  Memory(i64),
  Subject(i64),
}

/// Where a walk restarts and which memories it may stand on.
pub(crate) struct Walk {
  /// The seeds and their weights, of any scale.
  pub seeds: BTreeMap<Node, f64>,
  /// The types never walked to.
  pub unsearched: Vec<String>,
  /// The moment the asking session opened, where it names one: no row written later is walked to.
  pub opened_at: Option<i64>,
}

impl Store {
  /// The PageRank of each memory the walk reaches, personalized to the seeds.
  ///
  /// The seed weights, scaled to sum to one, are the first residuals. Each round pushes every node whose
  /// residual is at least the rules' epsilon times its degree: the node keeps the restart share of it and its
  /// neighbours divide the rest. A node under that bar is not expanded, so the rows of a subject very many
  /// rows share are never read for what each would take of it. What is left unpushed gives its node the
  /// restart share too, the least the walk gives it.
  pub(crate) async fn pagerank(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    walk: Walk,
  ) -> Held<BTreeMap<i64, f64>> {
    let (restart, epsilon) = (self.rules.ppr_restart, self.rules.ppr_epsilon);
    let total: f64 = walk.seeds.values().filter(|weight| **weight > 0.0).sum();
    let mut residual: BTreeMap<Node, f64> = walk
      .seeds
      .into_iter()
      .filter(|(_, weight)| *weight > 0.0)
      .map(|(node, weight)| (node, weight / total))
      .collect();
    let mut rank: BTreeMap<Node, f64> = BTreeMap::new();
    loop {
      // Each node asked with the most links it may have and still be pushed.
      let (mut memories, mut memory_most) = (Vec::new(), Vec::new());
      let (mut subjects, mut subject_most) = (Vec::new(), Vec::new());
      for (node, left) in residual.iter().filter(|(_, left)| **left >= epsilon) {
        let most = (left / epsilon) as i64;
        match node {
          Node::Memory(id) => {
            memories.push(*id);
            memory_most.push(most);
          }
          Node::Subject(id) => {
            subjects.push(*id);
            subject_most.push(most);
          }
        }
      }
      if memories.is_empty() && subjects.is_empty() {
        break;
      }
      let links: Vec<(bool, i64, Vec<i64>)> = sqlx::query_as(
        "SELECT FALSE, ms.memory_id, array_agg(ms.subject_id ORDER BY ms.subject_id) \
         FROM UNNEST($1::bigint[], $2::bigint[]) AS asked (id, most) \
         JOIN memory_subjects ms ON ms.memory_id = asked.id \
         GROUP BY ms.memory_id, asked.most HAVING COUNT(*) <= asked.most \
         UNION ALL \
         SELECT TRUE, ms.subject_id, array_agg(ms.memory_id ORDER BY ms.memory_id) \
         FROM UNNEST($3::bigint[], $4::bigint[]) AS asked (id, most) \
         JOIN memory_subjects ms ON ms.subject_id = asked.id JOIN memories m ON m.id = ms.memory_id \
         WHERE m.brain_id = $5 AND m.status = 'active' AND NOT (m.type = ANY($6)) \
         AND ($7::bigint IS NULL OR m.created_at <= $7) \
         GROUP BY ms.subject_id, asked.most HAVING COUNT(*) <= asked.most",
      )
      .bind(&memories)
      .bind(&memory_most)
      .bind(&subjects)
      .bind(&subject_most)
      .bind(brain_id)
      .bind(&walk.unsearched)
      .bind(walk.opened_at)
      .fetch_all(&mut *conn)
      .await?;
      if links.is_empty() {
        break;
      }
      // A round's residuals are all taken before any is handed on.
      let pushed: Vec<(bool, f64, Vec<i64>)> = links
        .into_iter()
        .map(|(subject, id, neighbours)| {
          let node = if subject { Node::Subject(id) } else { Node::Memory(id) };
          let left = residual.remove(&node).unwrap_or(0.0);
          *rank.entry(node).or_default() += restart * left;
          (subject, left, neighbours)
        })
        .collect();
      for (subject, left, neighbours) in pushed {
        let share = (1.0 - restart) * left / neighbours.len() as f64;
        for id in neighbours {
          let node = if subject { Node::Memory(id) } else { Node::Subject(id) };
          *residual.entry(node).or_default() += share;
        }
      }
    }
    for (node, left) in residual {
      *rank.entry(node).or_default() += restart * left;
    }
    Ok(
      rank
        .into_iter()
        .filter_map(|(node, rank)| match node {
          Node::Memory(id) if rank > 0.0 => Some((id, rank)),
          _ => None,
        })
        .collect(),
    )
  }
}
