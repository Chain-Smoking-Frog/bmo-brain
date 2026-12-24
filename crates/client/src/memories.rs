//! The memories in their versions (docs/design.md in the brain's repository), how they are read, moved and
//! tallied, and the hits and confirmations recorded on them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::wire::Labels;
use crate::{NodeLink, Schedule, ScheduleReading, Standing, SubjectKey};

/// The state of one version of a memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryStatus {
  /// The memory holds.
  Active,
  /// It waits for a person's approval.
  Pending,
  /// What it asked is finished.
  Done,
  /// A later version replaced it.
  Superseded,
  /// It held and stopped holding.
  Invalidated,
  /// The speaker took it back: it was never so.
  Retracted,
}

impl MemoryStatus {
  pub const ALL: [MemoryStatus; 6] = [
    Self::Active,
    Self::Pending,
    Self::Done,
    Self::Superseded,
    Self::Invalidated,
    Self::Retracted,
  ];

  /// The status as it crosses the wire.
  pub fn name(self) -> &'static str {
    match self {
      Self::Active => "active",
      Self::Pending => "pending",
      Self::Done => "done",
      Self::Superseded => "superseded",
      Self::Invalidated => "invalidated",
      Self::Retracted => "retracted",
    }
  }

  /// The status a wire word names.
  pub fn named(name: &str) -> Option<Self> {
    Self::ALL.into_iter().find(|status| status.name() == name)
  }

  /// Whether a move may make this status a row's next one by a caller's word: `active` from `pending`,
  /// `pending` from `active`, `done`, `invalidated` and `retracted` from either. `superseded` is only ever set
  /// by a new version.
  pub fn may_move_to(self, next: Self) -> bool {
    matches!(
      (self, next),
      (Self::Pending, Self::Active)
        | (Self::Active, Self::Pending)
        | (Self::Active | Self::Pending, Self::Done)
        | (Self::Active | Self::Pending, Self::Invalidated)
        | (Self::Active | Self::Pending, Self::Retracted)
    )
  }

  /// Whether a row in this status is live: it may be handed out, and it holds its key.
  pub fn is_live(self) -> bool {
    matches!(self, Self::Active | Self::Pending)
  }
}

/// A subject a memory is about, as the memory lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubjectRef {
  pub id: i64,
  #[serde(rename = "type")]
  pub kind: String,
  pub key: String,
}

/// One memory in one version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
  pub id: i64,
  pub brain_id: i64,
  /// The caller's identifier, unique among the live rows of a brain.
  pub key: Option<String>,
  /// What the row is; the reserved types are stated in the design.
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  pub layer_id: Option<i64>,
  /// Where it stands within its layer.
  pub position: i64,
  pub subjects: Vec<SubjectRef>,
  pub status: MemoryStatus,
  /// The first version's id in this row's line.
  pub lineage_id: i64,
  pub superseded_by: Option<i64>,
  /// The rows this version replaced; none for a first version.
  #[serde(default)]
  pub supersedes: Vec<i64>,
  /// When it stopped being current: the moment of the version, merge or move that closed it; null while current.
  #[serde(default)]
  pub superseded_at: Option<i64>,
  pub valid_from: i64,
  pub valid_to: Option<i64>,
  /// The situation in which it is needed, in words, or null where it carries none.
  #[serde(default)]
  pub recall_condition: Option<String>,
  /// The situation that ends it, in words, or null where it carries none.
  #[serde(default)]
  pub release_condition: Option<String>,
  /// The writer's weight at the time of writing, 1 to 10.
  pub importance: i64,
  /// How often it was used: handed out, reported used, confirmed or read explicitly.
  pub use_count: i64,
  /// Its latest use; null where it was never used.
  pub last_used_at: Option<i64>,
  pub last_confirmed_at: Option<i64>,
  pub consolidated_at: Option<i64>,
  /// Who wrote this version.
  pub actor_name: String,
  /// Why its status was moved, as the mover said; null where nothing was said.
  #[serde(default)]
  pub reason: Option<String>,
  /// Who held the row back as `pending` while it was live, `reason` saying why; null for a row written
  /// `pending` at first, one never held back, and one approved again.
  #[serde(default)]
  pub pending_by: Option<String>,
  pub labels: Labels,
  /// In an org brain, whether no lower unit overrides its topic; false in an agent's brain.
  #[serde(default)]
  pub locked: bool,
  /// In an org brain, whether it is kept from a room where someone outside the company sits; false in an
  /// agent's brain.
  #[serde(default)]
  pub internal_only: bool,
  /// In an org brain, whether it is a memory about a person that may be known inside the organisation; false
  /// in an agent's brain.
  #[serde(default)]
  pub shared: bool,
  /// The key of the holder that left the row and may withdraw it alone; null for a row the brain's own
  /// writers wrote.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub held_by: Option<String>,
  /// Whether the row may not be overwritten: no new version, merge, status move but a proposal's approval, or
  /// brain file's row of its key changes it.
  #[serde(default)]
  pub fixed: bool,
  /// Whether the row is a node memories are tied to, a situation or a matter.
  #[serde(default)]
  pub node: bool,
  /// The nodes the memory is tied to.
  #[serde(default)]
  pub nodes: Vec<NodeLink>,
  /// The promise it makes: when the brain wakes the agent about it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub schedule: Option<Schedule>,
  /// The schedule read back, on the answer of a write alone.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reading: Option<ScheduleReading>,
  pub created_at: i64,
}

