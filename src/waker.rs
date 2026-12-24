//! The clock that wakes (docs/design.md, 「Schedules」): one loop writes the turns that fall due, another tells them
//! to the receiver, so a receiver that does not answer holds no turn back. No model is asked anything.

use std::time::Duration;

use bmo_brain_client::{AfterTurns, Room, ScheduleReading};
use chrono_tz::Tz;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::receiver::Receiver;
use crate::schedule::shown;
use crate::store::waking::{LATE_MS, MOST_MISSED, Owed};
use crate::store::{Held, Store, now};

/// The longest either loop sleeps, so a clock set forward is noticed.
const LONGEST: Duration = Duration::from_secs(30);

/// The shortest, so a moment that cannot be got past spins nothing.
const SHORTEST: Duration = Duration::from_millis(200);

fn span(millis: i64) -> String {
  let minutes = millis / 60_000;
  let (days, hours, minutes) = (minutes / (24 * 60), minutes / 60 % 24, minutes % 60);
  let parts = [(days, "d"), (hours, "h"), (minutes, "m")];
  let parts: Vec<String> =
    parts.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| format!("{n}{unit}")).collect();

  parts.join(" ")
}

/// The words a session is woken with: the data of the promise and nothing else.
fn words(owed: &Owed, reading: &ScheduleReading, at: i64) -> String {
  let zone = owed.schedule.zone.as_deref().and_then(|zone| zone.parse().ok()).unwrap_or(Tz::UTC);
  let mut said = vec![
    "PROMISE DUE.".to_owned(),
    format!("memory: {}", owed.memory_id),
    format!("promise: {}", owed.text),
    format!("due: {}", shown(zone, owed.at)),
  ];
  if at - owed.at > LATE_MS {
    said.push(format!("late: {}", span(at - owed.at)));
  }

  if owed.missed > 0 {
    let least = if u32::try_from(owed.missed).is_ok_and(|missed| missed >= MOST_MISSED) {
      "at least "
    } else {
      ""
    };
    said.push(format!("missed before it: {least}{}", owed.missed));
  }

  if let Some(again) = &owed.schedule.again
    && owed.repeat > 0
  {
    said.push(format!("repeat: {} of {}", owed.repeat, again.times));
  }

  if let Some(condition) = &owed.schedule.condition {
    said.push(format!("condition: {condition}"));
  }

  if owed.unconfirmed {
    said.push("holidays: the year's are not confirmed".to_owned());
  }

  let next = match (reading.turns.first(), reading.then) {
    (Some(turn), _) => turn.shown.clone(),
    (None, AfterTurns::Ended) => "none, this is the last".to_owned(),
    (None, AfterTurns::Waiting) => "once something happens".to_owned(),
    (None, AfterTurns::Paused) => "paused".to_owned(),
    (None, AfterTurns::More | AfterTurns::Unfound) => "none found".to_owned(),
  };
  said.push(format!("next: {next}"));

  said.join("\n")
}

/// The instruction one owed telling is sent as. A `private` room naming no person, and no room at all, name
/// none, which the receiver takes to the private room of the agent's owner.
async fn instruction(store: &Store, receiver: &Receiver, owed: &Owed, at: i64) -> Result<Value, String> {
  let reading = store.told_reading(owed, at).await.map_err(|why| why.to_string())?;
  let room = match (owed.schedule.room, &owed.schedule.person) {
    (Some(Room::Chat(room)), _) => Some(room),
    (Some(Room::Private(_)), Some(person)) => {
      let sender = person.parse().map_err(|_| format!("`person` {person} is no sender's number"))?;
      Some(receiver.private_room(sender).await?)
    }
    _ => None,
  };
  let mut body = json!({
    "agentName": owed.agent_key,
    "sort": "reminder",
    "cause": "reply",
    "publisher": "brain",
    "kind": format!("schedule:{}:{}:{}", owed.seed, owed.turn, owed.nth),
    "once": true,
    "said": { "order": words(owed, &reading, at) },
  });
  if let Some(room) = room {
    body["room"] = room.into();
  }

  Ok(body)
}

/// Every telling owed at `at` tried once, less those no longer owed as their turn comes.
pub async fn deliver(store: &Store, receiver: &Receiver, at: i64) -> Held<()> {
  for owed in store.owed_tellings(at).await? {
    let sent = match instruction(store, receiver, &owed, at).await {
      Ok(_) if !store.still_owed(&owed).await? => continue,
      Ok(body) => receiver.instruct(&body).await,
      Err(why) => Err(why),
    };
    match sent {
      Ok(()) => store.delivered(&owed, at).await?,
      Err(why) => {
        eprintln!("bmo-brain: the promise of memory {} was not told: {why}", owed.memory_id);
        store.undelivered(&owed, at, &why).await?;
      }
    }
  }

  Ok(())
}

/// Sleeps until `due`, a change of the store, or the longest a loop sleeps.
async fn rest(moved: &mut tokio::sync::watch::Receiver<u64>, due: Held<Option<i64>>) {
  let wait = match due {
    Ok(Some(due)) => Duration::from_millis(u64::try_from(due - now()).unwrap_or_default()),
    _ => LONGEST,
  };
  tokio::select! {
    () = tokio::time::sleep(wait.clamp(SHORTEST, LONGEST)) => {}
    Ok(()) = moved.changed() => {}
  }
}

async fn ringing(store: Store) {
  let mut moved = store.moved();
  loop {
    moved.borrow_and_update();
    let due = match store.ring(now()).await {
      Ok(()) => store.next_ring().await,
      Err(why) => {
        eprintln!("bmo-brain: the waker's pass failed: {why}");
        Ok(None)
      }
    };
    rest(&mut moved, due).await;
  }
}

async fn telling(store: Store, receiver: Receiver) {
  let mut moved = store.moved();
  loop {
    moved.borrow_and_update();
    let due = match deliver(&store, &receiver, now()).await {
      Ok(()) => store.next_retry().await,
      Err(why) => {
        eprintln!("bmo-brain: the waker's tellings failed: {why}");
        Ok(None)
      }
    };
    rest(&mut moved, due).await;
  }
}

/// The waker, running until it is aborted. With no receiver to tell, what falls due stays owed.
pub fn stand(store: Store, receiver: Option<Receiver>) -> JoinHandle<()> {
  tokio::spawn(async move {
    match receiver {
      Some(receiver) => {
        tokio::join!(ringing(store.clone()), telling(store, receiver));
      }
      None => {
        eprintln!("bmo-brain: no data root names the receiver; promises that fall due stay owed");
        ringing(store).await;
      }
    }
  })
}
