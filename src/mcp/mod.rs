//! The harness plugin's MCP server (docs/boundary-api.md, 「The harness plugin」): the brain's tools over one
//! service, each call made through the brain's client.

mod tools;

use bmo_app_mcp::{About, Server};
use bmo_brain_client::BrainClient;
use schemars::generate::Contract;

pub use tools::{Answered, BrainTool, ToolFailure, tools};

/// What the server tells a harness of itself when it starts.
const INSTRUCTIONS: &str = "Keeps an agent's long-term memory as brains, one an account's and one \
  agent's. Find or make the brain with brain_brains and brain_brain_add, read what a turn should know with \
  brain_recall, judge what is learned with brain_similar and apply it with brain_learn, write with \
  brain_memory_write and brain_memory_version, and close a memory with brain_memory_move. A failure comes back \
  as a tool error carrying the route's status, code and sentence.";

/// The server over the brain the client reaches.
pub fn server(client: BrainClient) -> Server<BrainTool> {
  let about = About {
    name: "bmo-brain",
    version: crate::VERSION,
    instructions: INSTRUCTIONS,
    input: || Contract::Serialize,
    output: || Contract::Serialize,
    missing: |name| format!("There is no tool {name}."),
  };

  Server::new(about, client, tools())
}
