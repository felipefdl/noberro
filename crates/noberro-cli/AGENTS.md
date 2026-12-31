# crates/noberro-cli

The `noberro` binary: `main.rs` parses arguments (clap) and serves MCP through `noberro-mcp-server`; `voice.rs` runs the headless voice commands (`talk`, `say`, `button`, `key`) over `noberro-session`; `remote.rs` runs `pair`, `devices`, and the listener `talk` serves while `[remote] enabled`, over `noberro-remote`. `noberro --help` lists the commands.

## Conventions

- Logs go to stderr, so stdout stays the MCP channel in `stdio` mode. `NOBERRO_LOG` overrides the log filter.
- `voice.rs` drives a `Session` and prints its events. Resolve `--profile` by case-insensitive display name to a stable id for this run only. Missing selection falls back to the active profile; a bad name or empty collection is an error. Bind the session, keys and remote route to the same profile.
- Resolve `button` within that profile by exact id first, then case-insensitive display name. Reject an unknown button before opening audio or reading provider credentials.
- `load_settings` migrates the released token before persisting first-run or migrated settings. A parse, credential or save failure stops the command.
- Pin `serve`, `stdio`, `setup` and `token` to the profile selected by name or active when invoked. Use that profile's Herdr launch settings. Recheck its sharing permissions and token before forwarding Ask. Never follow a later profile switch or replay a failed request.
- `talk` serves all enabled profiles on one address. Reuse the voice session for its id and create other profiles' sessions on demand with `foreground(false)`. Ask is a silent text turn.
- `--key-file` (or `NOBERRO_KEY_FILE`) supplies a provider key for one run without the keychain. Tests and live checks use it; `noberro key set` writes the real keychain.
- A new or changed subcommand or flag updates the command table under the README's "The `noberro` command" heading in the same change.

## Tests

`tests/mcp_sources.rs` runs the session's MCP tool source against this crate's own binary over stdio and against the HTTP router. Give child processes a temporary home, a config file named by `NOBERRO_CONFIG` (the only redirect Windows honors), an explicit profile and an unreachable hc executable. Use `MemorySecrets` for token routing and rotation.

```sh
just task noberro-cli
cargo run -p noberro-cli -- serve --profile Coding --bind 127.0.0.1:3041   # requires External apps on this profile
cargo run -p noberro-cli -- say --no-audio --key-file <path> 'what are my agents doing?'   # live: real provider, real hc
```
