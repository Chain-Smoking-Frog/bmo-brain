//! The harness plugin: `bmo-brain mcp --brain <url>` starts an MCP server on standard input and output that
//! lists exactly the plugin's tools, and each call reaches the served brain through its client. The
//! command runs as its own process, spoken to over its pipes, and is taken down before each test ends.

use crate::support;

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use support::{Served, TOKEN};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// How long a test lets the server take to answer one request before it fails; a guard, never a wait.
const PATIENCE: Duration = Duration::from_secs(30);

/// The tools the plugin offers.
const TOOLS: [&str; 31] = [
  "brain_brains",
  "brain_brain_add",
  "brain_subjects",
  "brain_subject_add",
  "brain_layers",
  "brain_layer_add",
  "brain_memories_list",
  "brain_memory_write",
  "brain_memory_read",
  "brain_node_add",
  "brain_node_phrasing_add",
  "brain_node_link",
  "brain_node_unlink",
  "brain_memory_merge",
  "brain_memory_version",
  "brain_memory_move",
  "brain_memory_fix",
  "brain_hits",
  "brain_confirmations",
  "brain_types",
  "brain_recall",
  "brain_fold",
  "brain_learn",
  "brain_similar",
  "brain_unconsolidated",
  "brain_consolidated",
  "brain_conflicts",
  "brain_conflicts_settled",
  "brain_duplicates",
  "brain_persona",
  "brain_sheet",
];

struct Server {
  child: Child,
  input: ChildStdin,
  output: Lines<BufReader<ChildStdout>>,
  next: u64,
}

impl Server {
  async fn start(brain: &str, token: &str) -> Self {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bmo-brain"));
    command
      .args(["mcp", "--brain", brain])
      .env("BRAIN_TOKEN", token)
      .env_remove("BRAIN_URL")
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::null())
      .kill_on_drop(true);
    let mut child = command.spawn().expect("the command starts");
    let input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut server = Self {
      child,
      input,
      output,
      next: 1,
    };
    let initialised = server
      .ask(
        "initialize",
        json!({
          "protocolVersion": "2025-06-18",
          "capabilities": {},
          "clientInfo": { "name": "tester", "version": "1" },
        }),
      )
      .await;
    assert_eq!(initialised["result"]["serverInfo"]["name"], "bmo-brain");
    server.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
    server
  }

  async fn send(&mut self, message: Value) {
    let mut line = message.to_string();
    line.push('\n');
    self.input.write_all(line.as_bytes()).await.unwrap();
    self.input.flush().await.unwrap();
  }

  async fn ask(&mut self, method: &str, params: Value) -> Value {
    let id = self.next;
    self.next += 1;
    self
      .send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
      .await;
    loop {
      let line = tokio::time::timeout(PATIENCE, self.output.next_line()).await.unwrap().unwrap().unwrap();
      let message: Value = serde_json::from_str(&line).unwrap();
      if message["id"] == json!(id) {
        return message;
      }
    }
  }

  async fn call(&mut self, tool: &str, arguments: Value) -> Value {
    self.ask("tools/call", json!({ "name": tool, "arguments": arguments })).await["result"].clone()
  }

  async fn stop(mut self) {
    self.child.kill().await.unwrap();
  }
}

#[tokio::test]
async fn the_server_lists_exactly_the_plugins_tools() {
  let served = Served::new().await;
  let mut server = Server::start(&served.base, TOKEN).await;
  let listed = server.ask("tools/list", json!({})).await;
  let names: Vec<&str> = listed["result"]["tools"]
    .as_array()
    .unwrap()
    .iter()
    .map(|tool| tool["name"].as_str().unwrap())
    .collect();
  assert_eq!(names, TOOLS);
  for tool in listed["result"]["tools"].as_array().unwrap() {
    assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
    for side in ["inputSchema", "outputSchema"] {
      assert_only_used_definitions(&tool[side], &format!("{} {side}", tool["name"]));
    }
  }
  let schema_of = |name: &str| -> String {
    listed["result"]["tools"]
      .as_array()
      .unwrap()
      .iter()
      .find(|tool| tool["name"] == name)
      .unwrap()["inputSchema"]
      .to_string()
  };
  for name in ["brain_memory_write", "brain_memory_version", "brain_learn"] {
    let schema = schema_of(name);
    assert!(
      schema.contains("recallCondition") && schema.contains("releaseCondition"),
      "{name} takes neither condition: {schema}"
    );
  }
  assert!(
    schema_of("brain_memories_list").contains("situation"),
    "the list is not narrowed by a situation"
  );
  server.stop().await;
}

