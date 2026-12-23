//! The score of an ask with a vector (docs/design.md, 「Recall」): each signal under the weights of its set, the
//! rows the reranker is given, the floor and the most rows, and the budget the searched part has of its own.

use bmo_brain::store::score::{Signals, score};
use bmo_brain_client::{BrainClient, NewMemory, Recall, RecallAsk, RecallPart, Rules, SubjectKey};

use crate::support::{Reranking, Served, brain_of, subject};
use crate::vectors::Gateway;

#[test]
fn each_signal_adds_its_value_under_the_weight_of_its_set() {
  let rules = Rules::default();
  for (rerank, weights) in [(Some(0.0), &rules.score_reranked), (None, &rules.score_unranked)] {
    let bare = Signals {
      rerank,
      ..Signals::default()
    };
    let base = score(&rules, &bare);
    assert_eq!(base, weights.constant);
    let with = |set: fn(&mut Signals)| {
      let mut signals = bare.clone();
      set(&mut signals);
      score(&rules, &signals) - base
    };
    for (added, due) in [
      (with(|s| s.cosine = 0.5), weights.cosine * 0.5),
      (with(|s| s.speaker = true), weights.speaker),
      (with(|s| s.other_room = true), weights.other_room),
      (with(|s| s.repository = true), weights.repository),
      (with(|s| s.other_repository = true), weights.other_repository),
      (with(|s| s.importance = 5), weights.importance * 0.5),
      (with(|s| s.age_days = 9.0), weights.age * 10.0_f64.ln()),
      (with(|s| s.needed = 2.0), weights.needed * 2.0),
      (with(|s| s.passed = 2.0), weights.passed * 2.0),
    ] {
      assert!((added - due).abs() < 1e-9, "{rerank:?}: {added} for {due}");
    }
  }
  let ranked = |rerank: f64| {
    score(
      &rules,
      &Signals {
        rerank: Some(rerank),
        ..Signals::default()
      },
    )
  };
  assert!((ranked(1.0) - ranked(0.0) - rules.score_reranked.rerank).abs() < 1e-9);
  assert_eq!((ranked(-40.0), ranked(40.0)), (ranked(-11.0), ranked(3.0)));
}

/// Rules that cut no row by its score and always have time for the reranker.
fn rules() -> Rules {
  Rules {
    recall_floor: -1_000.0,
    recall_ms: 60_000,
    ..Rules::default()
  }
}

