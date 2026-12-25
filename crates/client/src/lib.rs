//! The brain service's client (docs/boundary-api.md in the brain's repository): every body and member of its
//! API as a Rust type, and `BrainClient`, one method for each route. The service's OpenAPI document is
//! generated from these types.

mod brains;
mod client;
mod holders;
mod memories;
pub mod naming;
mod nodes;
mod recall;
mod schedule;
mod tending;
mod wire;

pub use brains::{
  Audience, Brain, BrainKind, BrainsQuery, ExportQuery, Layer, LayerChange, LayersQuery, NewBrain,
  NewLayer, NewSubject, OrgTopic, OrgTopicsQuery, Standing, Subject, SubjectChange, SubjectKey,
  SubjectsQuery,
};
pub use client::{Answer, BrainClient, ClientFailure};
pub use holders::{
  BrainsHeld, Declaration, Declared, DeclaredMemory, Holder, HolderReach, HoldersQuery, JoinedRows,
  MessageMove, OrgUnitQuery, PersonJoin, PersonJoined, RemovalCounts, Removed, RoomMove, RoomMoved,
  RoomRows, WithdrawalCounts, Withdrawn,
};
pub use memories::{
  Confirmations, Hits, MemoriesQuery, Memory, MemoryFix, MemoryMerge, MemoryMove, MemoryStatus,
  MemoryVersion, NewMemory, Recorded, Restoration, SharedRoomQuery, SubjectRef, TalliesQuery, Tally,
  TallyBy, TypeCount, TypesQuery,
};
pub use nodes::{
  NewNode, NodeLink, NodeLinking, NodeRef, NodeWant, Phrasing, PhrasingQuery, Relation, Similar,
  UnlinkQuery,
};
pub use recall::{
  AddressLine, AddressedPerson, ConflictCandidate, ConflictsQuery, ConflictsSettled, Consolidated,
  ConsolidationQuery, ConsolidationState, DuplicateCandidate, DuplicatesQuery, Explained, Fold, Folded,
  Injected, Learned, Learning, MissesQuery, Moment, Only, Order, OrderVerdict, PairsApart, PeopleQuery,
  PersonaQuery, Probed, Recall, RecallAsk, RecallChoice, RecallPart, Rules, ScoreWeights, SearchCount,
  SearchMiss, SharedRecallAsk, SharedSimilarAsk, SheetQuery, SimilarAsk, Source, Trail,
  UnconsolidatedEpisode, UnconsolidatedQuery, Wording,
};
/// The HTTP client a `BrainClient` calls through, for a caller that sets its own timeout or proxy.
pub use reqwest::Client as HttpClient;
pub use schedule::{
  AfterTurns, Again, Anchor, AnchorBody, AnchorRemoved, Change, CountFrom, DateRange, DayKind, DaySet,
  Edge, Every, HolidayYear, Lunar, LunarCalendar, LunarDate, MonthDay, Near, NearSource, Nth, NthOf,
  Occurrence, On, Pause, Place, Private, ReadTurn, Room, Rule, RunStanding, Schedule, ScheduleAction,
  ScheduleChange, SchedulePreview, ScheduleReading, ScheduleStatus, ScheduledMemory, Shift, Signal,
  SignalTaken, Span, SunEvent, TabledDay, TabledHolidays, Telling, TimeSpec, Unit, WallTime, Weekday,
};
pub use tending::{Tending, TendingCounts, TendingLeft};
pub use wire::{
  ConsoleManifest, ConsoleWords, Cursor, EmbeddingHealth, ErrorCode, Event, EventsQuery, Health,
  KeptRecall, Labels, Object, Page, RecallHealth, RecallReport, RecallReportQuery, RecallState,
  RecallTimes, RerankerHealth, Role, SidebarSection, WireError, nullable,
};
