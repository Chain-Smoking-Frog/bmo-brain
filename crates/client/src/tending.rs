//! The tending of a brain (docs/design.md, 「Tending」): what a run tied, merged and checked, and what is left.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What one run came to, counted as it goes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct TendingCounts {
  /// Rows tied to a node.
  pub tied: i64,
  /// Rows merged away into another.
  pub merged: i64,
  /// Pairs left for the agent to judge.
  pub open: i64,
  /// Pairs judged to be about different things.
  pub apart: i64,
  /// Past asks checked for what they need.
  pub checked: i64,
  /// Rows the checked asks need, one counted for each ask needing it.
  pub needed: i64,
  /// Of the needed rows an ask was not handed, those its words now bring within reach.
  pub mended: i64,
  /// Of those, the ones its words still do not bring.
  pub unreached: i64,
  /// Questions, rows and merges that failed.
  pub failed: i64,
}

/// What a run has still to do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TendingLeft {
  /// Rows neither tied to a node nor judged to take none.
  pub untied: i64,
  /// Rows not yet compared with the rest.
  pub uncompared: i64,
  /// Past asks of the latest run not yet checked.
  pub unchecked: i64,
}

/// The latest tending of a brain, and what stands to be done.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Tending {
  /// Whether a run is going.
  pub running: bool,
  /// When the latest run started; null where the brain was never tended.
  pub started_at: Option<i64>,
  /// When it ended; null while it goes, or where the service stopped under it.
  pub ended_at: Option<i64>,
  pub counts: TendingCounts,
  pub left: TendingLeft,
  /// The last failure of the latest run, where one failed.
  pub error: Option<String>,
}