/// A memory to write as a first version.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewMemory {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub layer_id: Option<i64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub position: Option<i64>,
  /// The subjects it is about, by id.
  #[serde(default)]
  pub subject_ids: Vec<i64>,
  /// The subjects it is about, by type and key, each made where it does not stand yet.
  #[serde(default)]
  pub subjects: Vec<SubjectKey>,
  /// 1 to 10; 5 where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub importance: Option<i64>,
  /// When it began to hold; now where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub valid_from: Option<i64>,
  /// The situation in which it is needed, in words.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recall_condition: Option<String>,
  /// The situation that ends it, in words.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub release_condition: Option<String>,
  /// `active` where none is given; `pending` is the other status a first version takes.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub status: Option<MemoryStatus>,
  pub actor_name: String,
  #[serde(default)]
  pub labels: Labels,
  /// In an org brain, whether no lower unit overrides its topic; false where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub locked: Option<bool>,
  /// In an org brain, whether it is kept from a room where someone outside the company sits; true where none
  /// is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub internal_only: Option<bool>,
  /// In an org brain, whether it is a memory about a person that may be known inside the organisation; false
  /// where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub shared: Option<bool>,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
  /// Whether the row may not be overwritten once written; false where none is given. In an org brain a head
  /// alone fixes a row.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub fixed: Option<bool>,
  /// The promise it makes.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub schedule: Option<Schedule>,
}

