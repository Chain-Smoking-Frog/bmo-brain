//! The rules in the health answer (docs/boundary-api.md) name none that a client from before them would refuse.

use crate::support;

use bmo_brain_client::Rules;
use serde_json::Value;
use support::{Served, TOKEN};

#[tokio::test]
async fn the_health_answer_names_no_rule_an_older_client_would_refuse() {
  let served = Served::ruled(Rules {
    conflict_similarity: 0.9,
    conflict_word_share: 0.9,
    ..Rules::default()
  })
  .await;

  let answer = reqwest::Client::new()
    .get(format!("{}/health", served.base))
    .bearer_auth(TOKEN)
    .send()
    .await
    .unwrap();
  let answer: Value = answer.json().await.unwrap();
  let rules = answer["rules"].as_object().unwrap();

  assert!(rules.contains_key("duplicate_word_share"), "{rules:?}");
  for unnamed in ["conflict_similarity", "conflict_word_share"] {
    assert!(!rules.contains_key(unnamed), "{unnamed}");
  }
}
