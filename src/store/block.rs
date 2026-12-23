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
  /// The places, in the rows offered, of those the budget left out: by part, then place.
  pub(super) left_out: Vec<(usize, usize)>,
}

/// The block: the core first, then what is owed to a named subject, then what an earlier ask's reading picked,
/// which takes its tokens of the searched part's budget first, then the rest of the searched part. Rows
/// that were scored go in their order under a budget of their own, the whole of it. The others go by Maximal
/// Marginal Relevance over their order, under what is left of the budget or its `searched_share`, whichever is
/// more, a row's relevance there being the reranker's score where it was ranked again and its activation where
/// not.
pub(super) fn compose(
  rules: &Rules,
  budget: i64,
  [core, must, waiting, standing]: [&[Weighed]; 4],
  marked: &BTreeSet<i64>,
  before: &BTreeMap<i64, Previous>,
  ending: &BTreeSet<i64>,
) -> Block {
  let printed = |weighed: &Weighed| {
    let id = weighed.memory.id;
    let mut line = line(&weighed.memory, marked.contains(&id), before.get(&id));
    if ending.contains(&id) {
      line.push_str(" (may have ended: check, then close it)");
    }
    let cost = tokens(&line);
    (line, cost)
  };
  let mut lines: Vec<String> = Vec::new();
  let mut chosen: Vec<RecallChoice> = Vec::new();
  let mut spent = 0;
  let mut chosen_stems: Vec<&BTreeSet<String>> = Vec::new();
  let mut left_out = Vec::new();
  for (place, weighed) in core.iter().enumerate() {
    let (line, cost) = printed(weighed);
    if spent + cost > budget {
      left_out.push((0, place));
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
  let room = (budget - spent).max((budget as f64 * rules.searched_share) as i64);
  let mut used = 0;
  for (place, weighed) in waiting.iter().enumerate() {
    let (line, cost) = printed(weighed);
    if used + cost > budget {
      left_out.push((2, place));
      continue;
    }
    used += cost;
    spent += cost;
    lines.push(line);
    let marked = marked.contains(&weighed.memory.id);
    chosen.push(RecallChoice {
      read: true,
      ..choice(weighed, RecallPart::Searched, false, marked, cost)
    });
    chosen_stems.push(&weighed.stems);
  }
  // Rows that were scored stand in their order already, under a budget the rules' rows take nothing of.
  let scored = standing.iter().any(|weighed| weighed.score.is_some());
  if scored {
    for (place, (weighed, (line, cost))) in standing.iter().zip(&mut searched).enumerate() {
      if used + *cost > budget {
        left_out.push((3, place));
        continue;
      }
      used += *cost;
      spent += *cost;
      lines.push(std::mem::take(line));
      chosen.push(choice(weighed, RecallPart::Searched, false, marked.contains(&weighed.memory.id), *cost));
    }
  }
  // Each group of the order is selected for difference apart, so none passes a group before it.
  let mut start = 0;
  let grouped = if scored { &[][..] } else { standing };
  for group in grouped.chunk_by(|a, b| a.group() == b.group()) {
    let offered: Vec<Offered<'_>> = group
      .iter()
      .zip(&searched[start..])
      .map(|(weighed, (_, cost))| Offered {
        relevance: weighed.rerank.or(weighed.activation),
        stems: &weighed.stems,
        cost: *cost,
      })
      .collect();
    let picked = diverse(&offered, &chosen_stems, rules.mmr_lambda, room - used);
    let passed: BTreeSet<usize> = (0..group.len()).filter(|at| !picked.contains(at)).collect();
    left_out.extend(passed.into_iter().map(|at| (3, start + at)));
    for at in picked {
      let (weighed, (line, cost)) = (&group[at], std::mem::take(&mut searched[start + at]));
      used += cost;
      spent += cost;
      lines.push(line);
      chosen.push(choice(weighed, RecallPart::Searched, false, marked.contains(&weighed.memory.id), cost));
      chosen_stems.push(&weighed.stems);
    }
    start += group.len();
  }
  Block {
    lines,
    chosen,
    spent,
    left_out,
  }
}

impl Block {
  /// The rows a reading picked added past the budget, those the block holds already aside: what an explained
  /// ask answers beside the block it would be handed.
  pub(super) fn append(
    &mut self,
    picked: &[Weighed],
    marked: &BTreeSet<i64>,
    before: &BTreeMap<i64, Previous>,
  ) {
    for weighed in picked {
      let id = weighed.memory.id;
      if self.chosen.iter().any(|choice| choice.memory_id == id) {
        continue;
      }
      let line = line(&weighed.memory, marked.contains(&id), before.get(&id));
      let cost = tokens(&line);
      self.spent += cost;
      self.lines.push(line);
      self.chosen.push(RecallChoice {
        read: true,
        ..choice(weighed, RecallPart::Searched, false, marked.contains(&id), cost)
      });
    }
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
    score: weighed.score.unwrap_or(weighed.relevance),
    vector_similarity: weighed.vector,
    activation: weighed.activation,
    rerank_score: weighed.rerank,
    must,
    marked,
    read: false,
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