/// A new version of a memory, superseding the version it is written over: only the fields given differ.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryVersion {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
  pub kind: Option<String>,
  /// The layer the new version stands in: the old version's where not given, and a null takes it out of
  /// every layer.
  #[serde(
    default,
    deserialize_with = "crate::wire::nullable",
    skip_serializing_if = "Option::is_none"
  )]
  pub layer_id: Option<Option<i64>>,
  /// The old version's where not given, or after the last of the layer the new version moves into.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub position: Option<i64>,
  /// The subjects the new version is about, replacing the old version's whole where given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub subject_ids: Option<Vec<i64>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub subjects: Option<Vec<SubjectKey>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub importance: Option<i64>,
  /// When the new version began to hold, and the old one stopped; now where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub valid_from: Option<i64>,
  /// The situation in which it is needed: the old version's where not given, and a null clears it.
  #[serde(
    default,
    deserialize_with = "crate::wire::nullable",
    skip_serializing_if = "Option::is_none"
  )]
  pub recall_condition: Option<Option<String>>,
  /// The situation that ends it: the old version's where not given, and a null clears it.
  #[serde(
    default,
    deserialize_with = "crate::wire::nullable",
    skip_serializing_if = "Option::is_none"
  )]
  pub release_condition: Option<Option<String>>,
  /// The promise it makes: the old version's where not given, and a null clears it.
  #[serde(
    default,
    deserialize_with = "crate::wire::nullable",
    skip_serializing_if = "Option::is_none"
  )]
  pub schedule: Option<Option<Schedule>>,
  pub actor_name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub labels: Option<Labels>,
  /// In an org brain, whether no lower unit overrides its topic; the old version's where not given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub locked: Option<bool>,
  /// In an org brain, whether it is kept from a room where someone outside the company sits; the old
  /// version's where not given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub internal_only: Option<bool>,
  /// In an org brain, whether it is a memory about a person that may be known inside the organisation; the
  /// old version's where not given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub shared: Option<bool>,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// One row written over several live rows about the same thing: the new row starts a lineage, and each
/// merged row is superseded by it. Where no subjects are given, the new row is about the union of theirs;
/// where no importance is given, the highest of theirs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryMerge {
  /// The live rows merged, two or more.
  pub memory_ids: Vec<i64>,
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub layer_id: Option<i64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub position: Option<i64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub subject_ids: Option<Vec<i64>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub subjects: Option<Vec<SubjectKey>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub importance: Option<i64>,
  /// When the merged row began to hold, and the merged ones stopped; now where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub valid_from: Option<i64>,
  /// The situation in which it is needed; the one every merged row shares where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recall_condition: Option<String>,
  /// The situation that ends it; the one every merged row shares where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub release_condition: Option<String>,
  pub actor_name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub labels: Option<Labels>,
  /// In an org brain, whether no lower unit overrides its topic; set where any merged row carries it, where
  /// not given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub locked: Option<bool>,
  /// In an org brain, whether it is kept from a room where someone outside the company sits; set where any
  /// merged row carries it, where not given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub internal_only: Option<bool>,
  /// In an org brain, whether it is a memory about a person that may be known inside the organisation; set
  /// where any merged row carries it, where not given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub shared: Option<bool>,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// A move of a memory's status by a caller's word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryMove {
  pub status: MemoryStatus,
  /// When it stopped holding, for `done`, `invalidated` and `retracted`; now where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub at: Option<i64>,
  pub actor_name: String,
  /// Why it moves, kept on the row moved.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reason: Option<String>,
  /// For a move to `done`: the words it ended on, written as a new version that is then moved. For a move to
  /// `retracted`: what the speaker meant instead, written as a new active version the retracted row points at.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// A closed lineage restored: a new active version written after its newest, closed one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Restoration {
  /// The closed row's text where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  pub actor_name: String,
  /// The labels the restored version carries, replacing the closed row's whole; the closed row's where none.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub labels: Option<Labels>,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// The room a shared list is read in; no row naming another room is answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharedRoomQuery {
  /// The room's key, none for a reading in no room.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub room: Option<String>,
}

/// Which memories to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoriesQuery {
  /// True for the nodes alone; where not given, the nodes are left out.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node: Option<bool>,
  /// The rows tied to this node.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node_id: Option<i64>,
  /// True for the rows tied to a node that ends them.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ends: Option<bool>,
  /// One type, or several, comma-separated.
  #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
  pub kind: Option<String>,
  /// One status, or several, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub status: Option<String>,
  /// Types left out, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub exclude_types: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub layer_id: Option<i64>,
  /// True for the rows in no layer.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub unfiled: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub subject_id: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub lineage_id: Option<i64>,
  /// The rows these ids name, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ids: Option<String>,
  /// The rows superseded by these, comma-separated ids.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub superseded_by: Option<String>,
  /// `key` for rows whose label is set, `key=value` for rows whose label has that value.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub label: Option<String>,
  /// Words the text holds, in any case.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub q: Option<String>,
  /// Words the recall condition holds, in any case: the rows a situation calls for.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub situation: Option<String>,
  /// True for the rows a holder left standing, false for the brain's own; both where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub held: Option<bool>,
  /// A moment: the rows that held then, whatever their status now, in place of the filters' own; never a
  /// retracted row.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub as_of: Option<i64>,
  /// Whether a read by key, subject, type or words records a use of each live row it answers; true where none
  /// is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub record: Option<bool>,
  /// The field the list is ordered by: `id`, `position`, `validFrom`, `importance` or `useCount`, descending
  /// with a leading `-`; `id` where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub order: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// What memories are grouped by in a tally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TallyBy {
  Status,
  Type,
  Layer,
  Subject,
}

