//! What every route shares: the error shape and its codes, a page, a cursor, health and an event.

use schemars::JsonSchema;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::NodeRef;

/// The caller's own metadata: names to values, neither read by the brain.
pub type Labels = std::collections::BTreeMap<String, String>;

/// A JSON object kept as the caller gave it.
pub type Object = serde_json::Map<String, Value>;

/// Every failure: its code and an English sentence saying what went wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WireError {
  /// The code, kebab-case.
  pub code: String,
  /// What went wrong.
  pub error: String,
  /// The nodes a `similar-node` refusal found.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub nodes: Vec<NodeRef>,
}

/// The codes the brain answers with, each with its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
  BadRequest,
  HolidaysUnknown,
  Unauthorized,
  Forbidden,
  NoRoute,
  NotFound,
  Conflict,
  SimilarNode,
  Gone,
  Failed,
}

impl ErrorCode {
  /// Every code, in the order of their statuses.
  pub const ALL: [ErrorCode; 10] = [
    Self::BadRequest,
    Self::HolidaysUnknown,
    Self::Unauthorized,
    Self::Forbidden,
    Self::NoRoute,
    Self::NotFound,
    Self::Conflict,
    Self::SimilarNode,
    Self::Gone,
    Self::Failed,
  ];

  /// The code as it crosses the wire.
  pub fn name(self) -> &'static str {
    match self {
      Self::BadRequest => "bad-request",
      Self::HolidaysUnknown => "holidays-unknown",
      Self::Unauthorized => "unauthorized",
      Self::Forbidden => "forbidden",
      Self::NoRoute => "no-route",
      Self::NotFound => "not-found",
      Self::Conflict => "conflict",
      Self::SimilarNode => "similar-node",
      Self::Gone => "gone",
      Self::Failed => "failed",
    }
  }

  /// The status it is answered with.
  pub fn status(self) -> u16 {
    match self {
      Self::BadRequest | Self::HolidaysUnknown => 400,
      Self::Unauthorized => 401,
      Self::Forbidden => 403,
      Self::NoRoute | Self::NotFound => 404,
      Self::Conflict | Self::SimilarNode => 409,
      Self::Gone => 410,
      Self::Failed => 500,
    }
  }

  /// When it is answered.
  pub fn meaning(self) -> &'static str {
    match self {
      Self::BadRequest => "the body, the query or a key is not the shape the route takes",
      Self::HolidaysUnknown => "a schedule reads the public holidays of a country none are known for",
      Self::Unauthorized => "the token is missing or wrong",
      Self::Forbidden => {
        "the console's token on a route the screen does not use, or without the role it needs"
      }
      Self::NoRoute => "no route answers this method and path",
      Self::NotFound => "nothing stands at the key the path names",
      Self::Conflict => "the member's state does not allow the change, which includes a row a holder keeps",
      Self::SimilarNode => "a node near the one a learning would make stands already",
      Self::Gone => "the stream was resumed from before the oldest event kept",
      Self::Failed => "the service failed",
    }
  }
}

/// One page of a list, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "{T}Page")]
pub struct Page<T> {
  pub items: Vec<T>,
  /// Whether anything stands past the last item.
  pub more: bool,
}

/// A page asked for by the last id seen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
  /// The last id seen; the page begins after it.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  /// How many items at most: 50 where none is given, at most 500.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// Whether the service can answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Health {
  pub ready: bool,
  /// Why it is not ready, or null.
  pub reason: Option<String>,
  pub version: String,
  /// The numbers the brain reads by. A client passes over a rule it does not know.
  #[serde(deserialize_with = "known_rules")]
  pub rules: crate::Rules,
  /// Each asked brain's count of its asks by words and of its misses.
  #[serde(default)]
  pub searches: Vec<crate::SearchCount>,
  /// The embedding model and what its vectors and asks came to; null where none is named.
  #[serde(default)]
  pub embedding: Option<EmbeddingHealth>,
  /// The reranker and what the recalls came to.
  #[serde(default)]
  pub reranker: RerankerHealth,
  /// How the recalls of the last quarter hour went; null from a brain that does not say.
  #[serde(default)]
  pub recall: Option<RecallHealth>,
}

/// The rules of a service that may be newer than this client: the ones it knows, the others left out.
fn known_rules<'de, D: Deserializer<'de>>(deserializer: D) -> Result<crate::Rules, D::Error> {
  let mut given = Value::deserialize(deserializer)?;
  let known = serde_json::to_value(crate::Rules::default()).map_err(D::Error::custom)?;
  keep_known(&mut given, &known);
  serde_json::from_value(given).map_err(D::Error::custom)
}

