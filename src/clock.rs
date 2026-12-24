//! The brain's clock (docs/design.md, 「What the brain acts on by itself」): every minute it lets go of the events
//! past the window, the recall times past theirs and the signals past the window that no promise reads, brings the
//! held brains up to the store and wakes the embedder. A pass that fails is said on the error output and the next
//! goes on.

use std::time::Duration;

use tokio::task::JoinHandle;

use crate::store::events::WINDOW_MS;
use crate::store::{Held, Store, now};

/// How often the clock passes.
pub const EVERY: Duration = Duration::from_secs(60);

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// One pass, as the store stands at `at`.
pub async fn pass(store: &Store, at: i64) -> Held<()> {
  let events = store.prune_events(at.saturating_sub(WINDOW_MS)).await;
  let signals = store.prune_signals(at.saturating_sub(WINDOW_MS)).await;
  let kept = store.rules.recall_times_days.max(0).saturating_mul(DAY_MS);
  let times = store.prune_recall_times(at.saturating_sub(kept)).await;
  // Another process writes rows with no vector and can wake no embedder but its own.
  store.vectors.wake();
  let held = store.refresh_held().await;
  events.map(drop).and(signals.map(drop)).and(times).and(held)
}

/// The clock, running until it is aborted.
pub fn stand(store: Store) -> JoinHandle<()> {
  tokio::spawn(async move {
    let mut ticks = tokio::time::interval(EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
      ticks.tick().await;
      if let Err(why) = pass(&store, now()).await {
        eprintln!("bmo-brain: the clock's pass failed: {why}");
      }
    }
  })
}
