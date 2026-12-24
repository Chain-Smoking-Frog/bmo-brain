//! The rules in the health answer (docs/boundary-api.md): a client that knows fewer of them than the service, or
//! more, still reads it, while the configuration's own rules are read strictly.

use crate::support;

use bmo_brain_client::{Health, Rules};
use serde_json::{Value, json};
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

#[test]
fn a_client_reads_the_rules_it_knows_out_of_a_newer_services_health() {
  let mut rules = serde_json::to_value(Rules::default()).unwrap();
  rules["budget_tokens"] = json!(7);
  rules["rule_of_tomorrow"] = json!({ "any": 1 });
  rules["score_reranked"]["weight_of_tomorrow"] = json!(0.5);
  let answer = json!({ "ready": true, "reason": null, "version": "9.9.9", "rules": rules });

  let health: Health = serde_json::from_value(answer).unwrap();

  let known = Rules {
    budget_tokens: 7,
    ..Rules::default()
  };
  assert_eq!(health.rules, known);
}

#[test]
fn a_rule_the_configuration_misnames_is_refused() {
  let file = std::env::temp_dir().join(format!("bmo-brain-rules-{}.toml", std::process::id()));
  let read = |rules: &str| {
    let written = format!("listen = \"127.0.0.1:0\"\ntoken = \"t\"\ndatabase = \"d\"\n[rules]\n{rules}\n");
    std::fs::write(&file, written).unwrap();
    bmo_brain::config::Config::read(&file)
  };
  assert_eq!(read("conflict_word_share = 0.4").unwrap().rules.conflict_word_share, 0.4);
  assert!(read("conflict_wordshare = 0.4").is_err());
  std::fs::remove_file(&file).unwrap();
}
