//! The harness tools: exactly the ones the brain's plugin offers, each a thin call of one route through the
//! brain's client (docs/boundary-api.md, 「The harness plugin」). The MCP server lists them and the OpenAPI
//! document states them under `x-tools`, both from this one table.

use std::future::Future;
use std::pin::Pin;

use bmo_brain_client::{
  BrainClient, BrainsQuery, ClientFailure, Confirmations, Fold, Hits, LayersQuery, MemoriesQuery,
  MemoryMerge, MemoryMove, MemoryVersion, NewBrain, NewLayer, NewMemory, NewNode, NewSubject, NodeLinking,
  PersonaQuery, Phrasing, RecallAsk, SheetQuery, SubjectsQuery, TypesQuery, UnlinkQuery,
};
use bmo_brain_client::{
  ConflictsQuery, ConflictsSettled, Consolidated, DuplicatesQuery, Learning, MemoryFix, SimilarAsk,
  UnconsolidatedQuery,
};
use schemars::generate::SchemaGenerator;
use schemars::{JsonSchema, Schema};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What a tool's call came to short of the route's answer.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolFailure {
  /// The arguments are not the shape the tool takes.
  Arguments(String),
  /// The call reached no answer of the route's shape.
  Client(ClientFailure),
}

impl ToolFailure {
  /// The failure as the tool error's content: the route's status, code and sentence, or why nothing answered.
  pub fn content(&self) -> Value {
    match self {
      Self::Arguments(why) => json!({ "code": "bad-request", "error": why }),
      Self::Client(ClientFailure::Answered {
        status,
        answer: Some(answer),
      }) => {
        let mut content = json!({ "status": status, "code": answer.code, "error": answer.error });
        if !answer.nodes.is_empty() {
          content["nodes"] = json!(answer.nodes);
        }
        content
      }
      Self::Client(failure @ ClientFailure::Answered { status, .. }) => {
        json!({ "status": status, "error": failure.to_string() })
      }
      Self::Client(failure) => json!({ "error": failure.to_string() }),
    }
  }
}

/// A tool's answer: the route's answer as JSON, or why there is none.
pub type Answered = Pin<Box<dyn Future<Output = Result<Value, ToolFailure>> + Send>>;

type Call = Box<dyn Fn(BrainClient, Value) -> Answered + Send + Sync>;

/// One tool: its name, what it does, the route it calls, its input and output, and the call itself.
pub struct BrainTool {
  pub name: &'static str,
  pub description: &'static str,
  /// The route the tool calls, as its method and path.
  pub route: &'static str,
  input: fn(&mut SchemaGenerator) -> Schema,
  output: fn(&mut SchemaGenerator) -> Schema,
  call: Call,
}

impl BrainTool {
  /// The tool's input, its nested types referred to where `generator` keeps its definitions.
  pub fn input(&self, generator: &mut SchemaGenerator) -> Schema {
    (self.input)(generator)
  }

  /// The tool's output, referred to where `generator` keeps its definitions.
  pub fn output(&self, generator: &mut SchemaGenerator) -> Schema {
    (self.output)(generator)
  }

  /// Calls the tool's route on the brain `client` reaches, with the tool's arguments.
  pub fn call(&self, client: BrainClient, arguments: Value) -> Answered {
    (self.call)(client, arguments)
  }
}

/// A tool whose input is `I` and whose answer is `O`, calling `call` with the arguments read as `I`.
fn tool<I, O, F, Fut>(
  name: &'static str,
  description: &'static str,
  route: &'static str,
  call: F,
) -> BrainTool
where
  I: DeserializeOwned + JsonSchema,
  O: Serialize + JsonSchema,
  F: Fn(BrainClient, I) -> Fut + Send + Sync + 'static,
  Fut: Future<Output = Result<O, ClientFailure>> + Send + 'static,
{
  BrainTool {
    name,
    description,
    route,
    input: I::json_schema,
    output: SchemaGenerator::subschema_for::<O>,
    call: Box::new(move |client, arguments| {
      let input = match serde_json::from_value::<I>(arguments) {
        Ok(input) => input,
        Err(error) => {
          let why = format!("The arguments are not the shape this tool takes: {error}.");
          return Box::pin(std::future::ready(Err(ToolFailure::Arguments(why))));
        }
      };
      let answer = call(client, input);
      Box::pin(async move {
        let answer = answer.await.map_err(ToolFailure::Client)?;
        Ok(serde_json::to_value(answer).expect("a route's answer always renders as JSON"))
      })
    }),
  }
}

