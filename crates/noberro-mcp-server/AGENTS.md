# crates/noberro-mcp-server

The agent tools as an MCP server: `McpServer` adapts `noberro_agents::Agents` to rmcp, `server.rs` serves it over Streamable HTTP or stdio, and `auth.rs`, `token.rs`, and `setup.rs` cover the bearer token and client setup.

## Conventions

- Keep the adapter thin: tool names, descriptions, schemas, hints, and instructions come from `Agents`; do not restate them here.
- The implementation name reported to clients is `noberro`; `setup` registers the server under the name `herdr`.