/// Drops from an object every key `known` lacks, and so within each object it holds.
fn keep_known(given: &mut Value, known: &Value) {
  let (Value::Object(given), Value::Object(known)) = (given, known) else {
    return;
  };
  given.retain(|key, _| known.contains_key(key));
  for (key, value) in given {
    keep_known(value, &known[key.as_str()]);
  }
}

/// What the recalls of the last quarter hour come to: the first of these that holds, `well` where none does or
/// fewer than five recalls ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RecallState {
  Well,
  /// More than a fifth ran past `recall_ms` or were answered short, a cut one's time being that up to the cut.
  Late,
  /// More than half of those with rows to rerank were not reranked.
  Unranked,
  /// More than half of those to search by meaning searched by words alone.
  WordsOnly,
}

/// The turns' and steps' recalls that ended in the last quarter hour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecallHealth {
  pub state: RecallState,
  pub recalls: i64,
  /// Those past `recall_ms` or answered short.
  pub late: i64,
  /// Those with rows a named reranker did not rank.
  pub unranked: i64,
  /// Those that were to search by meaning and searched by words alone.
  pub words_only: i64,
  /// The asks whose rows the reading after the answer judged.
  #[serde(default)]
  pub read: i64,
  /// Those it was to judge and did not: too many at once, or no question of it answered.
  #[serde(default)]
  pub unread: i64,
  /// The one that took the longest; null where none ended.
  pub longest: Option<RecallTimes>,
}

/// One recall's time, in milliseconds, whole and by stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecallTimes {
  pub total_ms: i64,
  /// Whether its caller left before it ended.
  pub cut: bool,
  pub reading_ms: i64,
  /// The wait for the words' vector left once the brain was read.
  pub embedding_ms: i64,
  pub ranking_ms: i64,
  pub choosing_ms: i64,
}

/// The span of kept recalls a report reads, in milliseconds since the epoch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecallReportQuery {
  /// The day before `until` where unsaid.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub since: Option<i64>,
  /// Now where unsaid.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub until: Option<i64>,
}

/// What the recalls kept in a span came to, times in milliseconds; a median is null where none was kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecallReport {
  pub since: i64,
  pub until: i64,
  pub recalls: i64,
  /// Those past `recall_ms`.
  pub over: i64,
  /// Those handed a short answer.
  pub short: i64,
  /// Those whose caller left before their answer.
  pub cut: i64,
  pub median_ms: Option<i64>,
  pub p95_ms: Option<i64>,
  pub max_ms: Option<i64>,
  pub reading_median_ms: Option<i64>,
  pub embedding_median_ms: Option<i64>,
  pub ranking_median_ms: Option<i64>,
  pub choosing_median_ms: Option<i64>,
  /// Of those with rows to rerank: all of them ranked, some and none.
  pub ranked_all: i64,
  pub ranked_some: i64,
  pub ranked_none: i64,
  /// The asks waiting now to be read after their answer.
  pub reads_waiting: i64,
  /// The slowest ten, slowest first.
  pub slowest: Vec<KeptRecall>,
}

/// One kept recall.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeptRecall {
  pub brain_id: i64,
  pub at: i64,
  /// `turn`, `step` or `shared`.
  pub purpose: String,
  pub total_ms: i64,
  pub reading_ms: i64,
  pub embedding_ms: i64,
  pub ranking_ms: i64,
  pub choosing_ms: i64,
  /// The rows the reranker was to score within the recall, and those it did.
  pub to_rank: i64,
  pub ranked: i64,
  /// Whether it searched by meaning; null where it was not to.
  pub by_meaning: Option<bool>,
  /// `whole`, `short`, `cut` or `failed`.
  pub outcome: String,
}

/// The reranker that ranks a recall's searched part again, and what the recalls since the service started came
/// to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RerankerHealth {
  /// The gateway's address; null where the configuration names no reranker.
  pub address: Option<String>,
  pub key_file: Option<String>,
  pub model: Option<String>,
  /// The recalls whose searched rows the reranker ranked.
  pub reranked_asks: i64,
  /// The recalls whose searched rows stood by the threshold alone.
  pub unreranked_asks: i64,
  /// Why the last ask of the reranker failed, or null.
  pub last_error: Option<String>,
}

