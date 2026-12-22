//! The lines a turn is handed (docs/design.md, 「Recall」): each row's line with what it replaced, and the block
//! composed of them under the budget.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{Memory, MemoryStatus, RecallChoice, RecallPart};
use sqlx::PgConnection;

use super::ranking::{Offered, Weighed, diverse};
use super::rules::{Rules, tokens};
use super::{Held, Store};

/// A date as the block and a sheet write it.
pub(crate) fn day(ms: i64) -> String {
  chrono::DateTime::from_timestamp_millis(ms)
    .map(|at| at.format("%Y-%m-%d").to_string())
    .unwrap_or_else(|| ms.to_string())
}

/// A value a row replaced.
pub(super) struct Previous {
  text: String,
  until: i64,
  status: String,
}

/// A turn's block: its lines, the rows they are, and the tokens they cost.
pub(super) struct Block {
  pub(super) lines: Vec<String>,
  pub(super) chosen: Vec<RecallChoice>,
  pub(super) spent: i64,
}

/// The block: the core first, then what is owed to a named subject, then the rest of the searched part by Maximal
/// Marginal Relevance over their order, under what is left of the budget or its `searched_share`, whichever is
/// more, a row's relevance there being the reranker's score where it was ranked again and its activation where
/// not.
pub(super) fn compose(
  rules: &Rules,
  budget: i64,
  [core, must, standing]: [&[Weighed]; 3],
  marked: &BTreeSet<i64>,
  before: &BTreeMap<i64, Previous>,
) -> Block {
  let printed = |weighed: &Weighed| {
    let id = weighed.memory.id;
    let line = line(&weighed.memory, marked.contains(&id), before.get(&id));
    let cost = tokens(&line);
    (line, cost)
  };
  let mut lines: Vec<String> = Vec::new();
  let mut chosen: Vec<RecallChoice> = Vec::new();
  let mut spent = 0;
  let mut chosen_stems: Vec<&BTreeSet<String>> = Vec::new();
  for weighed in core {
    let (line, cost) = printed(weighed);
    if spent + cost > budget {
      continue;
    }
    spent += cost;
    lines.push(line);
    chosen.push(choice(weighed, RecallPart::Core, false, marked.contains(&weighed.memory.id), cost));
    chosen_stems.push(&weighed.stems);
  }
  for weighed in must {
    let (line, cost) = printed(weighed);
    spent += cost;
    lines.push(line);
    chosen.push(choice(weighed, RecallPart::Searched, true, marked.contains(&weighed.memory.id), cost));
    chosen_stems.push(&weighed.stems);
  }
  let mut searched: Vec<(String, i64)> = standing.iter().map(printed).collect();
  let offered: Vec<Offered<'_>> = standing
    .iter()
    .zip(&searched)
    .map(|(weighed, (_, cost))| Offered {
      relevance: weighed.rerank.or(weighed.activation),
      stems: &weighed.stems,
      cost: *cost,
    })
    .collect();
  let room = (budget - spent).max((budget as f64 * rules.searched_share) as i64);
  for place in diverse(&offered, &chosen_stems, rules.mmr_lambda, room) {
    let (weighed, (line, cost)) = (&standing[place], std::mem::take(&mut searched[place]));
    spent += cost;
    lines.push(line);
    chosen.push(choice(weighed, RecallPart::Searched, false, marked.contains(&weighed.memory.id), cost));
  }
  Block {
    lines,
    chosen,
    spent,
  }
}

/// One memory as a line of the block: its id, its type, since when it holds, its words, and what it replaced
/// lately; a marked one carries its mark and no words.
fn line(memory: &Memory, marked: bool, previous: Option<&Previous>) -> String {
  let until = memory.valid_to.map(|to| format!(" until {}", day(to))).unwrap_or_default();
  let head = format!("- [#{} {} since {}{until}]", memory.id, memory.kind, day(memory.valid_from));
  if marked {
    return format!("{head} (handed to this session already)");
  }
  let heard = if memory.kind == "rumor" { "heard: " } else { "" };
  let mut line = format!("{head} {heard}{}", memory.text.trim());
  match previous {
    Some(previous) if previous.status == MemoryStatus::Retracted.name() => {
      line.push_str(&format!(" (before, retracted: {})", previous.text.trim()));
    }
    Some(previous) => {
      line.push_str(&format!(" (before, until {}: {})", day(previous.until), previous.text.trim()));
    }
    None => {}
  }
  line
}

/// A row as the answer names it.
fn choice(weighed: &Weighed, part: RecallPart, must: bool, marked: bool, token_count: i64) -> RecallChoice {
  RecallChoice {
    memory_id: weighed.memory.id,
    kind: weighed.memory.kind.clone(),
    part,
    score: weighed.relevance,
    vector_similarity: weighed.vector,
    activation: weighed.activation,
    rerank_score: weighed.rerank,
    must,
    marked,
    token_count,
  }
}

impl Store {
  /// What each of these rows replaced lately: of the rows it superseded or retracted within the rules' window,
  /// the latest.
  pub(super) async fn previous_values(
    &self,
    conn: &mut PgConnection,
    ids: &[i64],
    at: i64,
  ) -> Held<BTreeMap<i64, Previous>> {
    if ids.is_empty() {
      return Ok(BTreeMap::new());
    }
    let window = at - self.rules.previous_value_days * 86_400_000;
    let found: Vec<(i64, String, i64, String)> = sqlx::query_as(
      "SELECT DISTINCT ON (superseded_by) superseded_by, text, valid_to, status FROM memories \
       WHERE superseded_by = ANY($1) AND valid_to >= $2 AND status IN ('superseded', 'retracted') \
       ORDER BY superseded_by, id DESC",
    )
    .bind(ids)
    .bind(window)
    .fetch_all(&mut *conn)
    .await?;
    Ok(
      found
        .into_iter()
        .map(|(by, text, until, status)| {
          (
            by,
            Previous {
              text,
              until,
              status,
            },
          )
        })
        .collect(),
    )
  }
}
