# Noberro

A voice coworker: it sits with a person at their computer, talks with them like a colleague looking at the same screen, and, unlike a colleague, sees what their coding agents under herdr-core (`hc`) are doing. Behavior serves that idea: a conversation, whoever opened it, ends only when the person ends it (a spoken farewell, the shortcut, a click), the assistant keeps track of the agents without being asked, and it never talks about its own bookkeeping. The `noberro` command also serves the agent tools over MCP (Streamable HTTP behind a bearer token, or stdio). Platform-agnostic: macOS is the first target, nothing may assume it.

## Layout

- `crates/noberro-agents`: the agent tools with no transport. `hc/` (client for `hc connect`), `tools.rs` (the `Agents` API: `tool_defs`, `call`, `watch`, `instructions`), `tools/catalog.rs` (names, descriptions, schemas, hints), `shape.rs` (tool output and caps), `overview.rs` and `memory.rs` (check and ignore state), `names.rs` (misheard names to known ones), `voice.rs` (refusing text that reports on the person), `window.rs` (the one wrapper of the Herdr app's `herdr-app` command, for starts and the session's peeks). See `crates/noberro-agents/AGENTS.md`.
- `crates/noberro-mcp-server`: the MCP adapter over `Agents` (`mcp.rs`), the HTTP router and stdio (`server.rs`), `auth.rs`, `token.rs`, `setup.rs` (harness commands).
- `crates/noberro-audio`: microphone capture and playback at 24 kHz mono: the WebRTC engine (`cpal`, echo canceller, neural noise suppressor; the default everywhere) and macOS system voice processing, device following, and the `probe` example that measures them. See `crates/noberro-audio/AGENTS.md`.
- `crates/noberro-session`: the voice session: the `Session` actor, voice providers (`xai`), tool sources (agents, MCP), config and secrets. See `crates/noberro-session/AGENTS.md`.
- `crates/noberro-remote`: paired devices (the iPhone app with its CarPlay scene, the Apple Watch app): the private CA and pairing store, the TLS HTTP/2 listener, `/v1/talk`, the `Conversation` seam over the session, and `AudioSwitch`, the session's audio opener that hands the audio to the device holding the conversation. The wire contract is `docs/remote-protocol.md`. See `crates/noberro-remote/AGENTS.md`.
- `crates/noberro-cli`: the `noberro` binary (clap). No behavior beyond argument parsing and wiring.
- `apple/`: the iPhone app (with its CarPlay scene and Live Activity) and the Apple Watch app, thin clients of `noberro-remote` over the shared Swift package `apple/NoberroKit`. See `apple/AGENTS.md`.
- Dependencies point one way: cli -> mcp-server -> agents, cli -> remote -> session, and cli -> session -> agents and audio. `rmcp` and `axum` stay out of `noberro-agents`; `rustls`, `rcgen`, `hyper`, and the QR code crate stay inside `noberro-remote`.
- `crates/noberro-agents/tests/support/fake_hc.rs`: the `fake-hc` stand-in for `hc connect` that the agents and server tests drive. Extend it rather than mocking `HcClient`. `fake_herdr_app.rs` (`fake-herdr-app`) stands in for `herdr-app` the same way, a state file in its `HERDR_APP_HOME`.

## Conventions

- Talk to hc only by spawning `hc connect` (line-delimited JSON-RPC 2.0); never open hc's socket directly. The method and type reference is `hc schema`.
- hc answers requests on one connection in order, so `HcClient` keeps a pool of children with one request in flight each. Do not multiplex concurrent calls onto one child.
- Never expose hc's `machine.exec`, `file.*`, or `on` (other machines) through a tool.
- Every agent Noberro starts gets a place in the Herdr window: `start_agent` starts it through `herdr-app` (`Window::start`) in a tab of a space, created with focus so the window shows it, opening the window when it is closed. There is no detached start through hc: when the window cannot be opened or `herdr-app` is missing, nothing is started and the tool says why. `Agents::new` takes the `Window`, so every caller (the voice session, the app's endpoint, the CLI's `talk`, `serve`, `stdio`) starts this way; `[herdr_app] program` and `home` pick it where a config is at hand, and `[herdr_app] enabled` does not turn it off.
- hc errors become a `ToolOutcome` with `is_error` (MCP: `isError: true`) and a readable message (`HcError` Display), not JSON-RPC errors.
- Tool output is short plain text under `shape::MAX_CHARS`. Waits are capped at 50 s per call.
- Never log the bearer token or a request path that contains it. The server re-reads the token file on every request.
- `docs/remote-protocol.md` is the contract between `noberro-remote` and the Apple apps. Change it, the Rust side, and the Swift side together; never one alone.
- Never log a pairing token, an offer URI, or a key. The listener re-reads paired devices and offers on every request.
- Unix-only details (file modes) sit behind `cfg(unix)` with a working path elsewhere.
- Pre-1.0: tool names, argument shapes, and output formats change by clean cutover. Rename or reshape in place, update tests and the README tool table in the same change, and keep no aliases or compatibility shims.

## Commands

```sh
just check                                    # the gate: fmt, lint inheritance, deny, audit, machete, clippy, tests
just task noberro-agents                  # clippy and tests for one crate while a change is in progress
just t noberro-agents 'test(restart)'     # a filtered subset of one crate's tests
cargo run -p noberro-cli -- serve --bind 127.0.0.1:3041
cargo run -p noberro-remote --example loopback   # the paired-device listener over a scripted conversation
just apple-check                              # the Apple side's gate (macOS with Xcode): format lint, tests, simulator builds
```

## Release

- `just release <version>` bumps `[workspace.package].version`, commits `chore(release): v<version>`, and tags `v<version>` on a clean `main`. It does not push; pushing the tag runs `.github/workflows/publish.yml`, which builds a draft GitHub release. A person writes its notes and publishes it.
- Releases are macOS on Apple Silicon only: the menu bar app's dmg, its update tarball, and the `noberro` command. Packaging lives in `crates/noberro-app/bundle/` (`bundle.sh`, `release.sh`, `licenses.sh`, `Noberro.entitlements`); `licenses.sh` renders the third-party notices with cargo-about from `about.toml` and `about.hbs`.
- Self-update is in `crates/noberro-app/src/updater/`, only in builds made with `NOBERRO_UPDATES=1`. Its minisign public key must match `PACKAGER_SIGN_PRIVATE_KEY`.
- Touching packaging, entitlements, `publish.yml`, or the updater? Read [docs/release.md](docs/release.md).

## Safety with a live hc

The hc core on a development machine is in use. When testing against it:

- Never send, press keys in, interrupt, kill, remove, or label terminals you did not start. Listing and reading are fine.
- Never run `hc server stop`, `hc server restart`, or `hc update`.
- Name your own test terminals with the prefix `noberro-test-` and run something harmless (`cat`, `sh -c 'echo ready; sleep 300'`), never a real coding agent. Kill and remove every one of them before you finish; `hc ls --all --table` must show none.
- Never print the bearer token in logs, test output, or reports.
