//! The herdr-core agent tools of Noberro: a client for herdr-core (`hc`), the task-level tools over it, and the
//! overview and watch state, with no transport of their own.
//!
//! [`Agents`] is the whole API: [`Agents::tool_defs`] lists the tools with their JSON Schemas, [`Agents::call`] runs
//! one by name with JSON arguments, [`Agents::watch`] long-polls for agents that finished or need the person,
//! [`Agents::instructions`] is the text that tells a model how to use them, and [`Agents::intro`] is the short text
//! that sends a model to the `skill` tool for it. A transport (the MCP server, a voice session) adapts these to its
//! own protocol.
//!
//! [`hc`] talks to herdr-core through `hc connect`, its line-delimited JSON-RPC 2.0 transport. [`window`] drives the
//! Herdr app window through `herdr-app`: every agent `start_agent` starts gets a tab in a space there and is shown.

pub mod harness;
pub mod hc;
pub mod memory;
pub mod names;
pub mod overview;
pub mod shape;
pub mod tools;
pub mod voice;
pub mod window;

pub use tools::{
  ASK_NOBERRO, Agents, DigestScreen, ExternalTools, KNOWN_AGENT_COMMANDS, Mention, Pace, Programs, SESSION_HEADER,
  ToolDef, ToolOutcome, WatchResult, tool_defs,
};
pub use window::Window;