/// One brain, by its id.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct BrainId {
  brain_id: i64,
}

/// One memory of a brain, by their ids.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct BrainMemoryId {
  brain_id: i64,
  memory_id: i64,
}

/// A brain and what a route of it takes.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Within<T> {
  brain_id: i64,
  #[serde(flatten)]
  body: T,
}

/// A memory of a brain and the version written over it.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct VersionOf {
  brain_id: i64,
  memory_id: i64,
  #[serde(flatten)]
  version: MemoryVersion,
}

/// A brain and the merge written in it.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct MergeOf {
  brain_id: i64,
  #[serde(flatten)]
  merge: MemoryMerge,
}

/// A memory of a brain and the move it makes.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct MoveOf {
  brain_id: i64,
  memory_id: i64,
  #[serde(flatten)]
  change: MemoryMove,
}

/// A memory of a brain and who fixes it.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct FixOf {
  brain_id: i64,
  memory_id: i64,
  #[serde(flatten)]
  fix: MemoryFix,
}

/// A node of a brain and a way it is said.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct PhrasingOf {
  brain_id: i64,
  node_id: i64,
  #[serde(flatten)]
  phrasing: Phrasing,
}

/// A memory of a brain and the node it is tied to.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct LinkOf {
  brain_id: i64,
  memory_id: i64,
  #[serde(flatten)]
  linking: NodeLinking,
}

/// A tie to undo.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UnlinkOf {
  brain_id: i64,
  memory_id: i64,
  node_id: i64,
  #[serde(flatten)]
  query: UnlinkQuery,
}

/// A subject of a brain whose sheet is rendered, and the room it takes in.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SheetOf {
  brain_id: i64,
  subject_id: i64,
  #[serde(flatten)]
  query: SheetQuery,
}

/// A rendering, the persona or a sheet, as a tool answers it.
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Rendered {
  text: String,
}

