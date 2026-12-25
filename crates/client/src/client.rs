//! The client: one method for each route, behind the brain's token.

use std::sync::atomic::{AtomicBool, Ordering};

use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Client, Method, RequestBuilder, StatusCode, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::tending::Tending;
use crate::wire::{Event, EventsQuery, Health, Page, RecallReport, RecallReportQuery, WireError};
use crate::{
  AddressedPerson, Anchor, AnchorBody, AnchorRemoved, Brain, BrainsQuery, Confirmations, ConflictCandidate,
  ConflictsQuery, ConflictsSettled, Consolidated, ConsolidationQuery, ConsolidationState, Declaration,
  Declared, DuplicateCandidate, DuplicatesQuery, ExportQuery, Fold, Folded, Hits, Holder, HoldersQuery,
  Injected, Layer, LayerChange, LayersQuery, Learned, Learning, MemoriesQuery, Memory, MemoryFix,
  MemoryMerge, MemoryMove, MemoryVersion, MissesQuery, NewBrain, NewLayer, NewMemory, NewNode, NewSubject,
  NodeLinking, Occurrence, OrgTopic, OrgTopicsQuery, OrgUnitQuery, PairsApart, PeopleQuery, PersonJoin,
  PersonJoined, PersonaQuery, Phrasing, PhrasingQuery, Recall, RecallAsk, Recorded, RemovalCounts, Removed,
  Restoration, RoomMove, RoomMoved, SearchMiss, SharedRecallAsk, SharedRoomQuery, SharedSimilarAsk,
  SheetQuery, SignalTaken, Similar, SimilarAsk, Subject, SubjectChange, SubjectsQuery, TalliesQuery, Tally,
  TypeCount, TypesQuery, UnconsolidatedEpisode, UnconsolidatedQuery, UnlinkQuery, WithdrawalCounts,
  Withdrawn,
};
use crate::{
  Cursor, HolidayYear, ScheduleChange, SchedulePreview, ScheduleReading, ScheduleStatus, ScheduledMemory,
  TabledHolidays,
};

/// Whether the retry under the old token has been said once in this process.
static RETRY_SAID: AtomicBool = AtomicBool::new(false);

/// What a call came to short of the route's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientFailure {
  /// The service answered with a failure: its status, and its error shape where it gave one.
  Answered {
    status: u16,
    answer: Option<WireError>,
  },
  /// Nothing answered.
  Unreachable(String),
  /// The service answered in a shape the route does not give.
  Unreadable(String),
}

impl std::fmt::Display for ClientFailure {
  fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::Answered {
        status,
        answer: Some(answer),
      } => write!(out, "the brain answered {status} {}: {}", answer.code, answer.error),
      Self::Answered {
        status,
        answer: None,
      } => write!(out, "the brain answered {status}"),
      Self::Unreachable(why) => write!(out, "the brain did not answer: {why}"),
      Self::Unreadable(why) => write!(out, "the brain's answer did not read: {why}"),
    }
  }
}

impl std::error::Error for ClientFailure {}

/// What a call answers.
pub type Answer<T> = Result<T, ClientFailure>;

/// The brain at one base address.
#[derive(Debug, Clone)]
pub struct BrainClient {
  http: Client,
  base: Url,
  token: String,
  fallback: Option<String>,
}

impl BrainClient {
  /// The brain whose routes stand at `base`, called with `token`; `None` where the address does not read.
  pub fn new(base: &str, token: impl Into<String>) -> Result<Self, String> {
    let base = Url::parse(base).map_err(|why| format!("{base} is no address: {why}"))?;
    if base.cannot_be_a_base() {
      return Err(format!("{base} is no base address"));
    }
    // The road is the base's: the brain's socket where one answers beside the port of its address on
    // this machine, the address itself everywhere else.
    let http = bmo_app_transport::apply(Client::builder(), base.as_str())
      .build()
      .map_err(|why| format!("no HTTP client: {why}"))?;
    Ok(Self {
      http,
      base,
      token: token.into(),
      fallback: None,
    })
  }

