//! The brain service's client (docs/boundary-api.md in the brain's repository): every body and member of its
//! API as a Rust type, and `BrainClient`, one method for each route. The service's OpenAPI document is
//! generated from these types.

mod brains;
mod client;
mod wire;

pub use brains::MemoryFix;
pub use brains::{
  Audience, Brain, BrainKind, BrainsQuery, Confirmations, Consolidated, ExportQuery, Fold, Folded, Hits,
  Injected, Layer, LayerChange, LayersQuery, Learned, Learning, MemoriesQuery, Memory, MemoryMerge,
  MemoryMove, MemoryStatus, MemoryVersion, NewBrain, NewLayer, NewMemory, NewSubject, PersonaQuery, Probed,
  Recall, RecallAsk, RecallChoice, RecallPart, Recorded, Restoration, Rules, SheetQuery, Subject,
  SubjectChange, SubjectKey, SubjectRef, SubjectsQuery, TalliesQuery, Tally, TallyBy, TypeCount,
  TypesQuery,
};
pub use brains::{BrainsHeld, OrgUnitQuery, RemovalCounts, Removed};
pub use brains::{
  ConsolidationQuery, ConsolidationState, DuplicateCandidate, DuplicatesQuery, MissesQuery, OrgTopic,
  OrgTopicsQuery, SearchCount, SearchMiss, SimilarAsk, Source, Standing, UnconsolidatedEpisode,
  UnconsolidatedQuery,
};
pub use brains::{
  Declaration, Declared, DeclaredMemory, Holder, HolderReach, HoldersQuery, WithdrawalCounts, Withdrawn,
};
pub use brains::{JoinedRows, PersonJoin, PersonJoined};
pub use brains::{MessageMove, RoomMove, RoomMoved, RoomRows};
pub use client::{Answer, BrainClient, ClientFailure};
/// The HTTP client a `BrainClient` calls through, for a caller that sets its own timeout or proxy.
pub use reqwest::Client as HttpClient;
pub use wire::{
  ConsoleManifest, ConsoleWords, Cursor, EmbeddingHealth, ErrorCode, Event, EventsQuery, Health, Labels,
  Object, Page, RecallHealth, RecallState, RecallTimes, RerankerHealth, Role, SidebarSection, WireError,
  nullable,
};
