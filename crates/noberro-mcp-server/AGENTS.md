# crates/noberro-mcp-server

`noberro_agents::Agents` as an MCP server: `mcp.rs` adapts it to rmcp, `server.rs` serves Streamable HTTP or stdio, `auth.rs` and the host resolver guard the HTTP routes, and `setup.rs` prints the commands that add the server to agent harnesses.

## Conventions

- The adapter stays thin: tool names, descriptions, schemas, hints, and instructions come from `Agents`.
- Keep `initialize` instructions short. When direct tools exist, `Agents::intro` and `skill`'s description tell the model to call `skill` first. Ask alone needs no guide.
- Apply the same grants to `initialize`, `tools/list` and `tools/call`. Read-only access and the hosted session header each exclude `ask_noberro`. None grants direct tools. Exercise the empty Ask-only catalog as well as the direct and combined choices in `tests/http.rs`.
- The implementation name reported to clients is `noberro` (`IMPLEMENTATION_NAME`); harnesses register the server as `herdr` (`setup::SERVER_NAME`).
- Resolve the bearer header or final path segment through `server::Endpoints` on every request, including on persistent connections. The host maps it to one enabled profile with a constant-time comparison. Refuse unknown, revoked and disabled tokens without falling back to the active profile.
- Keep one listener for all enabled profiles. `serve_live` takes a new snapshot without rebinding while the address stays the same. Reject requests resolved against a retired snapshot.
- Strip credentials from request metadata before calling rmcp. Never log a token, request URI, setup command or credential-bearing header.

## Tests

`tests/http.rs` runs an in-memory token resolver and a real listener on an ephemeral port with `fake-hc-for-server` and `fake-herdr-app-for-server`, this crate's builds of the `noberro-agents` fakes.

```sh
just task noberro-mcp-server
```