  /// The same brain called once more under `token` where it refuses the first with 401 or 403: the old token a
  /// release that takes no key knows. Nothing is retried a second time, and where none is named a refusal stands.
  pub fn with_fallback(mut self, token: Option<String>) -> Self {
    self.fallback = token.filter(|token| !token.is_empty());
    self
  }

  /// The same brain called through another HTTP client, such as one with a timeout of its own.
  pub fn with_http(mut self, http: Client) -> Self {
    self.http = http;
    self
  }

  fn url(&self, segments: &[&str]) -> Url {
    let mut url = self.base.clone();
    {
      let mut path = url.path_segments_mut().expect("the base address takes segments");
      path.pop_if_empty();
      path.extend(segments);
    }
    url
  }

  fn request(&self, method: Method, segments: &[&str]) -> RequestBuilder {
    self.http.request(method, self.url(segments)).bearer_auth(&self.token)
  }

  async fn answered<T: DeserializeOwned>(&self, request: RequestBuilder) -> Answer<T> {
    let answer = self.sent(request).await?;
    let bytes = answer.bytes().await.map_err(|why| ClientFailure::Unreadable(why.to_string()))?;
    serde_json::from_slice(&bytes).map_err(|why| ClientFailure::Unreadable(why.to_string()))
  }

  /// The request sent under the token; where the brain refuses it with 401 or 403 and an old token is named, the
  /// same request once more under that one, whose answer then stands.
  async fn sent(&self, request: RequestBuilder) -> Answer<reqwest::Response> {
    let unreached = |why: reqwest::Error| ClientFailure::Unreachable(why.to_string());
    let first = request.build().map_err(unreached)?;
    // A body that cannot be replayed is sent once, as a stream is.
    let again = self.fallback.as_ref().and_then(|old| {
      let mut again = first.try_clone()?;
      let mut bearer = HeaderValue::try_from(format!("Bearer {old}")).ok()?;
      bearer.set_sensitive(true);
      again.headers_mut().insert(AUTHORIZATION, bearer);
      Some(again)
    });
    let mut answer = self.http.execute(first).await.map_err(unreached)?;
    if let Some(again) = again
      && matches!(answer.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
    {
      if !RETRY_SAID.swap(true, Ordering::Relaxed) {
        eprintln!("the brain refused the key; the call is made once more under the old token");
      }
      answer = self.http.execute(again).await.map_err(unreached)?;
    }
    let status = answer.status();
    if status.is_success() {
      return Ok(answer);
    }
    let body = answer.bytes().await.unwrap_or_default();
    Err(ClientFailure::Answered {
      status: status.as_u16(),
      answer: serde_json::from_slice(&body).ok(),
    })
  }

  fn get<Q: Serialize>(&self, segments: &[&str], query: &Q) -> RequestBuilder {
    self.request(Method::GET, segments).query(query)
  }

  fn send<B: Serialize>(&self, method: Method, segments: &[&str], body: &B) -> RequestBuilder {
    self.request(method, segments).json(body)
  }

  /// `GET /health`
  pub async fn health(&self) -> Answer<Health> {
    self.answered(self.request(Method::GET, &["health"])).await
  }

  /// `GET /recall-times`
  pub async fn recall_times(&self, query: &RecallReportQuery) -> Answer<RecallReport> {
    self.answered(self.get(&["recall-times"], query)).await
  }

  /// `GET /events`, as a page.
  pub async fn events(&self, query: &EventsQuery) -> Answer<Page<Event>> {
    let request = self.get(&["events"], query).header(reqwest::header::ACCEPT, "application/json");
    self.answered(request).await
  }
}

impl BrainClient {
  async fn bytes(&self, request: RequestBuilder) -> Answer<Vec<u8>> {
    let answer = self.sent(request).await?;
    let bytes = answer.bytes().await.map_err(|why| ClientFailure::Unreadable(why.to_string()))?;
    Ok(bytes.to_vec())
  }

