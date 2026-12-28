# Noberro

Noberro coordinates coding agents under herdr-core (`hc`) by voice and chat. The computer owns one conversation across devices. Ending voice leaves the shared transcript, context, and agent monitoring intact. Only an explicit reset starts over. The same tools are served to other agent harnesses over MCP. Pre-1.0.

Product intent: [`VISION.md`](VISION.md). Read it before changing product behavior; keep confirmed product decisions there and detailed specs separate.

## Crates

- `crates/noberro-agents`: the agent tools with no transport: the `hc connect` client, the tool catalog and `Agents` API, output shaping, and the one wrapper of the Herdr app's `herdr-app` command. See `crates/noberro-agents/AGENTS.md` before adding or changing a tool, an hc call, or a start in the window.
- `crates/noberro-audio`: echo-cancelled microphone capture and playback at 24 kHz mono, and the `probe` measurements. See `crates/noberro-audio/AGENTS.md` before touching the capture chain, device callbacks, or a default.
- `crates/noberro-session`: the `Session` actor, shared conversation history, voice and chat providers, tool sources, prompts, config, and secrets. See `crates/noberro-session/AGENTS.md` before changing conversation behavior, a provider, a prompt, or session tests.
- `crates/noberro-mcp-server`: `Agents` over MCP (Streamable HTTP behind a bearer token, or stdio) and harness setup. See `crates/noberro-mcp-server/AGENTS.md`.
- `crates/noberro-remote`: paired devices: the private CA, pairing, and the TLS HTTP/2 listener the Apple apps talk to. See `crates/noberro-remote/AGENTS.md` before changing pairing, the listener, a wire message, or the wire audio.
- `tailcat/`: a separate Cargo workspace for the optional paired-device tunnel. See `tailcat/AGENTS.md` before changing the Mac helper or its pipes.
- `crates/noberro-cli`: the `noberro` binary. See `crates/noberro-cli/AGENTS.md`.
- `crates/noberro-app`: the macOS menu bar app (GPUI) and its packaging and self-update. See `crates/noberro-app/AGENTS.md` before touching the app, its `bundle/` scripts, or the updater.
- `apple/`: the iPhone app (with CarPlay and a Live Activity) and the Apple Watch app over the Swift package `apple/NoberroKit`. See `apple/AGENTS.md` before any Swift or Xcode change.

Dependencies point one way: `noberro-agents` and `noberro-audio` depend on no workspace crate; `noberro-session` on those two; `noberro-mcp-server` on `noberro-agents`; `noberro-remote` on `noberro-session`; the two binaries, `noberro-cli` and `noberro-app`, on what they wire. `rmcp` and `axum` stay out of `noberro-agents`; `rustls`, `rcgen`, `hyper`, and `qrcode` stay inside `noberro-remote`. Behavior lives in the library crates; the binaries parse, wire, and present.

## Conventions

- Reach hc only through `noberro-agents`' `HcClient`, which spawns `hc connect` (line-delimited JSON-RPC 2.0). `hc schema` is the method and type reference.
- Tools never expose hc's `machine.exec`, `file.*`, or `on` (other machines).
- Tool names, argument shapes, and output formats change by clean cutover: rename or reshape in place and update the tests and the README tool table in the same change.
- Text a model reads (a prompt, a tool description or argument doc, the `skill` guide, an instruction inside a tool result) states the same rules in several places for different readers. Read `docs/prompts.md` before changing any of it: it lists every place each rule is stated, and all of them are re-checked in the same change.
- Use a heading per topic and one direct rule per bullet for the editable catch-up and the fixed rules around personal preferences. Keep the provider-specific headings and order in `docs/prompts.md`. Never save a generated prompt as the person's preferences.
- `docs/remote-protocol.md` is the contract between `noberro-remote` and the Apple apps. A change to it, the Rust side, and the Swift side land together.
- Secrets reach no log, test output, or report: the MCP bearer token (nor a request path that contains it), provider API keys, a pairing token, an offer URI, a private key.
- `just check` passes on macOS, Linux, and Windows for the whole workspace, `noberro-app` included (CI runs all three). Platform-only code sits behind `cfg` with a working path elsewhere; Unix file modes behind `cfg(unix)`.
- `unsafe_code` is denied workspace-wide. `unsafe` exists only in `crates/noberro-app/src/platform.rs`, `crates/noberro-audio/src/macos/permission.rs`, and `crates/noberro-session/src/screen/pointer.rs`, each under an `allow` or `expect` of `unsafe_code` with a `reason`; new native calls go into one of those files.
- Logging has two depths: INFO for the everyday log, `tracing::debug!` for the detailed log that `[app] debug_logs` turns on. Code never reads the setting.
- Rust tests reach no real hc, Herdr window, keychain, clipboard, config folder, provider API, or audio device: each crate's `AGENTS.md` names its fakes. Tests run with `TZ=UTC` under nextest (the `just` recipes set both).
- Names in code, tests, and examples are made up: Jordan Park, `jpark@example.com`, Studio, `studio.local`.
- UI never shifts as content arrives or state changes: text and controls sit in reserved slots of fixed size, in the menu bar app and the Apple apps alike.

## Commands