#[tokio::test]
async fn a_call_reaches_the_brain_and_a_refusal_comes_back_as_a_tool_error() {
  let served = Served::new().await;
  let mut server = Server::start(&served.base, TOKEN).await;
  let made = server
    .call("brain_brain_add", json!({ "accountKey": "account-a", "agentKey": "agent-a" }))
    .await;
  assert_eq!(made["isError"], json!(false), "{made}");
  let brain = made["structuredContent"]["id"].as_i64().unwrap();
  let written = server
    .call(
      "brain_memory_write",
      json!({ "brainId": brain, "type": "fact", "text": "Tea at four", "actorName": "writer-a" }),
    )
    .await;
  assert_eq!(written["isError"], json!(false), "{written}");
  let id = written["structuredContent"]["id"].as_i64().unwrap();
  let moved = server
    .call(
      "brain_memory_move",
      json!({ "brainId": brain, "memoryId": id, "status": "done", "actorName": "writer-a" }),
    )
    .await;
  assert_eq!(moved["structuredContent"]["status"], "done");
  let listed = server.call("brain_memories_list", json!({ "brainId": brain })).await;
  assert_eq!(listed["structuredContent"]["items"][0]["id"], json!(id));

  let kept = server
    .call(
      "brain_memory_write",
      json!({ "brainId": brain, "type": "rule", "text": "Shut the gate.", "actorName": "writer-a" }),
    )
    .await;
  let kept = kept["structuredContent"]["id"].as_i64().unwrap();
  let fixed = server
    .call(
      "brain_memory_fix",
      json!({ "brainId": brain, "memoryId": kept, "actorName": "writer-a" }),
    )
    .await;
  assert_eq!(fixed["structuredContent"]["fixed"], json!(true), "{fixed}");
  let closing = server
    .call(
      "brain_memory_move",
      json!({ "brainId": brain, "memoryId": kept, "status": "done", "actorName": "writer-a" }),
    )
    .await;
  assert_eq!(closing["isError"], json!(true), "{closing}");

  let conditioned = server
    .call(
      "brain_memory_write",
      json!({
        "brainId": brain, "type": "promise", "text": "Paint the back fence.", "actorName": "writer-a",
        "recallCondition": "the fence comes up", "releaseCondition": "the fence is painted",
      }),
    )
    .await;
  assert_eq!(conditioned["structuredContent"]["recallCondition"], json!("the fence comes up"));
  let called_for = server
    .call("brain_memories_list", json!({ "brainId": brain, "situation": "fence comes up" }))
    .await;
  assert_eq!(
    called_for["structuredContent"]["items"][0]["releaseCondition"],
    json!("the fence is painted")
  );

  let missing = server.call("brain_memory_read", json!({ "brainId": brain, "memoryId": id + 9 })).await;
  assert_eq!(missing["isError"], json!(true));
  let said: Value = serde_json::from_str(missing["content"][0]["text"].as_str().unwrap()).unwrap();
  assert_eq!((said["status"].as_u64(), said["code"].as_str()), (Some(404), Some("not-found")));
  let unread = server.call("brain_memory_read", json!({ "brainId": "one" })).await;
  assert_eq!(unread["isError"], json!(true));
  server.stop().await;
}

/// Fails unless the schema's `$defs` are exactly the ones its body refers to, directly or through each other.
fn assert_only_used_definitions(schema: &Value, what: &str) {
  let empty = serde_json::Map::new();
  let definitions = schema["$defs"].as_object().unwrap_or(&empty);
  let mut body = schema.clone();
  body.as_object_mut().unwrap().remove("$defs");
  let mut reached: Vec<String> = Vec::new();
  let mut pending = vec![body];
  while let Some(value) = pending.pop() {
    let mut found = Vec::new();
    collect_references(&value, &mut found);
    for reference in found {
      let name = reference
        .strip_prefix("#/$defs/")
        .unwrap_or_else(|| panic!("{what}: {reference} is not a definition of the schema"));
      let definition = definitions
        .get(name)
        .unwrap_or_else(|| panic!("{what}: {name} is referred to but not defined"));
      if !reached.iter().any(|known| known == name) {
        reached.push(name.to_owned());
        pending.push(definition.clone());
      }
    }
  }
  let mut defined: Vec<&String> = definitions.keys().collect();
  defined.sort();
  reached.sort();
  assert_eq!(
    defined,
    reached.iter().collect::<Vec<_>>(),
    "{what}: its definitions are not exactly the ones it uses"
  );
}

fn collect_references(value: &Value, found: &mut Vec<String>) {
  match value {
    Value::Object(object) => {
      if let Some(Value::String(reference)) = object.get("$ref") {
        found.push(reference.clone());
      }
      object.values().for_each(|value| collect_references(value, found));
    }
    Value::Array(values) => values.iter().for_each(|value| collect_references(value, found)),
    _ => {}
  }
}
