# crates/noberro-agents

The herdr-core agent tools with no transport. `Agents` (`src/tools.rs`) is the whole API; the MCP server and the voice session adapt it to their protocols.

## Modules

- `hc/`: the `HcClient` pool of `hc connect` children (`client.rs`, `conn.rs`), `HcError`, and the typed methods' params and results (`types.rs`).
- `tools.rs` and `tools/`: `Agents`, its `dispatch`, the catalog of names, descriptions, schemas, and hints (`tools/catalog.rs`), the overview tools (`tools/checks.rs`), `watch_agents` (`tools/watch.rs`), and the agent lists and last answers for reports and timers (`tools/digests.rs`). `WatchResult` carries `about` and `shared` beside `updates`, in the same order and outside the tool's output: the agent of each update and whether another live agent shares its project.
- `shape.rs`: tool output, capped at `shape::MAX_CHARS`. `overview.rs`: `check_agents` text. `memory.rs`: the check and ignore state file. `names.rs`: misheard names to known ones. `voice.rs`: the wording check for direct MCP calls.
- `window.rs`: `Window`, the only code that runs `herdr-app`.

## Conventions

- `HcClient` keeps one request in flight per child, because hc answers a connection's requests in order and a slow `terminal.wait` would hold up everything queued behind it. Concurrent calls take another child.
- A tool is a catalog entry in `tools/catalog.rs` plus an arm in `Agents::dispatch`; its arguments are a `Deserialize + JsonSchema` struct beside its handler (`tools.rs` or `tools/`). Its `summary` is its line in what `skill` answers; `None` keeps it out of that list, as for `skill` itself.
- `Agents::with_memory` takes `MemoryFile::for_profile` for assistant tools. Direct MCP calls keep the default file. Never merge profiles' check baselines or ignore lists. Use a temporary directory for memory tests.
- Build direct tools from the authorized profile's Herdr settings, not the foreground assistant. Keep endpoint tokens and profile selection in the host. `Agents::with_conversation` offers Ask only when writable. Read-only Ask alone offers no tools or guide, never direct access.
- `without_assistant` applies the chosen direct access without a conversation. `without_conversation` strips Ask for a hosted connector without changing direct access.
- When direct tools are offered, `Agents::intro` sends the model to `skill`. Its result lists the available tools and includes `Agents::instructions`. Keep external routing instructions out of the assistant's own guide.
- Every text here that a model reads assumes no kind of client: the model may speak or type. See `docs/prompts.md` before changing a description, an argument doc, the guide, or a sentence in a tool result.
- `send_message`'s description keeps its `wait_seconds` sentence last, starting ` With wait_seconds`: the voice session cuts the description there (`WAIT_SENTENCE` in `crates/noberro-session/src/tools/agents.rs`), and no test catches a reworded one.
- An hc failure is a `ToolOutcome` with `is_error` and the `HcError` Display text, never a JSON-RPC or MCP error.
- Waits are capped at `MAX_WAIT_SECONDS` (50 s) per call.
- A new hc method gets typed params and results in `hc/types.rs` that keep only the fields read.
- Every agent `start_agent` starts gets a tab in the Herdr window through `Window::start`, which opens the window when it is closed. When the window cannot be opened or `herdr-app` is missing, nothing starts and the tool says why; there is no detached start through hc, and the profile preview and focus choices do not change this.
- `window.rs` never talks to hc: callers pass hc's terminals in as `Place::workers`. Which space a start goes to is documented on `space_for`; an unmatched project name is an error, never a guess.
- An automatic read never scrolls a program in the person's window. hc scrolls only a full-screen program, and only when it is not `working`, `blocked` or `error`. So `tools/digests.rs` asks a terminal for history only once it is known to answer from scrollback, learned from a one-line history read while the watch poll sees it `working`. Every other terminal, and any that ever answers `stitched`, gives its visible screen alone. The 200-character excerpts of `check_agents`, `watch_agents` and the agent in front always read the visible screen. No model runs in this crate.

## Tests

- `fake-hc` (`tests/support/fake_hc.rs`) stands in for `hc connect`; its module doc lists its flags and canned terminals. Give every new tool behavior a `fake-hc` answer rather than mocking `HcClient`.
- `fake-herdr-app` (`tests/support/fake_herdr_app.rs`) stands in for `herdr-app` with a state file in `$HERDR_APP_HOME`. Tools that do not start agents get a `Window` whose program does not exist.
- Both are `[[bin]]`s here so tests find them through `CARGO_BIN_EXE_*`. `noberro-mcp-server` builds both files and `noberro-session` builds `fake_hc.rs` under their own names, and their tests list and call the tools: after a change to a fake's flags or to the catalog, also run `just task noberro-mcp-server` and `just task noberro-session`.
- Screen text fixtures live in `tests/fixtures/screens/`.

```sh
just task noberro-agents
just t noberro-agents 'binary(start_agent)'
```

## Rules (from actual mistakes)

1. Text for an agent is in the person's own voice. For direct MCP calls, `Agents::call` refuses a report about the person ("The user wants ...") before touching hc or the window. Keep `voice::reports_on_person` narrow so text about a product's users passes. `Agents::call_in_session` leaves wording to the conversation model's instructions.