fn memory(kind: &str, text: &str, subjects: &[SubjectKey]) -> NewMemory {
  NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    subjects: subjects.to_vec(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

async fn added(client: &BrainClient, brain: i64, texts: &[&str]) -> Vec<i64> {
  let mut ids = Vec::new();
  for text in texts {
    ids.push(client.memory_add(brain, &memory("fact", text, &[])).await.unwrap().id);
  }
  ids
}

fn turn(words: &str) -> RecallAsk {
  RecallAsk {
    words: words.to_owned(),
    record: Some(false),
    ..RecallAsk::default()
  }
}

async fn recalled(served: &Served, brain: i64, ask: &RecallAsk) -> Recall {
  served.store.embed_backlog().await.unwrap();
  served.client.recall(brain, ask).await.unwrap()
}

fn chosen(recall: &Recall) -> Vec<i64> {
  recall.chosen.iter().map(|choice| choice.memory_id).collect()
}

#[tokio::test]
async fn a_row_words_alone_bring_is_scored_with_its_own_cosine() {
  let gateway = Gateway::new().await;
  let rules = Rules {
    recall_nearest: 1,
    ..rules()
  };
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  let brain = brain_of(&served.client).await;
  let ids = added(&served.client, brain, &["The car keys.", "The car is in the garden shed."]).await;

  let recall = recalled(&served, brain, &turn("car keys shed")).await;

  assert_eq!(recall.chosen.len(), 2, "{:?}", recall.chosen);
  let by_words = recall.chosen.iter().find(|choice| choice.memory_id == ids[1]).unwrap();
  assert!(by_words.vector_similarity.is_some_and(|cosine| cosine > 0.0), "{by_words:?}");
}

#[tokio::test]
async fn a_row_near_in_meaning_stands_under_no_activation_threshold() {
  let gateway = Gateway::new().await;
  let rules = Rules {
    actr_threshold: 1_000.0,
    ..rules()
  };
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  let brain = brain_of(&served.client).await;
  let ids = added(&served.client, brain, &["The automobile is parked outside."]).await;

  assert_eq!(chosen(&recalled(&served, brain, &turn("where is my car")).await), ids);
}

#[tokio::test]
async fn the_rows_stop_at_the_most_and_none_under_the_floor_is_handed_while_an_owed_rule_is() {
  let gateway = Gateway::new().await;
  for (recall_floor, recall_rows, found) in [(-1_000.0, 2, 2), (1_000.0, 10, 0)] {
    let rules = Rules {
      recall_floor,
      recall_rows,
      ..rules()
    };
    let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
    let client = &served.client;
    let brain = brain_of(client).await;
    let room = subject("room", "room:a");
    let rule = memory("rule", "Answer briefly.", std::slice::from_ref(&room));
    let rule = client.memory_add(brain, &rule).await.unwrap().id;
    added(client, brain, &["The car is red.", "The car is old.", "The car is parked."]).await;

    let ask = RecallAsk {
      room: Some(room),
      ..turn("car")
    };
    let recall = recalled(&served, brain, &ask).await;

    assert_eq!(recall.chosen[0].memory_id, rule, "{:?}", recall.chosen);
    assert_eq!(recall.chosen.len(), 1 + found, "{:?}", recall.chosen);
    let scores: Vec<f64> = recall.chosen[1..].iter().map(|choice| choice.score).collect();
    assert!(scores.is_sorted_by(|a, b| a >= b), "{scores:?}");
  }
}

#[tokio::test]
async fn every_candidate_is_reranked_and_a_failed_rerank_scores_the_same_rows_without_it() {
  let embedding = Gateway::new().await;
  let reranking = Reranking::new().await;
  let rules = Rules {
    rerank_candidates: 1,
    ..rules()
  };
  let served = Served::ranking_by_meaning(embedding.config("stand-in"), reranking.config(), rules).await;
  let brain = brain_of(&served.client).await;
  added(&served.client, brain, &["The car is red.", "The car is old.", "The car is parked."]).await;

  let ranked = recalled(&served, brain, &turn("car")).await;
  reranking.refuse();
  let unranked = recalled(&served, brain, &turn("car")).await;

  assert_eq!(reranking.asked()[0]["documents"].as_array().unwrap().len(), 3);
  assert!(ranked.chosen.iter().all(|choice| choice.rerank_score.is_some()), "{:?}", ranked.chosen);
  assert!(
    unranked.chosen.iter().all(|choice| choice.rerank_score.is_none()),
    "{:?}",
    unranked.chosen
  );
  let sorted = |recall: &Recall| {
    let mut ids = chosen(recall);
    ids.sort_unstable();
    ids
  };
  assert_eq!(sorted(&ranked), sorted(&unranked));
}

#[tokio::test]
async fn the_found_rows_have_the_whole_budget_past_rules_that_spent_it() {
  let gateway = Gateway::new().await;
  let served = Served::embedding_by(gateway.config("stand-in"), rules()).await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  for place in ["shed", "well", "barn", "gate"] {
    let rule = memory("rule", &format!("Members may ask about the {place}."), std::slice::from_ref(&room));
    client.memory_add(brain, &rule).await.unwrap();
  }
  let notes: Vec<String> = (0..8).map(|n| format!("The car log {n} is kept by the door.")).collect();
  added(client, brain, &notes.iter().map(String::as_str).collect::<Vec<_>>()).await;

  let ask = RecallAsk {
    room: Some(room),
    budget_tokens: Some(60),
    ..turn("car")
  };
  let recall = recalled(&served, brain, &ask).await;

  let tokens = |must: bool| {
    let part = recall.chosen.iter().filter(|c| c.part == RecallPart::Searched && c.must == must);
    part.map(|c| c.token_count).sum::<i64>()
  };
  assert!(tokens(true) > 60, "{:?}", recall.chosen);
  // More than the third the searched part had of a spent budget, and no more than the budget.
  assert!(tokens(false) > 20 && tokens(false) <= 60, "{:?}", recall.chosen);
}