  async fn words(&self, request: RequestBuilder) -> Answer<String> {
    let answer = self.sent(request).await?;
    answer.text().await.map_err(|why| ClientFailure::Unreadable(why.to_string()))
  }

  /// `GET /brains`
  pub async fn brains(&self, query: &BrainsQuery) -> Answer<Page<Brain>> {
    self.answered(self.get(&["brains"], query)).await
  }

  /// `POST /brains`
  pub async fn brain_add(&self, body: &NewBrain) -> Answer<Brain> {
    self.answered(self.send(Method::POST, &["brains"], body)).await
  }

  /// `GET /org-topics`
  pub async fn org_topics(&self, query: &OrgTopicsQuery) -> Answer<Vec<OrgTopic>> {
    self.answered(self.get(&["org-topics"], query)).await
  }

  /// `GET /brains/{brainId}`
  pub async fn brain(&self, brain_id: i64) -> Answer<Brain> {
    self.answered(self.request(Method::GET, &["brains", &brain_id.to_string()])).await
  }

  /// `DELETE /brains/{brainId}`
  pub async fn brain_let_go(&self, brain_id: i64) -> Answer<Brain> {
    self.answered(self.request(Method::DELETE, &["brains", &brain_id.to_string()])).await
  }

  /// `GET /accounts/{accountKey}/removal`
  pub async fn account_removal(&self, account_key: &str) -> Answer<RemovalCounts> {
    self.answered(self.request(Method::GET, &["accounts", account_key, "removal"])).await
  }

  /// `DELETE /accounts/{accountKey}`
  pub async fn account_remove(&self, account_key: &str) -> Answer<Removed> {
    self.answered(self.request(Method::DELETE, &["accounts", account_key])).await
  }

  /// `GET /org-units/{unitKey}/removal`
  pub async fn org_unit_removal(&self, unit_key: &str, company_key: &str) -> Answer<RemovalCounts> {
    let query = OrgUnitQuery {
      company: company_key.to_owned(),
    };
    self.answered(self.get(&["org-units", unit_key, "removal"], &query)).await
  }

  /// `DELETE /org-units/{unitKey}`
  pub async fn org_unit_remove(&self, unit_key: &str, company_key: &str) -> Answer<Removed> {
    let query = OrgUnitQuery {
      company: company_key.to_owned(),
    };
    self
      .answered(self.request(Method::DELETE, &["org-units", unit_key]).query(&query))
      .await
  }

  /// `POST /room-moves`
  pub async fn room_move(&self, body: &RoomMove) -> Answer<RoomMoved> {
    self.answered(self.send(Method::POST, &["room-moves"], body)).await
  }

  /// `POST /person-joins`
  pub async fn person_join(&self, body: &PersonJoin) -> Answer<PersonJoined> {
    self.answered(self.send(Method::POST, &["person-joins"], body)).await
  }

  /// `POST /declarations`
  pub async fn declare(&self, body: &Declaration) -> Answer<Declared> {
    self.answered(self.send(Method::POST, &["declarations"], body)).await
  }

  /// `GET /declarations`
  pub async fn holders(&self, query: &HoldersQuery) -> Answer<Page<Holder>> {
    self.answered(self.get(&["declarations"], query)).await
  }

  /// `GET /holders/{holderKey}/removal`
  pub async fn holder_removal(&self, holder_key: &str) -> Answer<WithdrawalCounts> {
    self.answered(self.request(Method::GET, &["holders", holder_key, "removal"])).await
  }

  /// `DELETE /holders/{holderKey}`
  pub async fn holder_withdraw(&self, holder_key: &str) -> Answer<Withdrawn> {
    self.answered(self.request(Method::DELETE, &["holders", holder_key])).await
  }

