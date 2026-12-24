//! The tending of a brain (docs/design.md, 「Tending」), run when a caller asks for it: its untied rows tied to
//! nodes, the rows and nodes that say one thing merged, and its past asks checked for what they no longer reach.
//! One run of a brain goes at a time, on a task of its own, until nothing is left that it can do; each result is
//! kept as it comes, so a run the service stopped under is gone on with by the next ask for one.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use bmo_brain_client::Tending;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;

use crate::classifier::{Model, numbers};
use crate::nodes::{gathered, ties_for};
use crate::store::moves::{Applied, Movable, ProposedSame};
use crate::store::tending::{Close, Run};
use crate::store::{Fault, Held, Store};

/// The untied rows one proposal is made of.
const TIED_AT_ONCE: i64 = 200;
/// The pairs of one question.
const PAIRS_AT_ONCE: usize = 10;
/// The answer's ceiling, over what the numbers of one question's pairs take.
const ANSWER_TOKENS: i64 = 600;
const PATIENCE: Duration = Duration::from_secs(900);
/// The checks that fail one after another before the run gives the rest up.
const FAILURES_MOST: u32 = 3;

const SAME: &str = "Each pair below holds two memories an AI agent keeps. Sort every pair into one of three:\n\
- \"same\": each says everything the other says, with the same people, numbers, dates and outcome.\n\
- \"open\": they are about the very same thing, and one says more than the other, is a newer state of it, or \
contradicts it.\n\
- \"apart\": they are about different cases, however alike the words.\n\
When in doubt between same and open, open; between open and apart, apart. Answer JSON: {\"same\": [pair \
numbers], \"open\": [pair numbers]}; a pair in neither is apart.";

#[derive(Deserialize)]
struct Sorted {
  same: Vec<Value>,
  open: Vec<Value>,
}

/// A brain's place among those being tended, given back when it is dropped.
struct Slot {
  store: Store,
  brain_id: i64,
}

impl Slot {
  fn taken(store: &Store, brain_id: i64) -> Option<Self> {
    let mut tending = store.tending.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    tending.insert(brain_id).then(|| Self {
      store: store.clone(),
      brain_id,
    })
  }
}

impl Drop for Slot {
  fn drop(&mut self) {
    let mut tending = self.store.tending.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    tending.remove(&self.brain_id);
  }
}

/// The brain's latest run, whether one is going, and what is left to do.
pub async fn state(store: &Store, brain_id: i64) -> Held<Tending> {
  // Read first, so a run that ends meanwhile is never answered as ended with its counts short.
  let running = store
    .tending
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
    .contains(&brain_id);
  let latest = store.latest_run(brain_id).await?;
  let left = store.tending_left(brain_id).await?;
  let mut tending = Tending {
    running,
    left,
    ..Tending::default()
  };
  if let Some(latest) = latest {
    tending.started_at = Some(latest.started_at);
    tending.ended_at = latest.ended_at;
    tending.counts = latest.counts;
    tending.error = latest.error;
  }
  Ok(tending)
}

/// A run of the brain started behind the answer, or gone on with where one was cut off; the state of the one
/// going where one is.
pub async fn start(store: &Store, brain_id: i64) -> Held<Tending> {
  store.latest_run(brain_id).await?;
  if store.classifier().is_none() || !store.vectors.configured() {
    return Err(Fault::Conflict(
      "A tending reads with a chat model and vectors; name `[classifier]` and `[embedding]`.".to_owned(),
    ));
  }
  if let Some(slot) = Slot::taken(store, brain_id) {
    let run = store.open_run(brain_id).await?;
    // Driven from a thread of its own: the compiler cannot show this future may move between threads, though
    // all it holds may (rust-lang/rust#102211), and a stopping service does not wait for it.
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || runtime.block_on(tend(slot, run)));
  }
  state(store, brain_id).await
}

/// Passes over the brain while one does something and leaves something.
async fn tend(slot: Slot, mut run: Run) {
  let (store, brain_id) = (&slot.store, slot.brain_id);
  let done = |run: &Run| {
    let counts = &run.counts;
    counts.tied + counts.merged + counts.open + counts.apart + counts.checked
  };
  let came = async {
    loop {
      let before = done(&run);
      tie(store, brain_id, &mut run).await?;
      merge(store, brain_id, &mut run).await?;
      check(store, brain_id, &mut run).await?;
      let left = store.tending_left(brain_id).await?;
      if done(&run) == before || left == Default::default() {
        return Ok::<_, Fault>(());
      }
    }
  }
  .await;
  if let Err(why) = came {
    failed(&mut run, why.to_string());
  }
  if let Err(why) = store.end_run(&run).await {
    eprintln!("bmo-brain: tending {} of brain {brain_id} is not ended: {why}", run.id);
  }
}

fn failed(run: &mut Run, why: String) {
  eprintln!("bmo-brain: tending {}: {why}", run.id);
  run.counts.failed += 1;
  run.error = Some(why);
}

/// The name the run's moves are recorded under, so one undo takes the night back.
fn moves_of(run: &Run) -> String {
  format!("tending-{}", run.id)
}