/// Which memories to tally, under the filters the memory list takes, and what to group them by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TalliesQuery {
  pub by: TallyBy,
  /// True for the nodes alone; where not given, the nodes are left out.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node: Option<bool>,
  /// The rows tied to this node.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node_id: Option<i64>,
  /// One type, or several, comma-separated.
  #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
  pub kind: Option<String>,
  /// One status, or several, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub status: Option<String>,
  /// Types left out, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub exclude_types: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub layer_id: Option<i64>,
  /// True for the rows in no layer.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub unfiled: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub subject_id: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub lineage_id: Option<i64>,
  /// The rows these ids name, comma-separated.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ids: Option<String>,
  /// The rows superseded by these, comma-separated ids.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub superseded_by: Option<String>,
  /// `key` for rows whose label is set, `key=value` for rows whose label has that value.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub label: Option<String>,
  /// Words the text holds, in any case.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub q: Option<String>,
  /// Words the recall condition holds, in any case: the rows a situation calls for.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub situation: Option<String>,
  /// The groups to count, comma-separated: a status or a type by its word, a layer or a subject by its id.
  /// Where none is given every group is counted; the group of the rows in no layer or about no subject is
  /// counted only where none is named.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub groups: Option<String>,
}

/// One group of a tally.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
  /// The status, the type, or the layer's or subject's id in decimal; null for the rows in no layer or about
  /// no subject.
  pub group: Option<String>,
  pub count: i64,
  /// The group's mean importance.
  pub importance: f64,
  /// The group's mean use count.
  pub use_count: f64,
  /// The latest use among the group's rows; null where none was used.
  pub last_used_at: Option<i64>,
  /// The latest `validFrom` among the group's rows.
  pub latest_valid_from: i64,
}

/// A reading that handed memories out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Hits {
  pub memory_ids: Vec<i64>,
  /// The session the memories were handed to, which marks them for that session.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub session_key: Option<String>,
  pub actor_name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub at: Option<i64>,
}

/// A source apart from a reading that confirmed memories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Confirmations {
  pub memory_ids: Vec<i64>,
  pub actor_name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub at: Option<i64>,
}

/// A live memory fixed, so that it may not be overwritten.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFix {
  pub actor_name: String,
  /// Who writes into an org brain; `member` where none is given. A head alone fixes a row.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
}

/// How many rows a recording reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Recorded {
  pub recorded_count: i64,
}

/// Which types to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TypesQuery {
  /// Words the type holds, in any case.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub q: Option<String>,
  /// The caller's names for the types, each `type=name`, comma-separated: with words given, a type matches them
  /// where its own word or the name the caller gives it holds them, so a reader finds a type by the name a
  /// screen shows it under. The brain reads the names only for this search and stores none of them.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub names: Option<String>,
  /// The type the page read last ended on; the next page begins past it, in the order the list stands in.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// A type in use in a brain, and how many rows carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TypeCount {
  #[serde(rename = "type")]
  pub kind: String,
  /// Its live memories, `active` and `pending`.
  pub count: i64,
  /// Whether code depends on the type's meaning.
  pub reserved: bool,
}