/// The embedding model the brain searches by meaning with, and what its vectors and asks came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingHealth {
  pub address: String,
  pub key_file: String,
  pub model: String,
  pub dims: i64,
  pub batch: i64,
  /// The live rows holding a vector of the model.
  pub vectorised: i64,
  /// The live rows holding none, not counting those the model refused.
  pub lacking: i64,
  /// The live rows the model refused even cut to its fewest tokens, passed over until the model changes.
  pub rejected: i64,
  /// Where a text is cut, by the brain's conservative count of its tokens.
  pub max_tokens: i64,
  /// The instruction a query is embedded after; empty where none is.
  pub query_instruction: String,
  /// The asks since the service started that searched with vectors.
  pub vector_asks: i64,
  /// The asks since the service started that searched by words alone.
  pub word_asks: i64,
  /// The asks searched by words alone because the gateway gave no vectors.
  pub vector_skipped: i64,
  /// What the brain searches by now: `meaning`, or `words-only` while the gateway's answers say it does not
  /// know this model, the state in which a search asks the gateway nothing at all.
  pub searches_by: String,
  /// What the gateway's answer said about this model while it does not know it, or null while it knows it.
  pub unknown_model: Option<String>,
  /// Why the last ask of the gateway failed, or null.
  pub last_error: Option<String>,
}

/// One event: its number, its kind, when it happened and the member it is about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Event {
  pub id: i64,
  /// `<resource>.<change>`.
  pub kind: String,
  pub at: i64,
  /// The member as a GET answers it, or its key alone for a deletion.
  pub data: Value,
}

/// Which events to read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventsQuery {
  /// Comma-separated kinds.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub kinds: Option<String>,
  /// The last event number seen.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
  /// Only the events of members held under this scope.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub scope: Option<String>,
}

/// A field a merge patch may set, clear with null or leave out: absent is `None`, null `Some(None)`.
pub fn nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
  D: Deserializer<'de>,
  T: Deserialize<'de>,
{
  Option::<T>::deserialize(deserializer).map(Some)
}

/// A role a reader holds, as bmo-ui's console bundle contract names it: an administrator holds every role a
/// member holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Role {
  Administrator,
  Member,
}

impl Role {
  /// The role as the `Owner-Role` header and the manifest write it.
  pub fn name(self) -> &'static str {
    match self {
      Self::Administrator => "administrator",
      Self::Member => "member",
    }
  }

  /// The role a header names, or none where it names neither.
  pub fn named(name: &str) -> Option<Self> {
    [Self::Administrator, Self::Member].into_iter().find(|role| role.name() == name)
  }

  /// Whether a reader holding this role may open what needs `needed`.
  pub fn allows(self, needed: Self) -> bool {
    self == Self::Administrator || self == needed
  }
}

/// The section of a console's sidebar a bundle's entry stands in, as bmo-ui's console bundle contract names it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SidebarSection {
  /// Among the services an administrator runs the system with.
  Administration,
  /// Among the applications a reader works in.
  #[default]
  Application,
}

/// The console bundle's manifest, in the shape bmo-ui's `console-manifest` module states.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleManifest {
  /// The bundle's name, in kebab-case: its words' namespace.
  pub name: String,
  /// The key, in the bundle's words, of the name a console's menu gives the screen.
  pub title: String,
  /// The icon drawn beside that name.
  pub icon: String,
  /// The section of a console's sidebar the screen's entry stands in, `application` where none is named.
  #[serde(default)]
  pub sidebar_section: SidebarSection,
  /// The path the bundle's screens stand under.
  pub screen_path: String,
  /// The service's name, which a console relays it under.
  pub service_name: String,
  /// The version of bmo-ui the bundle was built on, as the bundle build wrote it beside the module.
  pub layer: String,
  /// What of bmo-ui the bundle uses, each module it imports with the names it imports of it, as the bundle build wrote
  /// it beside the module; a console attaches a bundle built on another release by it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub layer_uses: Option<std::collections::BTreeMap<String, Vec<String>>>,
  /// The path the module is answered at.
  pub bundle: String,
  /// The path the stylesheet is answered at, where the bundle has one.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub stylesheet: Option<String>,
  /// The path the words are answered at.
  pub words: String,
  /// The path every call the screen makes stands under.
  pub api_prefix: String,
  /// The least role a reader holds to open the screen.
  pub role: Role,
  /// Whether every call the screen makes needs the reader's owner key.
  pub owner_key: bool,
  /// Whether the screen reads the event stream through the console.
  pub events: bool,
  /// Whether the screen opens a WebSocket through the console.
  pub websocket: bool,
  /// The event kinds a console may raise as a notice to a reader not on the screen.
  pub push_kinds: Vec<String>,
  /// The other services the screen calls through the console, each by the service name its own manifest gives it.
  #[serde(default)]
  pub calls: Vec<String>,
}

/// The console bundle's words: each locale's tree under the locale's code.
pub type ConsoleWords = std::collections::BTreeMap<String, Value>;
