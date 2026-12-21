# crates/noberro-mcp-server

`noberro_agents::Agents` as an MCP server: `mcp.rs` adapts it to rmcp, `server.rs` serves Streamable HTTP or stdio, `auth.rs` and `token.rs` guard the HTTP routes, and `setup.rs` prints the commands that add the server to agent harnesses.

## Conventions

- The adapter stays thin: tool names, descriptions, schemas, hints, and instructions come from `Agents`.
- The `instructions` of `initialize` are `Agents::intro`, a few sentences that send the model to the `skill` tool: clients cut long instructions or never show them, and a tool result reaches every model whole.
- The implementation name reported to clients is `noberro` (`IMPLEMENTATION_NAME`); harnesses register the server as `herdr` (`setup::SERVER_NAME`).
- The token file is read on every request, so a rotation applies at once. The token arrives as an `Authorization: Bearer` header or as the last path segment (`/mcp/<token>`) for clients that cannot send a header, so a request path is as secret as the token.

## Tests

`tests/http.rs` runs a real listener on an ephemeral port with `fake-hc-for-server` and `fake-herdr-app-for-server`, this crate's builds of the `noberro-agents` fakes.

```sh
just task noberro-mcp-server
```