```sh
just check                               # the gate CI runs: fmt-check, lints-inherit, deny, audit, machete, clippy, test
just task noberro-agents                 # clippy and tests for one crate while a change is in progress
just t noberro-agents 'test(restart)'    # a nextest filter within one crate
just fmt                                 # format the workspace
just apple-check                         # the Apple gate (macOS with Xcode); not part of `just check`
```

## Safety with a live hc

The hc core on a development machine is in use. When testing against it:

- Send, press keys in, interrupt, kill, remove, or label only terminals you started. Listing and reading any terminal is fine.
- Leave the server alone: never run `hc server stop`, `hc server restart`, or `hc update`.
- Name your own test terminals `noberro-test-<something>` and run something harmless in them (`cat`, `sh -c 'echo ready; sleep 300'`), never a real coding agent. Kill and remove every one of them before you finish; `hc ls --all --table` then shows none.

## Release

- Commit subjects are conventional, `type(scope): description` with `!` before the colon for a breaking change, because the publish workflow turns the commits since the last published release into its release notes.
- `main` always builds for iOS and watchOS: Xcode Cloud archives every push to `main` for TestFlight (workflow `TestFlight`, product `Noberro`), so a Swift or `apple/project.yml` change passes `just apple-check` before it lands.
- `just release <version>` is the whole desktop release. A stable version (`X.Y.Z`) needs its `CHANGELOG.md` section first; a version with a `-` (`0.3.0-rc.1`) needs none and stays a draft prerelease. A published release is never modified: fix forward with a new version.
- Told to release:
  1. Pick the version from the commits since the latest published release (`gh release view --json tagName --jq .tagName`, then `git log --oneline <tag>..main`): a `feat` or a `!` raises the minor version, anything else the patch. With no published release yet, the version is the one `[workspace.package]` already holds, and `just release` tags `HEAD` without a bump commit.
  2. Unless `CHANGELOG.md` already has it, add `## <version> - <YYYY-MM-DD>` (today's date) at the top with one `- ` line per user-visible change, in user terms (the section opens the GitHub release notes), and commit it as `docs(changelog): <version>`.
  3. Run `just check` on the clean `main` and fix what fails.
  4. Run `just release <version>`. It bumps `[workspace.package].version`, runs `cargo update -w`, commits `chore(release): v<version>`, tags `v<version>`, and pushes the commit and the tag atomically. A rejected push (`origin/main` moved on) leaves the local tag: `git tag -d v<version>`, rebase, run it again.
  5. Watch the tag's publish run to green: `gh run watch "$(gh run list --workflow publish.yml --branch v<version> --limit 1 --json databaseId --jq '.[0].databaseId')" --exit-status` (the run appears a few seconds after the push). A failed run is re-run with `gh run rerun <id> --failed`: a draft release gets its notes and files again, a published one is never touched.
  6. Confirm the release is published with its assets: `gh release view v<version> --json isDraft,isPrerelease,assets` shows `isDraft` false for a stable version. For a stable version the same run's `homebrew` job writes `Casks/noberro.rb` in `felipefdl/homebrew-tap`; when only that job failed, `gh workflow run homebrew.yml -f tag=v<version>` redoes it.
- Read `docs/release.md` before touching packaging, signing, notarization, `.github/workflows/publish.yml`, the updater, or the Homebrew cask.

## Rules (from actual mistakes)

1. A commit builds on its own: after a rename or a bulk edit, `git status --short` shows no untracked file the change needs before you commit.
2. rustls keeps one crypto provider, `aws-lc-rs`. With `ring` compiled in next to it and no provider chosen, rustls panics and every voice connection dies silently. After adding or changing a dependency, `cargo tree -p noberro-app -i ring` on macOS answers `nothing to print`.
3. Tune voice behavior only through the model's instructions or provider parameters. Forward audio, text and calls as they arrive. Never wait for a transcript, a window read or a second model to approve a call. Checking the foreground or requiring a spoken name blocked clear follow-ups. Keep tool access and argument validation in the tools. Neither the app nor a prompt filters out other people: that made voice miss and delay real requests. The person mutes.
4. Treat voice timing as a release requirement. When capture, turn detection, prompts or playback change, exercise the affected providers with synthetic speech before release. Speak during startup, interrupt a long answer and ask for an action followed by a short question. Check the floating status and measure time to silence and first audible reply, not just transcript or server timestamps. Follow `docs/prompts.md`. A missed request, talking over the person or a delayed tool call blocks release. Report missing live coverage rather than treating offline tests as a pass.

## Deferred changes

Each entry is a change that waits on an event. Act on one only when your task carries out its event (updating all dependencies carries out each one's update) or the user says it happened; otherwise skip this section and check nothing. When the event holds, make the change in the same task, apart from the task's other changes (its own commit when you commit), and name it in your summary; then delete the entry, and this section with its last entry, leaving no note about the change in this file. Leave the entry when the event does not hold or cannot be confirmed, or the change is only partly done; report what remains.

- When RustSec recognizes the `zbus` 5.19.1 backport or the lockfile no longer needs it: remove the `RUSTSEC-2026-0724` exception from `deny.toml` and `justfile`, including `_zbus-backport`. Check: `cargo audit` without an ignore no longer reports `RUSTSEC-2026-0724`.
