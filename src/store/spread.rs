//! Recall's personalized PageRank (docs/design.md, 「Recall」) over the bipartite graph of the live memories
//! and their subjects, by local push (Andersen, Chung and Lang 2006): from the turn's seeds, across the
//! subjects rows share, to rows the turn's words and subjects never name.

use std::collections::BTreeMap;

use super::Store;
use super::reading::{Offering, Reading};

/// A node of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Node {
  Memory(i64),
  Subject(i64),
}

/// Where a walk restarts and which memories it may stand on.
pub(crate) struct Walk<'a> {
  /// The seeds and their weights, of any scale.
  pub seeds: BTreeMap<Node, f64>,
  pub offering: Offering<'a>,
}

impl Store {
  /// The PageRank of each memory the walk reaches, personalized to the seeds.
  ///
  /// The seed weights, scaled to sum to one, are the first residuals. Each round pushes every node whose
  /// residual is at least the rules' epsilon times its degree: the node keeps the restart share of it and its
  /// neighbours divide the rest. A node under that bar is not expanded, so the rows of a subject very many
  /// rows share are never listed for what each would take of it. What is left unpushed gives its node the
  /// restart share too, the least the walk gives it.
  pub(crate) fn pagerank(&self, reading: &Reading, walk: Walk<'_>) -> BTreeMap<i64, f64> {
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
      // A round's residuals are all taken before any is handed on, the memories by id and then the subjects.
      let links: Vec<(Node, Vec<Node>)> = residual
        .iter()
        .filter(|(_, left)| **left >= epsilon)
        .filter_map(|(node, left)| {
          let most = (left / epsilon) as usize;
          let neighbours = match node {
            Node::Memory(id) => {
              reading.subjects_of(*id, most)?.iter().copied().map(Node::Subject).collect()
            }
            Node::Subject(id) => {
              reading.rows_about(*id, walk.offering, most)?.into_iter().map(Node::Memory).collect()
            }
          };
          Some((*node, neighbours))
        })
        .collect();
      if links.is_empty() {
        break;
      }
      let pushed: Vec<(f64, Vec<Node>)> = links
        .into_iter()
        .map(|(node, neighbours)| {
          let left = residual.remove(&node).unwrap_or(0.0);
          *rank.entry(node).or_default() += restart * left;
          (left, neighbours)
        })
        .collect();
      for (left, neighbours) in pushed {
        let share = (1.0 - restart) * left / neighbours.len() as f64;
        for node in neighbours {
          *residual.entry(node).or_default() += share;
        }
      }
    }
    for (node, left) in residual {
      *rank.entry(node).or_default() += restart * left;
    }
    rank
      .into_iter()
      .filter_map(|(node, rank)| match node {
        Node::Memory(id) if rank > 0.0 => Some((id, rank)),
        _ => None,
      })
      .collect()
  }
}