  /// `GET /brains/{brainId}/subjects`
  pub async fn subjects(&self, brain_id: i64, query: &SubjectsQuery) -> Answer<Page<Subject>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "subjects"], query)).await
  }

  /// `POST /brains/{brainId}/subjects`
  pub async fn subject_add(&self, brain_id: i64, body: &NewSubject) -> Answer<Subject> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "subjects"], body))
      .await
  }

  /// `GET /brains/{brainId}/subjects/{subjectId}`
  pub async fn subject(&self, brain_id: i64, subject_id: i64) -> Answer<Subject> {
    let path = ["brains", &brain_id.to_string(), "subjects", &subject_id.to_string()];
    self.answered(self.request(Method::GET, &path)).await
  }

  /// `PATCH /brains/{brainId}/subjects/{subjectId}`
  pub async fn subject_change(
    &self,
    brain_id: i64,
    subject_id: i64,
    body: &SubjectChange,
  ) -> Answer<Subject> {
    let path = ["brains", &brain_id.to_string(), "subjects", &subject_id.to_string()];
    self.answered(self.send(Method::PATCH, &path, body)).await
  }

  /// `GET /brains/{brainId}/subjects/{subjectId}/sheet`
  pub async fn sheet(&self, brain_id: i64, subject_id: i64, query: &SheetQuery) -> Answer<String> {
    let path = ["brains", &brain_id.to_string(), "subjects", &subject_id.to_string(), "sheet"];
    self.words(self.get(&path, query)).await
  }

  /// `GET /brains/{brainId}/people`
  pub async fn people(&self, brain_id: i64, query: &PeopleQuery) -> Answer<Vec<AddressedPerson>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "people"], query)).await
  }

  /// `GET /brains/{brainId}/layers`
  pub async fn layers(&self, brain_id: i64, query: &LayersQuery) -> Answer<Page<Layer>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "layers"], query)).await
  }

  /// `POST /brains/{brainId}/layers`
  pub async fn layer_add(&self, brain_id: i64, body: &NewLayer) -> Answer<Layer> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "layers"], body))
      .await
  }

  /// `GET /brains/{brainId}/layers/{layerId}`
  pub async fn layer(&self, brain_id: i64, layer_id: i64) -> Answer<Layer> {
    let path = ["brains", &brain_id.to_string(), "layers", &layer_id.to_string()];
    self.answered(self.request(Method::GET, &path)).await
  }

  /// `PATCH /brains/{brainId}/layers/{layerId}`
  pub async fn layer_change(&self, brain_id: i64, layer_id: i64, body: &LayerChange) -> Answer<Layer> {
    let path = ["brains", &brain_id.to_string(), "layers", &layer_id.to_string()];
    self.answered(self.send(Method::PATCH, &path, body)).await
  }

  /// `GET /brains/{brainId}/memories`
  pub async fn memories(&self, brain_id: i64, query: &MemoriesQuery) -> Answer<Page<Memory>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "memories"], query)).await
  }

  /// `GET /brains/{brainId}/shared/memories`
  pub async fn shared_memories(
    &self,
    brain_id: i64,
    query: &MemoriesQuery,
    room: &SharedRoomQuery,
  ) -> Answer<Page<Memory>> {
    let path = ["brains", &brain_id.to_string(), "shared", "memories"];
    self.answered(self.request(Method::GET, &path).query(query).query(room)).await
  }

  /// `POST /brains/{brainId}/memories`
  pub async fn memory_add(&self, brain_id: i64, body: &NewMemory) -> Answer<Memory> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "memories"], body))
      .await
  }

  /// `POST /brains/{brainId}/nodes`
  pub async fn node_add(&self, brain_id: i64, body: &NewNode) -> Answer<Memory> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "nodes"], body))
      .await
  }

  /// `GET /brains/{brainId}/nodes/{nodeId}/phrasings`
  pub async fn phrasings(&self, brain_id: i64, node_id: i64) -> Answer<Vec<String>> {
    let path = ["brains", &brain_id.to_string(), "nodes", &node_id.to_string(), "phrasings"];
    self.answered(self.request(Method::GET, &path)).await
  }

  /// `POST /brains/{brainId}/nodes/{nodeId}/phrasings`
  pub async fn phrasing_add(&self, brain_id: i64, node_id: i64, body: &Phrasing) -> Answer<Vec<String>> {
    let path = ["brains", &brain_id.to_string(), "nodes", &node_id.to_string(), "phrasings"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `DELETE /brains/{brainId}/nodes/{nodeId}/phrasings`
  pub async fn phrasing_remove(
    &self,
    brain_id: i64,
    node_id: i64,
    query: &PhrasingQuery,
  ) -> Answer<Vec<String>> {
    let path = ["brains", &brain_id.to_string(), "nodes", &node_id.to_string(), "phrasings"];
    self.answered(self.request(Method::DELETE, &path).query(query)).await
  }

  /// `POST /brains/{brainId}/memories/{memoryId}/nodes`
  pub async fn node_link(&self, brain_id: i64, memory_id: i64, body: &NodeLinking) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "nodes"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `DELETE /brains/{brainId}/memories/{memoryId}/nodes/{nodeId}`
  pub async fn node_unlink(
    &self,
    brain_id: i64,
    memory_id: i64,
    node_id: i64,
    query: &UnlinkQuery,
  ) -> Answer<Memory> {
    let (brain, memory, node) = (brain_id.to_string(), memory_id.to_string(), node_id.to_string());
    let path = ["brains", &brain, "memories", &memory, "nodes", &node];
    self.answered(self.request(Method::DELETE, &path).query(query)).await
  }

  /// `GET /brains/{brainId}/memories/{memoryId}`
  pub async fn memory(&self, brain_id: i64, memory_id: i64) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string()];
    self.answered(self.request(Method::GET, &path)).await
  }

  /// `POST /brains/{brainId}/memories/{memoryId}/versions`
  pub async fn memory_version(
    &self,
    brain_id: i64,
    memory_id: i64,
    body: &MemoryVersion,
  ) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "versions"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `POST /brains/{brainId}/merges`
  pub async fn memory_merge(&self, brain_id: i64, body: &MemoryMerge) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "merges"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `PATCH /brains/{brainId}/memories/{memoryId}`
  pub async fn memory_move(&self, brain_id: i64, memory_id: i64, body: &MemoryMove) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string()];
    self.answered(self.send(Method::PATCH, &path, body)).await
  }

  /// `GET /brains/{brainId}/schedules`
  pub async fn schedules(&self, brain_id: i64, cursor: &Cursor) -> Answer<Page<ScheduledMemory>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "schedules"], cursor)).await
  }

  /// `GET /brains/{brainId}/memories/{memoryId}/schedule`
  pub async fn schedule_status(&self, brain_id: i64, memory_id: i64) -> Answer<ScheduleStatus> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "schedule"];
    self.answered(self.request(Method::GET, &path)).await
  }

  /// `PATCH /brains/{brainId}/memories/{memoryId}/schedule`
  pub async fn schedule_change(
    &self,
    brain_id: i64,
    memory_id: i64,
    body: &ScheduleChange,
  ) -> Answer<ScheduleStatus> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "schedule"];
    self.answered(self.send(Method::PATCH, &path, body)).await
  }

  /// `POST /schedule-previews`
  pub async fn schedule_preview(&self, body: &SchedulePreview) -> Answer<ScheduleReading> {
    self.answered(self.send(Method::POST, &["schedule-previews"], body)).await
  }

  /// `PUT /holidays/{country}/{year}`
  pub async fn holidays_put(&self, country: &str, year: i32, body: &TabledHolidays) -> Answer<HolidayYear> {
    let path = ["holidays", country, &year.to_string()];
    self.answered(self.send(Method::PUT, &path, body)).await
  }

  /// `POST /signals`
  pub async fn signal(&self, body: &Occurrence) -> Answer<SignalTaken> {
    self.answered(self.send(Method::POST, &["signals"], body)).await
  }

  /// `PUT /anchors/{unit}/{key}`
  pub async fn anchor_put(&self, unit: &str, key: &str, body: &AnchorBody) -> Answer<Anchor> {
    self.answered(self.send(Method::PUT, &["anchors", unit, key], body)).await
  }

  /// `DELETE /anchors/{unit}/{key}`
  pub async fn anchor_delete(&self, unit: &str, key: &str) -> Answer<AnchorRemoved> {
    self.answered(self.request(Method::DELETE, &["anchors", unit, key])).await
  }

  /// `POST /brains/{brainId}/memories/{memoryId}/restorations`
  pub async fn memory_restore(&self, brain_id: i64, memory_id: i64, body: &Restoration) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "restorations"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `PUT /brains/{brainId}/memories/{memoryId}/fixed`
  pub async fn memory_fix(&self, brain_id: i64, memory_id: i64, body: &MemoryFix) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "fixed"];
    self.answered(self.send(Method::PUT, &path, body)).await
  }

  /// `DELETE /brains/{brainId}/memories/{memoryId}/fixed`, which the console alone is answered.
  pub async fn memory_unfix(&self, brain_id: i64, memory_id: i64) -> Answer<Memory> {
    let path = ["brains", &brain_id.to_string(), "memories", &memory_id.to_string(), "fixed"];
    self.answered(self.request(Method::DELETE, &path)).await
  }

  /// `GET /brains/{brainId}/lineages/{lineageId}`
  pub async fn lineage(&self, brain_id: i64, lineage_id: i64) -> Answer<Vec<Memory>> {
    let path = ["brains", &brain_id.to_string(), "lineages", &lineage_id.to_string()];
    self.answered(self.request(Method::GET, &path)).await
  }

  /// `POST /brains/{brainId}/hits`
  pub async fn hits_record(&self, brain_id: i64, body: &Hits) -> Answer<Recorded> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "hits"], body))
      .await
  }

  /// `POST /brains/{brainId}/confirmations`
  pub async fn confirmations_record(&self, brain_id: i64, body: &Confirmations) -> Answer<Recorded> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "confirmations"], body))
      .await
  }

  /// `GET /brains/{brainId}/types`
  pub async fn types(&self, brain_id: i64, query: &TypesQuery) -> Answer<Page<TypeCount>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "types"], query)).await
  }

  /// `GET /brains/{brainId}/tallies`
  pub async fn tallies(&self, brain_id: i64, query: &TalliesQuery) -> Answer<Vec<Tally>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "tallies"], query)).await
  }

  /// `POST /brains/{brainId}/recall`
  pub async fn recall(&self, brain_id: i64, body: &RecallAsk) -> Answer<Recall> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "recall"], body))
      .await
  }

  /// `POST /brains/{brainId}/folds`
  pub async fn fold(&self, brain_id: i64, body: &Fold) -> Answer<Folded> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "folds"], body))
      .await
  }

  /// `GET /brains/{brainId}/persona`
  pub async fn persona(&self, brain_id: i64, query: &PersonaQuery) -> Answer<String> {
    self.words(self.get(&["brains", &brain_id.to_string(), "persona"], query)).await
  }

  /// `GET /brains/{brainId}/export`
  pub async fn export(&self, brain_id: i64, query: &ExportQuery) -> Answer<Vec<u8>> {
    self.bytes(self.get(&["brains", &brain_id.to_string(), "export"], query)).await
  }

  /// `POST /brains/{brainId}/injections`
  pub async fn inject(&self, brain_id: i64, file: Vec<u8>) -> Answer<Injected> {
    let request = self
      .request(Method::POST, &["brains", &brain_id.to_string(), "injections"])
      .header(reqwest::header::CONTENT_TYPE, "application/vnd.sqlite3")
      .body(file);
    self.answered(request).await
  }

  /// `POST /brains/{brainId}/learnings`
  pub async fn learn(&self, brain_id: i64, body: &Learning) -> Answer<Learned> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "learnings"], body))
      .await
  }

  /// `POST /brains/{brainId}/shared/recall`
  pub async fn shared_recall(&self, brain_id: i64, body: &SharedRecallAsk) -> Answer<Recall> {
    let path = ["brains", &brain_id.to_string(), "shared", "recall"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `POST /brains/{brainId}/shared/similar`
  pub async fn shared_similar(&self, brain_id: i64, body: &SharedSimilarAsk) -> Answer<Vec<Memory>> {
    let path = ["brains", &brain_id.to_string(), "shared", "similar"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `POST /brains/{brainId}/similar`
  pub async fn similar(&self, brain_id: i64, body: &SimilarAsk) -> Answer<Similar> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "similar"], body))
      .await
  }

  /// `GET /brains/{brainId}/unconsolidated`
  pub async fn unconsolidated(
    &self,
    brain_id: i64,
    query: &UnconsolidatedQuery,
  ) -> Answer<Vec<UnconsolidatedEpisode>> {
    self
      .answered(self.get(&["brains", &brain_id.to_string(), "unconsolidated"], query))
      .await
  }

  /// `POST /brains/{brainId}/tending`
  pub async fn tend(&self, brain_id: i64) -> Answer<Tending> {
    self
      .answered(self.request(Method::POST, &["brains", &brain_id.to_string(), "tending"]))
      .await
  }

  /// `GET /brains/{brainId}/tending`
  pub async fn tending(&self, brain_id: i64) -> Answer<Tending> {
    self
      .answered(self.request(Method::GET, &["brains", &brain_id.to_string(), "tending"]))
      .await
  }

  /// `GET /brains/{brainId}/consolidation`
  pub async fn consolidation(&self, brain_id: i64) -> Answer<ConsolidationState> {
    self
      .answered(self.request(Method::GET, &["brains", &brain_id.to_string(), "consolidation"]))
      .await
  }

  /// `GET /brains/{brainId}/consolidation`, asked with the moment the rows written after it are counted from.
  pub async fn consolidation_since(
    &self,
    brain_id: i64,
    query: &ConsolidationQuery,
  ) -> Answer<ConsolidationState> {
    self
      .answered(self.get(&["brains", &brain_id.to_string(), "consolidation"], query))
      .await
  }

  /// `POST /brains/{brainId}/duplicates/apart`
  pub async fn duplicates_apart(&self, brain_id: i64, body: &PairsApart) -> Answer<Recorded> {
    let path = ["brains", &brain_id.to_string(), "duplicates", "apart"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `GET /brains/{brainId}/duplicates`
  pub async fn duplicates(
    &self,
    brain_id: i64,
    query: &DuplicatesQuery,
  ) -> Answer<Vec<DuplicateCandidate>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "duplicates"], query)).await
  }

  /// `GET /brains/{brainId}/conflicts`
  pub async fn conflicts(&self, brain_id: i64, query: &ConflictsQuery) -> Answer<Vec<ConflictCandidate>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "conflicts"], query)).await
  }

  /// `POST /brains/{brainId}/conflicts/settled`
  pub async fn conflicts_settled(&self, brain_id: i64, body: &ConflictsSettled) -> Answer<Recorded> {
    let path = ["brains", &brain_id.to_string(), "conflicts", "settled"];
    self.answered(self.send(Method::POST, &path, body)).await
  }

  /// `GET /brains/{brainId}/misses`
  pub async fn misses(&self, brain_id: i64, query: &MissesQuery) -> Answer<Page<SearchMiss>> {
    self.answered(self.get(&["brains", &brain_id.to_string(), "misses"], query)).await
  }

  /// `POST /brains/{brainId}/consolidated`
  pub async fn consolidated(&self, brain_id: i64, body: &Consolidated) -> Answer<Recorded> {
    self
      .answered(self.send(Method::POST, &["brains", &brain_id.to_string(), "consolidated"], body))
      .await
  }

  /// `GET /discipline`
  pub async fn discipline(&self) -> Answer<String> {
    self.words(self.request(Method::GET, &["discipline"])).await
  }
}
