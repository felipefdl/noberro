# crates/noberro-mcp-server

`noberro_agents::Agents` as an MCP server: `mcp.rs` adapts it to rmcp, `server.rs` serves Streamable HTTP or stdio, `auth.rs` and `token.rs` guard the HTTP routes, and `setup.rs` prints the commands that add the server to agent harnesses.

## Conventions

- The adapter stays thin: tool names, descriptions, schemas, hints, and instructions come from `Agents`.
- Keep `initialize` instructions short (`Agents::intro`): clients may cut or omit them. Both the intro and `skill`'s description tell the model to call `skill` before any other tool.
- The implementation name reported to clients is `noberro` (`IMPLEMENTATION_NAME`); harnesses register the server as `herdr` (`setup::SERVER_NAME`).
- The token file is read on every request, so a rotation applies at once. The token arrives as an `Authorization: Bearer` header or as the last path segment (`/mcp/<token>`) for clients that cannot send a header, so a request path is as secret as the token.

## Tests

`tests/http.rs` runs a real listener on an ephemeral port with `fake-hc-for-server` and `fake-herdr-app-for-server`, this crate's builds of the `noberro-agents` fakes.

```sh
just task noberro-mcp-server
```