/// The tools, in the order the plugin lists them.
pub fn tools() -> Vec<BrainTool> {
  vec![
    tool(
      "brain_brains",
      "The brains, by account and agent.",
      "GET /brains",
      |client, query: BrainsQuery| async move { client.brains(&query).await },
    ),
    tool(
      "brain_brain_add",
      "Make a brain for an account and an agent that have none.",
      "POST /brains",
      |client, body: NewBrain| async move { client.brain_add(&body).await },
    ),
    tool(
      "brain_subjects",
      "A brain's subjects, by type, key and words of the description.",
      "GET /brains/{brainId}/subjects",
      |client, Within { brain_id, body }: Within<SubjectsQuery>| async move {
        client.subjects(brain_id, &body).await
      },
    ),
    tool(
      "brain_subject_add",
      "Add a subject, or the one standing at its type and key.",
      "POST /brains/{brainId}/subjects",
      |client, Within { brain_id, body }: Within<NewSubject>| async move {
        client.subject_add(brain_id, &body).await
      },
    ),
    tool(
      "brain_layers",
      "A brain's layers, by position.",
      "GET /brains/{brainId}/layers",
      |client, Within { brain_id, body }: Within<LayersQuery>| async move {
        client.layers(brain_id, &body).await
      },
    ),
    tool(
      "brain_layer_add",
      "Add a layer, or the one standing at its name.",
      "POST /brains/{brainId}/layers",
      |client, Within { brain_id, body }: Within<NewLayer>| async move {
        client.layer_add(brain_id, &body).await
      },
    ),
    tool(
      "brain_memories_list",
      "A brain's memories, by type, status, layer, subject, key, lineage, label and words.",
      "GET /brains/{brainId}/memories",
      |client, Within { brain_id, body }: Within<MemoriesQuery>| async move {
        client.memories(brain_id, &body).await
      },
    ),
    tool(
      "brain_memory_write",
      "Write a memory as a first version.",
      "POST /brains/{brainId}/memories",
      |client, Within { brain_id, body }: Within<NewMemory>| async move {
        client.memory_add(brain_id, &body).await
      },
    ),
    tool(
      "brain_memory_read",
      "One memory in one version, with its subjects and its use.",
      "GET /brains/{brainId}/memories/{memoryId}",
      |client,
       BrainMemoryId {
         brain_id,
         memory_id,
       }| async move { client.memory(brain_id, memory_id).await },
    ),
    tool(
      "brain_node_add",
      "Add a node, a situation or a matter, with the ways it is said.",
      "POST /brains/{brainId}/nodes",
      |client, Within { brain_id, body }: Within<NewNode>| async move { client.node_add(brain_id, &body).await },
    ),
    tool(
      "brain_node_phrasing_add",
      "Add a way a node is said, in any language it is spoken of in.",
      "POST /brains/{brainId}/nodes/{nodeId}/phrasings",
      |client,
       PhrasingOf {
         brain_id,
         node_id,
         phrasing,
       }| async move { client.phrasing_add(brain_id, node_id, &phrasing).await },
    ),
    tool(
      "brain_node_link",
      "Tie a memory to a node that calls it to mind or ends it.",
      "POST /brains/{brainId}/memories/{memoryId}/nodes",
      |client,
       LinkOf {
         brain_id,
         memory_id,
         linking,
       }| async move { client.node_link(brain_id, memory_id, &linking).await },
    ),
    tool(
      "brain_node_unlink",
      "Untie a memory from a node.",
      "DELETE /brains/{brainId}/memories/{memoryId}/nodes/{nodeId}",
      |client,
       UnlinkOf {
         brain_id,
         memory_id,
         node_id,
         query,
       }| async move { client.node_unlink(brain_id, memory_id, node_id, &query).await },
    ),
    tool(
      "brain_memory_merge",
      "Write one memory over several live ones about the same thing, superseding each of them.",
      "POST /brains/{brainId}/merges",
      |client, MergeOf { brain_id, merge }| async move { client.memory_merge(brain_id, &merge).await },
    ),
    tool(
      "brain_memory_version",
      "Write a new version of a memory, superseding the one named.",
      "POST /brains/{brainId}/memories/{memoryId}/versions",
      |client,
       VersionOf {
         brain_id,
         memory_id,
         version,
       }| async move { client.memory_version(brain_id, memory_id, &version).await },
    ),
    tool(
      "brain_memory_move",
      "Move a memory's status: approved, done or invalidated.",
      "PATCH /brains/{brainId}/memories/{memoryId}",
      |client,
       MoveOf {
         brain_id,
         memory_id,
         change,
       }| async move { client.memory_move(brain_id, memory_id, &change).await },
    ),
    tool(
      "brain_memory_fix",
      "Fix a memory, so that no version, merge or move overwrites it; a person alone lifts the fix.",
      "PUT /brains/{brainId}/memories/{memoryId}/fixed",
      |client,
       FixOf {
         brain_id,
         memory_id,
         fix,
       }| async move { client.memory_fix(brain_id, memory_id, &fix).await },
    ),
    tool(
      "brain_hits",
      "Record a hand-out or the rows used: a use of each, marked for the session named.",
      "POST /brains/{brainId}/hits",
      |client, Within { brain_id, body }: Within<Hits>| async move { client.hits_record(brain_id, &body).await },
    ),
    tool(
      "brain_confirmations",
      "Record confirmations: a use of each row, and its moment of confirmation set.",
      "POST /brains/{brainId}/confirmations",
      |client, Within { brain_id, body }: Within<Confirmations>| async move {
        client.confirmations_record(brain_id, &body).await
      },
    ),
    tool(
      "brain_types",
      "The types in use, counted, the reserved ones first.",
      "GET /brains/{brainId}/types",
      |client, Within { brain_id, body }: Within<TypesQuery>| async move { client.types(brain_id, &body).await },
    ),
    tool(
      "brain_recall",
      "What a turn is handed: the room's core and the searched part, under the budget.",
      "POST /brains/{brainId}/recall",
      |client, Within { brain_id, body }: Within<RecallAsk>| async move { client.recall(brain_id, &body).await },
    ),
    tool(
      "brain_fold",
      "A session folded or handed off: its marks cleared.",
      "POST /brains/{brainId}/folds",
      |client, Within { brain_id, body }: Within<Fold>| async move { client.fold(brain_id, &body).await },
    ),
    tool(
      "brain_learn",
      "Apply a learning whole: confirm the memories it repeats, version the one it strengthens, close the ones it contradicts (unless heard), and write it as a fact or a rumor by its source.",
      "POST /brains/{brainId}/learnings",
      |client, Within { brain_id, body }: Within<Learning>| async move { client.learn(brain_id, &body).await },
    ),
    tool(
      "brain_similar",
      "The live memories most like a candidate: read these before brain_learn and judge the candidate against them.",
      "POST /brains/{brainId}/similar",
      |client, Within { brain_id, body }: Within<SimilarAsk>| async move {
        client.similar(brain_id, &body).await
      },
    ),
    tool(
      "brain_unconsolidated",
      "The episodes not yet consolidated, in priority order, each with its priority, gain, need and tag.",
      "GET /brains/{brainId}/unconsolidated",
      |client, Within { brain_id, body }: Within<UnconsolidatedQuery>| async move {
        client.unconsolidated(brain_id, &body).await
      },
    ),
    tool(
      "brain_consolidated",
      "Mark episodes consolidated after writing what they come to.",
      "POST /brains/{brainId}/consolidated",
      |client, Within { brain_id, body }: Within<Consolidated>| async move {
        client.consolidated(brain_id, &body).await
      },
    ),
    tool(
      "brain_conflicts",
      "The pairs of the owner's live orders about one person or room that may contradict each other, read before the duplicates: judge each, hold back the one given first of two that do and tell the owner. A reopened pair is asked of the owner. With verdict, the live pairs settled so.",
      "GET /brains/{brainId}/conflicts",
      |client, Within { brain_id, body }: Within<ConflictsQuery>| async move {
        client.conflicts(brain_id, &body).await
      },
    ),
    tool(
      "brain_conflicts_settled",
      "Record what pairs of the owner's orders were judged to be, together where both can be kept or told where they contradict, one is held back or fixed and the owner was told, so no later reading offers them while neither changes.",
      "POST /brains/{brainId}/conflicts/settled",
      |client, Within { brain_id, body }: Within<ConflictsSettled>| async move {
        client.conflicts_settled(brain_id, &body).await
      },
    ),
    tool(
      "brain_duplicates",
      "The pairs of live memories about one subject close in meaning or words: judge each and merge, version or close.",
      "GET /brains/{brainId}/duplicates",
      |client, Within { brain_id, body }: Within<DuplicatesQuery>| async move {
        client.duplicates(brain_id, &body).await
      },
    ),
    tool(
      "brain_persona",
      "The persona rendered as text.",
      "GET /brains/{brainId}/persona",
      |client, BrainId { brain_id }| async move {
        client.persona(brain_id, &PersonaQuery::default()).await.map(|text| Rendered { text })
      },
    ),
    tool(
      "brain_sheet",
      "A subject's sheet rendered from its live names and facts, the names first, each most important and newest first: those about no room, and with roomId those about that room as well, its names ahead; with limit every name and its first facts alone.",
      "GET /brains/{brainId}/subjects/{subjectId}/sheet",
      |client,
       SheetOf {
         brain_id,
         subject_id,
         query,
       }| async move { client.sheet(brain_id, subject_id, &query).await.map(|text| Rendered { text }) },
    ),
  ]
}
