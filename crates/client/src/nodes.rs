//! The nodes memories are tied to (docs/design.md in the brain's repository, 「Nodes」): a situation stated as a
//! broad frame, or a matter, each with the short phrasings it is found by.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Memory, Standing};

/// How a memory is tied to a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Relation {
  /// The node brings the memory to mind.
  Calls,
  /// The node's coming about ends what the memory says.
  Ends,
}

impl Relation {
  /// The relation as it crosses the wire.
  pub fn name(self) -> &'static str {
    match self {
      Self::Calls => "calls",
      Self::Ends => "ends",
    }
  }
}

/// A node a memory is tied to, as the memory lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeLink {
  pub id: i64,
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  pub relation: Relation,
  /// Whether a holder declared the tie, the only kind that is a way to an instruction beside those the brain's own
  /// writers made after.
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub declared: bool,
}

/// A node as it is offered to a writer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeRef {
  pub id: i64,
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
}

/// The likes of a candidate memory, and the nodes near it that it may be tied to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Similar {
  pub memories: Vec<Memory>,
  #[serde(default)]
  pub nodes: Vec<NodeRef>,
}

/// A node a learning ties its memory to: one that stands, by `id`, or one by its words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeWant {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub id: Option<i64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  /// Short ways the node is said, in the languages it is spoken of in.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub phrasings: Vec<String>,
  /// True where the writer has seen the similar nodes and this one is another.
  #[serde(default)]
  pub new: bool,
}

/// A node to add.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewNode {
  /// `situation` or `matter`.
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  #[serde(default)]
  pub phrasings: Vec<String>,
  pub actor_name: String,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// One way a node is said.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Phrasing {
  pub text: String,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// The phrasing to remove.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PhrasingQuery {
  pub text: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// A memory to tie to a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeLinking {
  pub node_id: i64,
  pub relation: Relation,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// Which tie of a memory to a node to undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnlinkQuery {
  pub relation: Relation,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}
