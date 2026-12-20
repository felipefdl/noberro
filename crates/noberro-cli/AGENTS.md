# crates/noberro-cli

The `noberro` binary: `main.rs` parses arguments (clap) and serves MCP through `noberro-mcp-server`; `voice.rs` runs the headless voice commands (`talk`, `say`, `brief`, `key`) over `noberro-session`; `remote.rs` runs `pair`, `devices`, and the listener `talk` serves while `[remote] enabled`, over `noberro-remote`. `noberro --help` lists the commands.

## Conventions

- Logs go to stderr, so stdout stays the MCP channel in `stdio` mode. `NOBERRO_LOG` overrides the log filter.
- `voice.rs` only drives a `Session` and prints its events; a behavior it needs goes into `noberro-session`.
- `--key-file` (or `NOBERRO_KEY_FILE`) supplies a provider key for one run without the keychain. Tests and live checks use it; `noberro key set` writes the real keychain.
- A new or changed subcommand or flag updates the command table under the README's "The `noberro` command" heading in the same change.

## Tests

`tests/mcp_sources.rs` runs the session's MCP tool source against this crate's own binary over stdio and against the HTTP router. No hc is reachable there, so tool calls fail cleanly.

```sh
just task noberro-cli
cargo run -p noberro-cli -- serve --bind 127.0.0.1:3041   # a second endpoint beside a running app's 3040
cargo run -p noberro-cli -- say --no-audio --key-file <path> 'what are my agents doing?'   # live: real provider, real hc
```
