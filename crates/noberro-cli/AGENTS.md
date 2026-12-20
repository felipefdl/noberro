# crates/noberro-cli

The `noberro` binary: clap parsing, log setup, wiring `noberro-agents` into `noberro-mcp-server`, the headless voice commands in `voice.rs` (`talk`, `say`, `brief`, `key`) over `noberro-session`, and the paired-device commands in `remote.rs` (`pair`, `devices`, and the listener `talk` serves while `[remote] enabled`) over `noberro-remote`.

## Conventions

- Behavior belongs in the library crates; this crate only parses arguments and calls them. `voice.rs` only drives a `Session` and prints its events.
- `--key-file` (or `NOBERRO_KEY_FILE`) supplies a provider key for one run without the keychain; tests and live checks use it, never `key set`.
- `tests/mcp_sources.rs` runs the session's MCP source against this crate's own binary (stdio) and the HTTP router; it never needs a real hc.
- Logs go to stderr; stdout carries MCP in `stdio` mode and command output elsewhere (`writeln!` on a locked stdout, not `println!`).