async fn tie(store: &Store, brain_id: i64, run: &mut Run) -> Held<()> {
  let Some(classifier) = store.classifier().cloned() else {
    return Ok(());
  };
  let mut after = 0;
  loop {
    let ids = store.untied(brain_id, after, TIED_AT_ONCE).await?;
    let Some(last) = ids.last() else {
      return Ok(());
    };
    after = *last;
    let rows = store.movable_of(brain_id, &ids).await?;
    let (proposal, failures) = match ties_for(store, &classifier, brain_id, &rows).await {
      Ok(came) => came,
      Err(why) => {
        failed(run, why);
        return store.save_run(run).await;
      }
    };
    for why in failures {
      failed(run, why);
    }
    let Applied { tied, failures, .. } = store.apply_moves(&moves_of(run), &proposal).await?;
    run.counts.tied += tied as i64;
    for why in failures {
      failed(run, why);
    }
    // Only those the answer gave no node: a row whose tie failed is asked again by the next run.
    let judged: Vec<i64> = proposal
      .rows
      .iter()
      .filter(|row| row.situations.is_empty() && row.matters.is_empty() && row.ends.is_empty())
      .map(|row| row.memory)
      .collect();
    store.note_untiable(&moves_of(run), &judged).await?;
    store.save_run(run).await?;
  }
}

/// The close pairs sorted and those that are one merged, again while merging makes rows not yet compared.
async fn merge(store: &Store, brain_id: i64, run: &mut Run) -> Held<()> {
  let Some(classifier) = store.classifier().cloned() else {
    return Ok(());
  };
  let model = match Model::new(classifier.clone(), PATIENCE) {
    Ok(model) => model,
    Err(why) => {
      failed(run, why);
      return Ok(());
    }
  };
  loop {
    // A row with no vector yet would be passed over by the comparison.
    if let Err(why) = store.embed_backlog().await {
      failed(run, format!("the rows were not embedded: {why}"));
      return store.save_run(run).await;
    }
    let (pairs, reach) = store.close_rows(brain_id).await?;
    let mut asks = Vec::new();
    for batch in pairs.chunks(PAIRS_AT_ONCE) {
      let words: String = batch
        .iter()
        .enumerate()
        .map(|(at, pair)| format!("{at}\nA: {}\nB: {}\n", pair.shown.0, pair.shown.1))
        .collect();
      let model = &model;
      asks.push(async move { (batch, model.ask::<Sorted>(Some(SAME), &words, ANSWER_TOKENS).await) });
    }
    let mut answered = futures_util::stream::iter(asks).buffer_unordered(classifier.concurrency.max(1));
    let mut same: Vec<&Close> = Vec::new();
    let mut settled = true;
    while let Some((batch, answer)) = answered.next().await {
      let sorted = match answer {
        Ok(sorted) => sorted,
        Err(why) => {
          settled = false;
          failed(run, why);
          continue;
        }
      };
      let (Some(alike), Some(open)) =
        (numbers(&sorted.same, batch.len()), numbers(&sorted.open, batch.len()))
      else {
        settled = false;
        failed(run, "an answer named no pair it was asked of".to_owned());
        continue;
      };
      for (at, pair) in batch.iter().enumerate() {
        if alike.contains(&at) && pair.mergeable {
          same.push(pair);
        } else if alike.contains(&at) || open.contains(&at) {
          store.judge_pair(pair.first.id, pair.second.id, "open").await?;
          run.counts.open += 1;
        } else {
          store.judge_pair(pair.first.id, pair.second.id, "apart").await?;
          run.counts.apart += 1;
        }
      }
      store.save_run(run).await?;
    }
    drop(answered);
    let merged = merge_same(store, brain_id, run, &same).await?;
    if settled {
      store.compared_through(run, reach).await?;
    }
    store.save_run(run).await?;
    if merged == 0 || !settled {
      return Ok(());
    }
  }
}

/// Each group of rows judged one merged into the longest; a pair the merge refuses is left open.
async fn merge_same(store: &Store, brain_id: i64, run: &mut Run, same: &[&Close]) -> Held<usize> {
  let held: HashMap<i64, &Movable> = same
    .iter()
    .flat_map(|pair| [(pair.first.id, &pair.first), (pair.second.id, &pair.second)])
    .collect();
  let pairs: Vec<(i64, i64)> = same.iter().map(|pair| (pair.first.id, pair.second.id)).collect();
  let mut merged = 0;
  for (keep, members) in gathered(&pairs, &held) {
    let group = ProposedSame {
      brain: brain_id,
      keep,
      memories: members.iter().filter_map(|id| Some((*id, held.get(id)?.was()))).collect(),
    };
    let mut came = Applied::default();
    match store.move_same(&moves_of(run), &group, &mut came).await {
      Ok(()) => {
        merged += came.merged;
        run.counts.merged += came.merged as i64;
      }
      Err(why) => {
        failed(run, format!("memory {keep}: the merge: {why}"));
        let members: BTreeSet<i64> = members.into_iter().collect();
        for (first, second) in &pairs {
          if members.contains(first) || members.contains(second) {
            store.judge_pair(*first, *second, "open").await?;
            run.counts.open += 1;
          }
        }
      }
    }
  }
  Ok(merged)
}

async fn check(store: &Store, brain_id: i64, run: &mut Run) -> Held<()> {
  let mut failures = 0;
  for ask_id in store.asks_to_check(brain_id, run).await? {
    match store.check_ask(brain_id, ask_id).await {
      Ok(checked) => {
        failures = 0;
        run.counts.needed += checked.needed;
        run.counts.mended += checked.mended;
        run.counts.unreached += checked.unreached;
        run.counts.checked += 1;
        store.checked(ask_id).await?;
      }
      Err(why) => {
        failed(run, format!("ask {ask_id}: {why}"));
        failures += 1;
      }
    }
    store.save_run(run).await?;
    if failures == FAILURES_MOST {
      break;
    }
  }
  Ok(())
}
