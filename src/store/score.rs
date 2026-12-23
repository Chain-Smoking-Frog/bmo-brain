//! The score of a row found for a turn whose words have a vector (docs/design.md, 「Recall」): a constant and
//! the sum of each signal under its weight, one set of weights where the reranker scored the row and another
//! where it did not.

use bmo_brain_client::{Rules, ScoreWeights};

/// The reranker's scores past these say no more than the ends do.
const RERANK_RANGE: (f64, f64) = (-11.0, 3.0);

/// What is known of one row against one turn.
#[derive(Debug, Clone, Default)]
pub struct Signals {
  /// Its cosine with the turn's words, embedded after the recall's instruction.
  pub cosine: f64,
  /// The reranker's score of it, where it was ranked again.
  pub rerank: Option<f64>,
  /// It is about a person who speaks in the turn.
  pub speaker: bool,
  /// It is bound to rooms, none of them the turn's.
  pub other_room: bool,
  /// It is of a repository the turn names.
  pub repository: bool,
  /// It is bound to repositories, none of them one the turn names.
  pub other_repository: bool,
  pub importance: i64,
  pub age_days: f64,
  /// How much a past ask like this one needed it.
  pub needed: f64,
  /// How much a past ask like this one had no need of it.
  pub passed: f64,
}

pub fn score(rules: &Rules, signals: &Signals) -> f64 {
  let weights: &ScoreWeights = match signals.rerank {
    Some(_) => &rules.score_reranked,
    None => &rules.score_unranked,
  };
  let flag = |said: bool| f64::from(u8::from(said));
  let (least, most) = RERANK_RANGE;
  weights.constant
    + weights.cosine * signals.cosine
    + weights.rerank * signals.rerank.map_or(0.0, |score| score.clamp(least, most))
    + weights.speaker * flag(signals.speaker)
    + weights.other_room * flag(signals.other_room)
    + weights.repository * flag(signals.repository)
    + weights.other_repository * flag(signals.other_repository)
    + weights.importance * (signals.importance as f64 / 10.0)
    + weights.age * signals.age_days.max(0.0).ln_1p()
    + weights.needed * signals.needed
    + weights.passed * signals.passed
}
