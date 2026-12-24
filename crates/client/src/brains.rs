//! The brains and what they are filed by (docs/design.md in the brain's repository): a brain, its subjects and
//! its layers, and what stands in an organisation's brains.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Memory;

/// Whose a brain is: an agent's, or a unit's of an organisation (docs/design.md, 「Org brains」).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BrainKind {
  /// One agent's, keyed by the account that owns it and the agent's key.
  #[default]
  Agent,
  /// One unit's of an organisation, keyed by the company as its account and the unit as its agent.
  Org,
}

impl BrainKind {
  /// The kind as the wire and the store name it.
  pub fn name(self) -> &'static str {
    match self {
      Self::Agent => "agent",
      Self::Org => "org",
    }
  }

  /// The kind a name stands for, or none.
  pub fn named(name: &str) -> Option<Self> {
    [Self::Agent, Self::Org].into_iter().find(|kind| kind.name() == name)
  }
}

/// Who writes into an org brain, as the caller checked it with the service that keeps the organisation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Standing {
  /// A member of the unit: a first version or a learning is a proposal, and nothing else is taken.
  #[default]
  Member,
  /// A head of the unit, or a holder of its grant to write org memory.
  Head,
  /// The person the memory is about: a head's word for a shared memory about that one person, a member's
  /// otherwise.
  Person,
}

/// Whom a reading of an org brain is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Audience {
  /// A room where everyone is of the company.
  #[default]
  Internal,
  /// A room where someone outside the company sits: the internal-only memories are left out.
  External,
}

/// A brain: one agent's long-term memory, keyed by the account that owns it and the agent it belongs to, or
/// one unit's of an organisation, keyed by the company and the unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Brain {
  pub id: i64,
  /// Whose it is; set when it is made and never changed. An answer that names none is an agent's brain.
  #[serde(default)]
  pub kind: BrainKind,
  /// The account's opaque key, as the caller gives it.
  pub account_key: String,
  /// The agent's opaque key, as the caller gives it.
  pub agent_key: String,
  pub name: String,
  /// Whether a listing that names no agent's key holds it. An answer that does not say is a listed brain.
  #[serde(default = "listed_by_default")]
  pub listed: bool,
  pub created_at: i64,
}

fn listed_by_default() -> bool {
  true
}

/// A brain to make.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewBrain {
  pub account_key: String,
  pub agent_key: String,
  /// `agent` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub kind: Option<BrainKind>,
  /// The agent's key where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub name: Option<String>,
  /// Listed where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub listed: Option<bool>,
}

/// Which brains to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrainsQuery {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub kind: Option<BrainKind>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub account_key: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub agent_key: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// Something a memory can be about, found by its type and key alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
  pub id: i64,
  pub brain_id: i64,
  /// The caller's word for what it is: a person, a room, a document, a process.
  #[serde(rename = "type")]
  pub kind: String,
  /// The caller's identifier for it, unique within its brain and type.
  pub key: String,
  pub description: String,
  /// The text of its newest active `name` memory, or null where it has none.
  #[serde(default)]
  pub name: Option<String>,
  pub created_at: i64,
}

/// A subject named by its type and key, made where it does not stand yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubjectKey {
  #[serde(rename = "type")]
  pub kind: String,
  pub key: String,
}

/// A subject to add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewSubject {
  #[serde(rename = "type")]
  pub kind: String,
  pub key: String,
  #[serde(default)]
  pub description: String,
}

/// A change to a subject's description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubjectChange {
  pub description: String,
}

/// Which subjects to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubjectsQuery {
  #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
  pub kind: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  /// Words the key, the type, the name or the description holds, in any case.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub q: Option<String>,
  /// The subjects these ids name, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ids: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// A heading in a brain's table of contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
  pub id: i64,
  pub brain_id: i64,
  pub name: String,
  pub description: String,
  /// Where it stands among the brain's layers; the persona is rendered in this order.
  pub position: i64,
  pub created_at: i64,
}

/// A layer to add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewLayer {
  pub name: String,
  #[serde(default)]
  pub description: String,
  /// After the last layer where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub position: Option<i64>,
}

/// A change to a layer: only the fields given change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerChange {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub description: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub position: Option<i64>,
}

/// Which layers to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayersQuery {
  /// Words the name or the description holds, in any case.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub q: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// Which layers an export takes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportQuery {
  /// Comma-separated layer names; the whole brain where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub layers: Option<String>,
}

/// What stands for a member of an organisation: the org brains of the member's units, the farthest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrgTopicsQuery {
  /// The org brains' ids, comma-separated, the farthest unit first: one to fifty, none twice.
  pub brain_ids: String,
  /// `internal` where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub audience: Option<Audience>,
}

/// One topic as it stands for a member: the memories of the one unit whose word on it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrgTopic {
  /// The key of the subject of type `topic`.
  pub topic: String,
  /// The brain whose memories stand for it: the first named holding a locked one, else the last holding one.
  pub brain_id: i64,
  /// Whether that brain's memories of it are locked.
  pub locked: bool,
  /// Those memories, by importance, highest first, then latest first.
  pub memories: Vec<Memory>,
}
