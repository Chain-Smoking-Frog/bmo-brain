//! The brain's OpenAPI document, `docs/openapi.json`: every route docs/boundary-api.md states, with its
//! parameters, its body, its answers and the codes it can give, the bodies' schemas generated from the
//! client's own types, the events it publishes, and the harness plugin's tools from the table the MCP server
//! lists.

use std::collections::BTreeMap;

use bmo_brain_client::{AddressedPerson, OrgUnitQuery, RemovalCounts, Removed};
use bmo_brain_client::{
  Anchor, AnchorBody, AnchorRemoved, Brain, BrainsQuery, Confirmations, ErrorCode, Event, EventsQuery,
  ExportQuery, Fold, Folded, Health, Hits, Injected, Layer, LayerChange, LayersQuery, MemoriesQuery,
  Memory, MemoryMerge, MemoryMove, MemoryVersion, NewBrain, NewLayer, NewMemory, NewNode, NewSubject,
  NodeLinking, Occurrence, OrgTopic, OrgTopicsQuery, Page, PeopleQuery, PersonaQuery, Phrasing,
  PhrasingQuery, Recall, RecallAsk, RecallReport, RecallReportQuery, Recorded, SheetQuery, SignalTaken,
  Similar, Subject, SubjectChange, SubjectsQuery, TypeCount, TypesQuery, UnlinkQuery, WireError,
};
use bmo_brain_client::{
  ConflictCandidate, ConflictsQuery, ConflictsSettled, ConsoleManifest, ConsoleWords, Consolidated,
  ConsolidationQuery, ConsolidationState, DuplicateCandidate, DuplicatesQuery, Learned, Learning,
  MissesQuery, PairsApart, Restoration, SearchMiss, SharedRecallAsk, SharedRoomQuery, SharedSimilarAsk,
  SimilarAsk, TalliesQuery, Tally, Tending, UnconsolidatedEpisode, UnconsolidatedQuery,
};
use bmo_brain_client::{
  Cursor, HolidayYear, ScheduleChange, SchedulePreview, ScheduleReading, ScheduleStatus, ScheduledMemory,
  TabledHolidays,
};
use bmo_brain_client::{Declaration, Declared, Holder, HoldersQuery, WithdrawalCounts, Withdrawn};
use bmo_brain_client::{MemoryFix, PersonJoin, PersonJoined, RoomMove, RoomMoved};
use schemars::generate::{SchemaGenerator, SchemaSettings};
use schemars::{JsonSchema, Schema};
use serde_json::{Map, Value, json};

use crate::api::console;
use crate::mcp::tools;

/// Where the schemas the routes refer to stand in the document.
const SCHEMAS: &str = "/components/schemas";

const DESCRIPTION: &str = "An agent's long-term memory as a service. The service keeps many brains, each an \
  account's and one agent's: subjects (what a memory is about, found by type and key), layers (the table of \
  contents) and memories, one row a version, superseded and invalidated but never deleted. A turn asks recall for \
  a block under a token budget; a persona is rendered as the same bytes until a piece changes; a brain moves in and \
  out as a brain file. A memory may hold a schedule, for which the brain wakes its agent. Bodies are JSON with camelCase keys, times are epoch \
  milliseconds, lists are pages of items and more, and every failure is the error shape with its status. The \
  harness plugin's tools, each a thin call of one route, are stated under x-tools.";

const ENTRY: &str = "A harness finds or makes its brain with brain_brains and brain_brain_add, reads what a turn \
  should know with brain_recall, and writes what it learns with brain_memory_write and brain_memory_version.";

/// The events the brain publishes.
pub const EVENTS: [&str; 9] = [
  "brain.created",
  "brain.deleted",
  "brain.injected",
  "subject.created",
  "subject.changed",
  "layer.changed",
  "memory.written",
  "memory.moved",
  "memory.marked",
];

/// One route as the document states it; what it leaves unsaid it has none of.
#[derive(Default)]
struct Route {
  method: &'static str,
  path: &'static str,
  id: &'static str,
  tag: &'static str,
  summary: &'static str,
  parameters: Vec<Value>,
  body: Option<Schema>,
  /// A request body that is not JSON: its media type.
  raw_body: Option<&'static str>,
  /// The success answers, each by its status: the content by media type, or none.
  answers: Vec<(u16, Option<Value>)>,
  /// The codes beside `unauthorized` the route can answer.
  codes: Vec<ErrorCode>,
}

