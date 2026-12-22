//! The Noberro agent tools as an MCP server: Streamable HTTP behind a bearer token, or stdio.
//!
//! [`mcp`] adapts [`noberro_agents::Agents`] to MCP, [`server`] serves it, [`auth`] and [`token`] guard the
//! HTTP endpoint, and [`setup`] prints the commands that add the server to agent harnesses.

pub mod auth;
pub mod conversation;
pub mod mcp;
pub mod server;
pub mod setup;
pub mod token;

pub use mcp::McpServer;