impl Route {
  fn operation(self, error: &Schema) -> Value {
    let mut codes = vec![ErrorCode::Unauthorized, ErrorCode::Forbidden];
    codes.extend(self.codes);
    codes.sort_by_key(|code| ErrorCode::ALL.iter().position(|all| all == code));
    codes.dedup();
    let mut statuses: BTreeMap<u16, Vec<ErrorCode>> = BTreeMap::new();
    for &code in &codes {
      statuses.entry(code.status()).or_default().push(code);
    }
    let mut responses = Map::new();
    for (status, content) in self.answers {
      let description = match status {
        201 => "Created.",
        204 => "Done; no content.",
        _ => "Answered.",
      };
      let mut answer = json!({ "description": description });
      if let Some(content) = content {
        answer["content"] = content;
      }
      responses.insert(status.to_string(), answer);
    }
    for (status, codes) in statuses {
      let answer = match codes.as_slice() {
        [code] => json!({ "$ref": format!("#/components/responses/{}", response_name(*code)) }),
        _ => answered(error, &codes),
      };
      responses.insert(status.to_string(), answer);
    }
    let mut operation = json!({
      "operationId": self.id,
      "tags": [self.tag],
      "summary": self.summary,
      "responses": responses,
      "x-codes": codes.iter().map(|code| code.name()).collect::<Vec<_>>(),
      "x-console": console::reach(self.method, self.path).name(),
    });
    if console::console_only(self.method, self.path) {
      operation["x-console-only"] = json!(true);
    }
    if !self.parameters.is_empty() {
      operation["parameters"] = self.parameters.into();
    }
    if let Some(body) = self.body {
      operation["requestBody"] = json!({
        "required": true,
        "content": { "application/json": { "schema": body } },
      });
    }
    if let Some(media) = self.raw_body {
      operation["requestBody"] = json!({
        "required": true,
        "content": { media: { "schema": { "type": "string", "format": "binary" } } },
      });
    }
    operation
  }
}

/// An answer in the error shape with one of these codes, all answered with one status.
fn answered(error: &Schema, codes: &[ErrorCode]) -> Value {
  let meaning = |code: ErrorCode| format!("`{}`: {}", code.name(), code.meaning());
  let description = match codes {
    [code] => meaning(*code),
    _ => codes.iter().map(|&code| format!("- {}", meaning(code))).collect::<Vec<_>>().join("\n"),
  };
  json!({
    "description": description,
    "content": { "application/json": { "schema": error } },
  })
}

fn response_name(code: ErrorCode) -> String {
  format!("{code:?}")
}

fn json_answer<Answer: JsonSchema>(generator: &mut SchemaGenerator) -> Option<Value> {
  Some(json!({ "application/json": { "schema": generator.subschema_for::<Answer>() } }))
}

/// One path parameter: a member's id.
fn id(generator: &mut SchemaGenerator, name: &str) -> Value {
  json!({ "name": name, "in": "path", "required": true, "schema": generator.subschema_for::<i64>() })
}

/// One path parameter: a key the caller names.
fn named(generator: &mut SchemaGenerator, name: &str) -> Value {
  json!({ "name": name, "in": "path", "required": true, "schema": generator.subschema_for::<String>() })
}

/// The query parameters of a query type, each property one parameter, required as the type requires it.
fn query<Query: JsonSchema>(generator: &mut SchemaGenerator) -> Vec<Value> {
  let schema = Query::json_schema(generator).to_value();
  let required: Vec<&str> = schema["required"]
    .as_array()
    .map(|names| names.iter().filter_map(Value::as_str).collect())
    .unwrap_or_default();
  let Some(properties) = schema["properties"].as_object() else {
    return Vec::new();
  };
  properties
    .iter()
    .map(|(name, property)| {
      let mut parameter = json!({
        "name": name,
        "in": "query",
        "required": required.contains(&name.as_str()),
        "schema": property,
      });
      if let Some(description) = property.get("description") {
        parameter["description"] = description.clone();
      }
      parameter
    })
    .collect()
}

fn body<Body: JsonSchema>(generator: &mut SchemaGenerator) -> Option<Schema> {
  Some(generator.subschema_for::<Body>())
}

use ErrorCode::{BadRequest, Conflict, Gone, HolidaysUnknown, NotFound, SimilarNode};

fn brain_routes(g: &mut SchemaGenerator) -> Vec<Route> {
  let brain = |g: &mut SchemaGenerator| vec![id(g, "brainId")];
  let under = |g: &mut SchemaGenerator, name: &str| vec![id(g, "brainId"), id(g, name)];
  vec![
    Route {
      method: "get",
      path: "/discipline",
      id: "readDiscipline",
      tag: "writing",
      summary: "The discipline a chat agent's system prompt carries: how it reads and writes its brain every turn.",
      answers: vec![(200, Some(json!({ "text/plain": { "schema": { "type": "string" } } })))],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains",
      id: "listBrains",
      tag: "brains",
      summary: "The brains, by kind, account and agent.",
      parameters: query::<BrainsQuery>(g),
      answers: vec![(200, json_answer::<Page<Brain>>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains",
      id: "createBrain",
      tag: "brains",
      summary: "Make a brain, an agent's or an org unit's, at a pair of keys where none stands.",
      body: body::<NewBrain>(g),
      answers: vec![(201, json_answer::<Brain>(g))],
      codes: vec![BadRequest, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/org-topics",
      id: "listOrgTopics",
      tag: "brains",
      summary: "What stands for a member of an organisation: each topic the org brains of the member's units hold, \
        answered from the farthest unit holding it locked, else the nearest holding it.",
      parameters: query::<OrgTopicsQuery>(g),
      answers: vec![(200, json_answer::<Vec<OrgTopic>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}",
      id: "readBrain",
      tag: "brains",
      summary: "One brain.",
      parameters: brain(g),
      answers: vec![(200, json_answer::<Brain>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/brains/{brainId}",
      id: "deleteBrain",
      tag: "brains",
      summary: "Let a brain go whole, with everything it held.",
      parameters: brain(g),
      answers: vec![(200, json_answer::<Brain>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/accounts/{accountKey}/removal",
      id: "countAccountRemoval",
      tag: "brains",
      summary: "What letting go of every agent brain keyed by the account would take now, nothing changed.",
      parameters: vec![named(g, "accountKey")],
      answers: vec![(200, json_answer::<RemovalCounts>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/accounts/{accountKey}",
      id: "removeAccountBrains",
      tag: "brains",
      summary: "Let go of every agent brain keyed by the account, each whole; zeros where none stands.",
      parameters: vec![named(g, "accountKey")],
      answers: vec![(200, json_answer::<Removed>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/org-units/{unitKey}/removal",
      id: "countOrgUnitRemoval",
      tag: "brains",
      summary: "What letting go of the org brain keyed by the company and the unit would take now, nothing changed.",
      parameters: [vec![named(g, "unitKey")], query::<OrgUnitQuery>(g)].concat(),
      answers: vec![(200, json_answer::<RemovalCounts>(g))],
      codes: vec![BadRequest, Conflict],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/org-units/{unitKey}",
      id: "removeOrgUnitBrain",
      tag: "brains",
      summary: "Let go of the org brain keyed by the company and the unit, whole; zeros where none stands.",
      parameters: [vec![named(g, "unitKey")], query::<OrgUnitQuery>(g)].concat(),
      answers: vec![(200, json_answer::<Removed>(g))],
      codes: vec![BadRequest, Conflict],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/room-moves",
      id: "moveRoom",
      tag: "brains",
      summary: "Move a room whose number changed, in every brain: its subject and the labels naming it or its \
        messages; zeros where nothing names the old number.",
      body: body::<RoomMove>(g),
      answers: vec![(200, json_answer::<RoomMoved>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/person-joins",
      id: "joinPerson",
      tag: "brains",
      summary: "Join the keys one person is known by, in every brain: the subjects under any of them become one, \
        found by each; zeros where nothing was left to join.",
      body: body::<PersonJoin>(g),
      answers: vec![(200, json_answer::<PersonJoined>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/declarations",
      id: "declareMemories",
      tag: "brains",
      summary: "Stand a holder's whole set in every agent's brain: what is declared is written, what no longer \
                stands for the key is closed, and what already stands as declared is left.",
      body: body::<Declaration>(g),
      answers: vec![(201, json_answer::<Declared>(g)), (200, json_answer::<Declared>(g))],
      codes: vec![BadRequest, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/declarations",
      id: "listHolders",
      tag: "brains",
      summary: "The holders that stand: each key and how many brains hold its rows and how many rows stand.",
      parameters: query::<HoldersQuery>(g),
      answers: vec![(200, json_answer::<Page<Holder>>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/holders/{holderKey}/removal",
      id: "countHolderWithdrawal",
      tag: "brains",
      summary: "What withdrawing one holder's rows would close now, nothing changed.",
      parameters: vec![named(g, "holderKey")],
      answers: vec![(200, json_answer::<WithdrawalCounts>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/holders/{holderKey}",
      id: "withdrawHolder",
      tag: "brains",
      summary: "Withdraw what one holder left: every live row of its key closed in every brain and no other row \
                touched; zeros where nothing stands.",
      parameters: vec![named(g, "holderKey")],
      answers: vec![(200, json_answer::<Withdrawn>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/subjects",
      id: "listSubjects",
      tag: "subjects",
      summary: "A brain's subjects, by type, key and words of the description.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<SubjectsQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Page<Subject>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/subjects",
      id: "createSubject",
      tag: "subjects",
      summary: "Add a subject, or the one standing at its type and key with its description set.",
      parameters: brain(g),
      body: body::<NewSubject>(g),
      answers: vec![(201, json_answer::<Subject>(g)), (200, json_answer::<Subject>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/subjects/{subjectId}",
      id: "readSubject",
      tag: "subjects",
      summary: "One subject.",
      parameters: under(g, "subjectId"),
      answers: vec![(200, json_answer::<Subject>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "patch",
      path: "/brains/{brainId}/subjects/{subjectId}",
      id: "changeSubject",
      tag: "subjects",
      summary: "Change a subject's description.",
      parameters: under(g, "subjectId"),
      body: body::<SubjectChange>(g),
      answers: vec![(200, json_answer::<Subject>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/subjects/{subjectId}/sheet",
      id: "renderSheet",
      tag: "subjects",
      summary: "The subject's sheet rendered from its active names and facts about no room, and about the room named where one is: the names first, the room's ahead, then the facts, each most important and newest first, every name and the first `limit` facts alone where one is given; the same bytes for the same rows.",
      parameters: {
        let mut parameters = under(g, "subjectId");
        parameters.extend(query::<SheetQuery>(g));
        parameters
      },
      answers: vec![(200, Some(json!({ "text/plain": { "schema": { "type": "string" } } })))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/people",
      id: "listAddressedPeople",
      tag: "subjects",
      summary: "The people of the brain as words may name them in the room of the key given, or outside any room: each with the names they are called by and the `name` rows saying how they are addressed, about no room and about that room alone, the agent itself left out.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<PeopleQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Vec<AddressedPerson>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/layers",
      id: "listLayers",
      tag: "layers",
      summary: "A brain's layers, by position.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<LayersQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Page<Layer>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/layers",
      id: "createLayer",
      tag: "layers",
      summary: "Add a layer, or the one standing at its name.",
      parameters: brain(g),
      body: body::<NewLayer>(g),
      answers: vec![(201, json_answer::<Layer>(g)), (200, json_answer::<Layer>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/layers/{layerId}",
      id: "readLayer",
      tag: "layers",
      summary: "One layer.",
      parameters: under(g, "layerId"),
      answers: vec![(200, json_answer::<Layer>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "patch",
      path: "/brains/{brainId}/layers/{layerId}",
      id: "changeLayer",
      tag: "layers",
      summary: "Change a layer's description or position.",
      parameters: under(g, "layerId"),
      body: body::<LayerChange>(g),
      answers: vec![(200, json_answer::<Layer>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/memories",
      id: "listBrainMemories",
      tag: "brain-memories",
      summary: "A brain's memories, by type, status, layer, subject, key, lineage, ids, supersession, label and \
                words, in the order named.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<MemoriesQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Page<Memory>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/memories",
      id: "writeMemory",
      tag: "brain-memories",
      summary: "Write a memory as a first version.",
      parameters: brain(g),
      body: body::<NewMemory>(g),
      answers: vec![(201, json_answer::<Memory>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/memories/{memoryId}",
      id: "readBrainMemory",
      tag: "brain-memories",
      summary: "One memory in one version, with its subjects and its use.",
      parameters: under(g, "memoryId"),
      answers: vec![(200, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "patch",
      path: "/brains/{brainId}/memories/{memoryId}",
      id: "moveMemory",
      tag: "brain-memories",
      summary: "Move a memory's status: approved, done or invalidated.",
      parameters: under(g, "memoryId"),
      body: body::<MemoryMove>(g),
      answers: vec![(200, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/memories/{memoryId}/versions",
      id: "writeMemoryVersion",
      tag: "brain-memories",
      summary: "Write a new version of a memory, superseding the one named.",
      parameters: under(g, "memoryId"),
      body: body::<MemoryVersion>(g),
      answers: vec![(201, json_answer::<Memory>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/schedules",
      id: "listSchedules",
      tag: "schedules",
      summary: "The brain's promises that have a live memory, the next to ring first.",
      parameters: [brain(g), query::<Cursor>(g)].concat(),
      answers: vec![(200, json_answer::<Page<ScheduledMemory>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/memories/{memoryId}/schedule",
      id: "readSchedule",
      tag: "schedules",
      summary: "One memory's promise: its schedule read back, what it is doing and its latest tellings.",
      parameters: under(g, "memoryId"),
      answers: vec![(200, json_answer::<ScheduleStatus>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "patch",
      path: "/brains/{brainId}/memories/{memoryId}/schedule",
      id: "changeSchedule",
      tag: "schedules",
      summary: "Skip or move one turn, pause or resume, or mark the turn told done; a changed schedule is a new \
        version of the memory, whose number the answer names.",
      parameters: under(g, "memoryId"),
      body: body::<ScheduleChange>(g),
      answers: vec![(200, json_answer::<ScheduleStatus>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/schedule-previews",
      id: "previewSchedule",
      tag: "schedules",
      summary: "A schedule read back and its next turns, without storing it.",
      body: body::<SchedulePreview>(g),
      answers: vec![(200, json_answer::<ScheduleReading>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound],
      ..Default::default()
    },
    Route {
      method: "put",
      path: "/holidays/{country}/{year}",
      id: "tableHolidays",
      tag: "schedules",
      summary: "Table the whole of one year's public holidays, in place of what the brain computes.",
      parameters: vec![named(g, "country"), id(g, "year")],
      body: body::<TabledHolidays>(g),
      answers: vec![(200, json_answer::<HolidayYear>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/signals",
      id: "takeSignal",
      tag: "schedules",
      summary: "Something that happened, for the promises that wait for it; one of an id already taken changes \
        nothing.",
      body: body::<Occurrence>(g),
      answers: vec![(200, json_answer::<SignalTaken>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "put",
      path: "/anchors/{unit}/{key}",
      id: "keepAnchor",
      tag: "schedules",
      summary: "A time a unit keeps, which a promise may stand before or after; a key writes under its own unit \
        alone.",
      parameters: vec![named(g, "unit"), named(g, "key")],
      body: body::<AnchorBody>(g),
      answers: vec![(200, json_answer::<Anchor>(g))],
      codes: vec![BadRequest, HolidaysUnknown],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/anchors/{unit}/{key}",
      id: "removeAnchor",
      tag: "schedules",
      summary: "Remove a unit's anchor.",
      parameters: vec![named(g, "unit"), named(g, "key")],
      answers: vec![(200, json_answer::<AnchorRemoved>(g))],
      codes: vec![BadRequest],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/merges",
      id: "mergeMemories",
      tag: "brain-memories",
      summary: "Write one memory over several live ones, superseding each of them.",
      parameters: brain(g),
      body: body::<MemoryMerge>(g),
      answers: vec![(201, json_answer::<Memory>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/memories/{memoryId}/restorations",
      id: "restoreMemory",
      tag: "brain-memories",
      summary: "Restore a done or invalidated lineage: a new active version after its newest, closed one.",
      parameters: under(g, "memoryId"),
      body: body::<Restoration>(g),
      answers: vec![(201, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "put",
      path: "/brains/{brainId}/memories/{memoryId}/fixed",
      id: "fixMemory",
      tag: "brain-memories",
      summary: "Fix a live memory, so that it may not be overwritten.",
      parameters: under(g, "memoryId"),
      body: body::<MemoryFix>(g),
      answers: vec![(200, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/brains/{brainId}/memories/{memoryId}/fixed",
      id: "unfixMemory",
      tag: "brain-memories",
      summary: "Lift a live memory's fix; the console alone lifts it.",
      parameters: under(g, "memoryId"),
      answers: vec![(200, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/lineages/{lineageId}",
      id: "readLineage",
      tag: "brain-memories",
      summary: "Every version of a lineage, oldest first.",
      parameters: under(g, "lineageId"),
      answers: vec![(200, json_answer::<Vec<Memory>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/hits",
      id: "recordHits",
      tag: "brain-memories",
      summary: "Record a hand-out or the rows used: a use of each, marked for the session named.",
      parameters: brain(g),
      body: body::<Hits>(g),
      answers: vec![(201, json_answer::<Recorded>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/confirmations",
      id: "recordConfirmations",
      tag: "brain-memories",
      summary: "Record confirmations: a use of each row, and its moment of confirmation set.",
      parameters: brain(g),
      body: body::<Confirmations>(g),
      answers: vec![(201, json_answer::<Recorded>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/types",
      id: "listTypes",
      tag: "brain-memories",
      summary: "The types in use, counted, the reserved ones first.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<TypesQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Page<TypeCount>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/tallies",
      id: "listTallies",
      tag: "brain-memories",
      summary: "The memories the list's filters name, counted by status, type, layer or subject, with their means.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<TalliesQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Vec<Tally>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/recall",
      id: "recall",
      tag: "recall",
      summary: "What a turn is handed: the room's core and the searched part, under the budget.",
      parameters: brain(g),
      body: body::<RecallAsk>(g),
      answers: vec![(200, json_answer::<Recall>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/folds",
      id: "fold",
      tag: "recall",
      summary: "A session folded or handed off: its marks cleared.",
      parameters: brain(g),
      body: body::<Fold>(g),
      answers: vec![(200, json_answer::<Folded>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/learnings",
      id: "learn",
      tag: "writing",
      summary: "Apply a learning whole: confirm, version, close and write by its judgement and source.",
      parameters: brain(g),
      body: body::<Learning>(g),
      answers: vec![(201, json_answer::<Learned>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound, Conflict, SimilarNode],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/similar",
      id: "similar",
      tag: "writing",
      summary: "The live memories most like a candidate, the write judgement's material.",
      parameters: brain(g),
      body: body::<SimilarAsk>(g),
      answers: vec![(200, json_answer::<Similar>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/nodes",
      id: "createNode",
      tag: "nodes",
      summary: "Add a node, a situation or a matter; refused where one says its words already.",
      parameters: brain(g),
      body: body::<NewNode>(g),
      answers: vec![(201, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/nodes/{nodeId}/phrasings",
      id: "listPhrasings",
      tag: "nodes",
      summary: "The ways a node is said.",
      parameters: under(g, "nodeId"),
      answers: vec![(200, json_answer::<Vec<String>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/nodes/{nodeId}/phrasings",
      id: "addPhrasing",
      tag: "nodes",
      summary: "Add a way a node is said, and answer them all.",
      parameters: under(g, "nodeId"),
      body: body::<Phrasing>(g),
      answers: vec![(200, json_answer::<Vec<String>>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/brains/{brainId}/nodes/{nodeId}/phrasings",
      id: "removePhrasing",
      tag: "nodes",
      summary: "Take a way of saying a node off it, and answer those left.",
      parameters: {
        let mut parameters = under(g, "nodeId");
        parameters.extend(query::<PhrasingQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Vec<String>>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/memories/{memoryId}/nodes",
      id: "linkNode",
      tag: "nodes",
      summary: "Tie a memory to a node.",
      parameters: under(g, "memoryId"),
      body: body::<NodeLinking>(g),
      answers: vec![(200, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "delete",
      path: "/brains/{brainId}/memories/{memoryId}/nodes/{nodeId}",
      id: "unlinkNode",
      tag: "nodes",
      summary: "Untie a memory from a node.",
      parameters: {
        let mut parameters = under(g, "memoryId");
        parameters.push(id(g, "nodeId"));
        parameters.extend(query::<UnlinkQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Memory>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/shared/memories",
      id: "listSharedMemories",
      tag: "shared",
      summary: "The memories this brain shares with another agent, under the list's filters, recording nothing.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<MemoriesQuery>(g));
        parameters.extend(query::<SharedRoomQuery>(g));
        parameters
      },
      body: None,
      raw_body: None,
      answers: vec![(200, json_answer::<Page<Memory>>(g))],
      codes: vec![BadRequest, NotFound],
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/shared/recall",
      id: "sharedRecall",
      tag: "shared",
      summary: "What the turn of another agent is handed of this brain: the searched part of the rows it shares.",
      parameters: brain(g),
      body: body::<SharedRecallAsk>(g),
      raw_body: None,
      answers: vec![(200, json_answer::<Recall>(g))],
      codes: vec![BadRequest, NotFound],
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/shared/similar",
      id: "sharedSimilar",
      tag: "shared",
      summary: "The shared memories most like a candidate.",
      parameters: brain(g),
      body: body::<SharedSimilarAsk>(g),
      raw_body: None,
      answers: vec![(200, json_answer::<Vec<Memory>>(g))],
      codes: vec![BadRequest, NotFound],
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/unconsolidated",
      id: "listUnconsolidated",
      tag: "writing",
      summary: "The episodes not yet consolidated, in priority order, each with its priority, gain, need and tag.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<UnconsolidatedQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Vec<UnconsolidatedEpisode>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/consolidation",
      id: "readConsolidation",
      tag: "writing",
      summary: "Whether a consolidation is due, the numbers a recall answers, read alone with nothing recorded.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<ConsolidationQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<ConsolidationState>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/conflicts",
      id: "listConflicts",
      tag: "writing",
      summary: "The pairs of the owner's live orders about one person or room that may contradict each other, or those settled by the verdict named.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<ConflictsQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Vec<ConflictCandidate>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/conflicts/settled",
      id: "settleConflicts",
      tag: "writing",
      summary: "Record what the two orders of each pair were judged to be, so no later reading offers them while neither changes.",
      parameters: brain(g),
      body: body::<ConflictsSettled>(g),
      answers: vec![(200, json_answer::<Recorded>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/duplicates",
      id: "listDuplicates",
      tag: "writing",
      summary: "The pairs of live rows about one subject close in meaning or words, the candidates of a merge.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<DuplicatesQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Vec<DuplicateCandidate>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/duplicates/apart",
      id: "setDuplicatesApart",
      tag: "writing",
      summary: "Record that the two rows of each pair say different things, so no later reading of the duplicates offers them.",
      parameters: brain(g),
      body: body::<PairsApart>(g),
      answers: vec![(200, json_answer::<Recorded>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/tending",
      id: "startTending",
      tag: "writing",
      summary: "Start tending the brain behind the answer: ties, merges and the check of what past asks reach.",
      parameters: brain(g),
      answers: vec![(200, json_answer::<Tending>(g))],
      codes: vec![BadRequest, NotFound, Conflict],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/tending",
      id: "readTending",
      tag: "writing",
      summary: "The latest tending of a brain, whether one is running, and what is left to do.",
      parameters: brain(g),
      answers: vec![(200, json_answer::<Tending>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/consolidated",
      id: "markConsolidated",
      tag: "writing",
      summary: "Mark episodes consolidated.",
      parameters: brain(g),
      body: body::<Consolidated>(g),
      answers: vec![(200, json_answer::<Recorded>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/misses",
      id: "listMisses",
      tag: "writing",
      summary: "The brain's kept misses of its asks by words, newest first.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<MissesQuery>(g));
        parameters
      },
      answers: vec![(200, json_answer::<Page<SearchMiss>>(g))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/persona",
      id: "renderPersona",
      tag: "persona",
      summary: "The persona rendered as text, the same bytes until a piece changes; the layers named alone where any are.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<PersonaQuery>(g));
        parameters
      },
      answers: vec![(200, Some(json!({ "text/plain": { "schema": { "type": "string" } } })))],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/brains/{brainId}/export",
      id: "exportBrain",
      tag: "brain-files",
      summary: "The brain, or the layers named, as a brain file.",
      parameters: {
        let mut parameters = brain(g);
        parameters.extend(query::<ExportQuery>(g));
        parameters
      },
      answers: vec![(
        200,
        Some(json!({ "application/vnd.sqlite3": { "schema": { "type": "string", "format": "binary" } } })),
      )],
      codes: vec![BadRequest, NotFound],
      ..Default::default()
    },
    Route {
      method: "post",
      path: "/brains/{brainId}/injections",
      id: "injectBrain",
      tag: "brain-files",
      summary: "Read a brain file into the brain: keyed rows supersede, the rest are added, nothing overwritten.",
      parameters: brain(g),
      raw_body: Some("application/vnd.sqlite3"),
      answers: vec![(201, json_answer::<Injected>(g))],
      codes: vec![BadRequest, HolidaysUnknown, NotFound, Conflict],
      ..Default::default()
    },
  ]
}

/// Every route, in the order docs/boundary-api.md states them.
fn routes(g: &mut SchemaGenerator) -> Vec<Route> {
  let mut all = brain_routes(g);
  all.extend(service_routes(g));
  all
}

fn service_routes(g: &mut SchemaGenerator) -> Vec<Route> {
  vec![
    Route {
      method: "get",
      path: "/health",
      id: "readHealth",
      tag: "health",
      summary: "Readiness and version.",
      answers: vec![(200, json_answer::<Health>(g))],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/recall-times",
      id: "readRecallTimes",
      tag: "health",
      summary: "What the recalls kept in a span of time came to.",
      parameters: query::<RecallReportQuery>(g),
      answers: vec![(200, json_answer::<RecallReport>(g))],
      codes: vec![ErrorCode::BadRequest],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/events",
      id: "listEvents",
      tag: "events",
      summary: "The brain's one stream: server-sent events, or a page to a reader asking for JSON.",
      parameters: {
        let mut parameters = query::<EventsQuery>(g);
        parameters.push(json!({
          "name": "Last-Event-ID",
          "in": "header",
          "required": false,
          "description": "The last event number seen, as a reconnecting stream sends it.",
          "schema": g.subschema_for::<i64>(),
        }));
        parameters
      },
      answers: vec![(
        200,
        Some(json!({
          "text/event-stream": { "schema": { "type": "string", "description": "Each event's data is an Event." } },
          "application/json": { "schema": g.subschema_for::<Page<Event>>() },
        })),
      )],
      codes: vec![BadRequest, Gone],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/console-manifest",
      id: "readConsoleManifest",
      tag: "console",
      summary: "The console bundle's manifest.",
      answers: vec![(200, json_answer::<ConsoleManifest>(g))],
      codes: vec![NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/console-bundle/words",
      id: "readConsoleWords",
      tag: "console",
      summary: "The console bundle's words, each locale's tree under the locale's code.",
      answers: vec![(200, json_answer::<ConsoleWords>(g))],
      codes: vec![NotFound],
      ..Default::default()
    },
    Route {
      method: "get",
      path: "/console-bundle/{file}",
      id: "readConsoleFile",
      tag: "console",
      summary: "The console bundle's module or stylesheet, at the name the manifest gives it.",
      parameters: vec![named(g, "file")],
      answers: vec![(
        200,
        Some(json!({
          "text/javascript": { "schema": { "type": "string" } },
          "text/css": { "schema": { "type": "string" } },
        })),
      )],
      codes: vec![NotFound],
      ..Default::default()
    },
  ]
}

/// The brain's OpenAPI document.
pub fn openapi() -> Value {
  let mut generator = SchemaSettings::draft2020_12()
    .for_serialize()
    .with(|settings| {
      settings.definitions_path = SCHEMAS.into();
      settings.meta_schema = None;
    })
    .into_generator();
  let error = generator.subschema_for::<WireError>();
  let mut tags: Vec<&str> = Vec::new();
  let mut paths = Map::new();
  for route in routes(&mut generator) {
    if !tags.contains(&route.tag) {
      tags.push(route.tag);
    }
    let (path, method) = (route.path, route.method);
    paths.entry(path).or_insert_with(|| json!({}))[method] = route.operation(&error);
  }
  let x_tools: Vec<Value> = tools()
    .iter()
    .map(|tool| {
      json!({
        "name": tool.name,
        "description": tool.description,
        "input": tool.input(&mut generator),
        "output": tool.output(&mut generator),
        "route": tool.route,
      })
    })
    .collect();
  let responses: Map<String, Value> = ErrorCode::ALL
    .iter()
    .map(|&code| (response_name(code), answered(&error, &[code])))
    .collect();
  json!({
    "openapi": "3.1.0",
    "info": {
      "title": "bmo-brain",
      "version": env!("CARGO_PKG_VERSION"),
      "description": DESCRIPTION,
    },
    "servers": [{ "url": "/", "description": "the brain service" }],
    "security": [{ "bearer": [] }],
    "x-layer": "upstream",
    "x-stage": 2,
    "x-calls": [],
    "x-harness": { "plugin": "brain-harness", "mcp": "bmo-brain mcp", "entry": ENTRY },
    "x-events": EVENTS,
    "tags": tags.iter().map(|tag| json!({ "name": tag })).collect::<Vec<_>>(),
    "paths": paths,
    "components": {
      "schemas": generator.take_definitions(true),
      "responses": responses,
      "securitySchemes": {
        "bearer": {
          "type": "http",
          "scheme": "bearer",
          "description": "The brain's token or the console's, from the caller's own configuration, or a unit's key.",
        },
      },
    },
    "x-tools": x_tools,
  })
}

/// The document as the repository keeps it: two-space indented JSON with a closing newline.
pub fn openapi_json() -> String {
  let mut text = serde_json::to_string_pretty(&openapi()).expect("a JSON value always renders");
  text.push('\n');
  text
}
