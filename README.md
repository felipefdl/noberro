# Noberro

Noberro is a voice coworker for someone who works at their computer with coding agents. It lives in the menu bar, listens, and talks back like a colleague looking at the same screen: it can look at what is on the screen when you ask, and it knows which agent you have in front. Unlike a colleague, it also sees what every coding agent under herdr-core (`hc`) is doing: it reads their screens, sends them work, and tells you when one is ready.

A conversation is yours: it stays open until you end it, by saying goodbye, with the shortcut, or with a click. With xAI, which bills a voice session by its duration, Noberro drops its connection after 20 seconds in which nobody spoke and connects again at your first word, with what was said so far: the conversation stays open and silence is not billed. While a conversation is open, the floating panel shows how long it has been open, an estimate of what it has cost by xAI's published prices, and how many characters of it the model holds.

When an agent the conversation worked with (one it sent work to or checked on) finishes, becomes blocked, or fails, Noberro tells you at the next pause; other agents' news waits until you ask what is new or for a catch-up. With Watch on, every agent's news is told, and Noberro opens a conversation on its own to tell it. Turn Watch on or off from the menu bar app or the shortcut, or by voice: asking to be told when something is ready turns it on (the voice tool `turn_on_watch`), and asking not to be told about agents anymore turns it off (`turn_off_watch`) while the conversation goes on.

hc keeps programs running in terminals that outlive the window or session that started them. Noberro talks to it through `hc connect`, hc's own JSON-RPC transport, and offers a few task-level tools on top. The `noberro` command also serves those tools as an MCP server, over Streamable HTTP guarded by a bearer token or over stdio, so any MCP client, such as a chat app or another coding agent, can start agents, send them tasks, wait for them, and read what they printed.

## Requirements

- [herdr-core](https://github.com/herdrdev/herdr-core), terminals for coding agents, installed with `hc` on `PATH` (or pass `--hc <path>`).
- The [Herdr desktop app](https://github.com/herdrdev/herdr-app), with `herdr-app` on `PATH`, to start agents: every agent `start_agent` starts gets a tab in its window.
- Rust 1.100 or later to build, and CMake with a C compiler (libopus, the audio codec of paired devices, is built from source).

## Install

Prebuilt builds for Macs with Apple Silicon are published on [GitHub Releases](https://github.com/felipefdl/noberro/releases). A release has:

- `Noberro_<version>_aarch64.dmg`: the menu bar app, signed and notarized. Open it and drag Noberro to Applications. It updates itself.
- `noberro_<version>_aarch64-apple-darwin.tar.gz`: the `noberro` command, signed and notarized, with the third-party license notices. Put `noberro` somewhere on your `PATH`.

To build from source, with the requirements above:

```sh
cargo install --path crates/noberro-cli   # the noberro command
just app                                  # the menu bar app, as target/release/bundle/Noberro.app
just run-app                              # the same, then opens it
```

`just app` needs [just](https://github.com/casey/just) and Xcode's command line tools. It signs the app ad hoc; set `NOBERRO_SIGNING_IDENTITY` to an Apple Development identity to keep the microphone permission across rebuilds. An app built from source does not update itself.

The iPhone and Apple Watch apps have no public download. Build them from `apple/` with Xcode: `just apple-gen` generates the project with [XcodeGen](https://github.com/yonaskolb/XcodeGen), and `just apple-check` runs their format lint, tests, and simulator builds. Device builds need your team in `apple/Local.xcconfig`; see [apple/AGENTS.md](apple/AGENTS.md).

## Quick start

Start the server on this computer:

```sh
noberro serve
```

It listens on `http://127.0.0.1:3040/mcp`. The first run creates a bearer token in the per-user configuration folder (`noberro/token` under `~/Library/Application Support` on macOS, `~/.config` on Linux, `%APPDATA%` on Windows).

Then add it to a client. `noberro setup` prints the command for each supported harness with the token filled in; each one registers the server under the name `herdr`:

```sh
noberro setup               # every harness, with what to do with each command
noberro setup claude-code   # only the Claude Code command
noberro setup codex         # Codex cannot send a header: the token goes in the address
noberro setup json          # a standard {"mcpServers": ...} object for other clients
```

Supported harnesses: `claude-code`, `codex`, `grok`, `pi`, `omp`, `hermes`, `openclaw`, `antigravity`, and `json`.

For a client that starts its MCP servers itself, use stdio instead. It needs no token:

```json
{ "mcpServers": { "herdr": { "command": "noberro", "args": ["stdio"] } } }
```

## Use from another device

By default the server accepts connections from this computer only. To reach it from a phone or another computer on the same network, bind every interface:

```sh
noberro serve --bind 0.0.0.0:3040
```

Then run `setup` with the address the other device uses:

```sh
noberro setup json --endpoint http://192.168.1.20:3040/mcp
```

Read the security section below before doing this.

## Pair a phone, watch, or car

The Noberro app on an iPhone (with its CarPlay scene) and on an Apple Watch talks through the session running on this computer: the device is the microphone, the speaker, and a small status screen, and everything else (the voice provider, the tools, the agents) stays here. It reaches the computer on the local network or over a VPN; audio travels as Opus (about 32 kbit/s for the assistant's voice), so a watch that reaches the network through its phone over Bluetooth keeps up.

Pair a device once:

```sh
noberro pair
```

It shows a QR code to scan with the app. The menu bar app does the same in Settings, Devices: a switch that lets paired devices connect (with the address they reach), extra addresses for pairing codes, Pair, and the paired devices with Remove. The code works once, for 5 minutes. If paired devices are off, `pair` turns on `[remote] enabled` in the config file and says so. A device can only connect while the listener runs: `noberro talk` or the menu bar app serves it while `[remote] enabled` is on. `pair` waits until the device pairs and prints its name.

The code lists the addresses to try, in order: those given with `--host`, then `[remote] hosts` from the config file, then, while the listener binds every interface (the default `0.0.0.0`), this computer's IPv4 addresses and its `.local` name; bound to one address, that address only. To reach the computer over a VPN, name its VPN address:

```sh
noberro pair --host studio.tail1234.ts.net
```

A watch without a camera pairs through a phone already paired with this computer.

The iPhone app pairs with several computers: scan each one's code. The name at the top of its talk screen is the computer it talks with, the one used last; tap it to pick another paired computer or to pair one more. Talk, Catch me up, CarPlay, and Settings (its speaking speed, the same setting as the menu bar app's, for every device; addresses; Unpair) use that computer. Each paired computer also shows up as its own Talk and Catch me up shortcut, so the Action button, Siri, Spotlight, and the Shortcuts app can start a conversation with a given computer. The watch pairs with several computers too, each through the iPhone: Pair with iPhone, or Pair another computer in the watch's Settings, offers the iPhone's computers the watch does not have yet and asks which when there are several. The watch's Settings lists its computers; tap one to talk with it. It also changes the selected computer's speaking speed, the same setting as the menu bar app's, for every device, and has a Boost that plays the voice louder than the watch's own volume reaches, on that watch only.

```toml
[remote]
enabled = true              # serve paired devices
bind = "0.0.0.0:3440"       # where they connect
hosts = ["studio.tail1234.ts.net"] # addresses pairing codes name first
```

One device holds the conversation at a time. While it does, the computer's microphone and speakers are closed and the device's are used; when it hangs up, the conversation ends and the next one uses the computer's audio again. A device that loses its connection has 20 seconds to come back to the same conversation.

The apps are built from `apple/` with Xcode 27 (`just apple-gen` generates the project; see `apple/AGENTS.md`). They run on iOS 27 and watchOS 27. The CarPlay scene needs Apple's entitlement for voice-based conversational apps on a real car or phone; the simulator runs without it.

## Commands

| Command | What it does |
| --- | --- |
| `noberro serve [--bind <addr:port>]` | Streamable HTTP at `/mcp` and `/mcp/<token>`, plus a public `GET /health` that answers `ok`. |
| `noberro stdio` | The same tools on stdin and stdout, without a token. |
| `noberro token [show\|rotate]` | Prints the token, or replaces it. A running server accepts only the new token from the next request on. |
| `noberro setup [<harness>] [--endpoint <url>]` | Prints the command that adds the server to a harness. |
| `noberro key set <provider>` / `key clear <provider>` | Stores a voice provider's API key, read from stdin, in the system keychain, or removes it. `<provider>` is `xai` or `openai`. |
| `noberro talk` | A voice session on the microphone and speakers, printing what happens, until Ctrl+C. With `[remote] enabled`, it also serves paired devices. |
| `noberro pair [--host <addr-or-name>]...` | Shows a QR code that pairs a phone or watch, and waits until one pairs or the code expires. |
| `noberro devices` | Lists the paired devices with their ids. |
| `noberro devices remove <id-or-name>` | Unpairs a device. It can no longer connect, and a conversation it holds ends within seconds. |

`serve` and `stdio` also take:

- `--read-only`: offer only `check_agents`, `watch_agents`, `ignore_agents`, `unignore_agents`, `list_agents`, `list_templates`, and `read_agent`. The ignore tools change only this server's own memory.
- `--hc <path>` (or `NOBERRO_HC`): the `hc` executable.

Logs go to stderr. `NOBERRO_LOG` sets the level, for example `NOBERRO_LOG=debug`.

## Voice providers

The voice commands (`talk`, `say`, `brief`) and the menu bar app talk through one of two providers: xAI (`xai`) or OpenAI (`openai`). A config file without a `provider` line uses xAI.

Each provider keeps its own API key in the system keychain and its own settings block (`[providers.xai]`, `[providers.openai]`: model, voice, language, and options), so both can be set up at once and switching never changes or removes the other's. OpenAI has a backend model as well, and no X search.

Switch providers from the menu bar app: the Provider submenu shows the one in use and lists the others, and one without a key is marked as not set up and opens Settings instead. The Provider menu in Settings switches too, and the page then shows that provider's key, model, voice, and options. A switch is saved as `provider` in the config file and applies to the next conversation; an open conversation moves to it once it is quiet. The CLI has no switch command: set `provider = "openai"` (or `"xai"`) in `config.toml`.

To hear a voice before a conversation, use the play button beside the Voice menu in Settings; choosing a voice in the menu plays it too. The sample is one short sentence in the language set on that page (the system's language when it is blank; English for a language with no sentence written for it), played on the configured output. xAI speaks it through its text-to-speech API (about half a second); OpenAI has no speech endpoint for its Live voices, so a short Live session speaks it (about seven seconds, billed as Live session time). Each sample is kept until the app quits, so playing it again is free. Samples are off while a conversation is open.

A short tone plays the moment you open a conversation, on whichever device holds it, so you know Noberro is listening before the voice model has connected; a conversation Noberro opens on its own (a Watch announcement) starts without it. Pick the tone in Settings or set `start_tone` under `[audio]` in `config.toml`: `blip` (the default), `pip`, `rise`, `step`, `double`, `climb`, `lift`, or `off`.

## Logs

The menu bar app writes one log file per launch to `~/Library/Logs/noberro/` (`app-YYYYMMDD-HHMMSS.log`) and keeps them for 90 days; `app.log` in that folder is always the launch that runs.

Debug logs (Settings, General, or `debug_logs = true` under `[app]` in `config.toml`) records a conversation in detail, to find out why something was slow or went wrong: every event exchanged with the voice provider with its time, function calls and tool results in full, the prompts a conversation opens with, and what the app decided at each step. It applies at once, to the app and to the voice commands. Audio is never written to the log, and neither are API keys, the MCP token, or MCP headers. Expect 1 to 1.5 MB of log for ten minutes of conversation with it on.

## Tools

| Tool | What it does |
| --- | --- |
| `check_agents` | An overview for "check my agents": a headline counting agents by state, then the agents active in the last `within_hours` (default 12, up to 720) plus blocked and error agents whatever their age, ordered blocked, failed, finished, still working, idle. Each line gives the project, the program and session title (a name from the session's first request, not what the agent did), the state of its latest turn, and the end of its screen: what it last said, or what is on its screen now while it works (longer for the first three that stopped); it ends with the address. Older agents are counted in one closing line. By default only agents that changed since the last check; `scope: "all"` lists every agent in the window. `latest: true` returns only the most recently active agent with more of what it last said. `project` with `scope: "all"` ignores the window and gives every agent in that project a full entry. |
| `watch_agents` | A long poll for apps that wait in the background. The first call returns a cursor; each later call passes it back and returns as soon as an agent finishes, becomes blocked, or hits an error (one spoken-ready sentence per agent, with what it last said), or after `wait_seconds` (default 25, up to 50) with no updates. The cursor carries the state, so the server keeps nothing per client. |
| `ignore_agents` | Hides agents, or every agent in a project, from `check_agents` until they change, or with `until: "forever"` until shown again. |
| `unignore_agents` | Shows ignored agents again. |
| `list_agents` | Live agent terminals: project, name, status (`working`, `blocked`, `done`, `idle`, `error`, `none`), seconds since the status changed, program, folder, session title, and a handle for tool calls. `all` adds the ones that exited. |
| `list_templates` | hc templates: ready-made agent roles by name and description. |
| `start_agent` | Starts a template or a command line in the Herdr window and shows it there, with an optional first task, project (`cwd`), and tab name: a new tab in the project's space (the space on its folder, else one whose agent works in it, else one on its repository's root or, for a git worktree, the main checkout's), or a new space named after the folder when none matches. `cwd` is the project the person named, matched as heard against the window's spaces and the projects agents work in; a name that matches none is an error that asks which folder, and nothing starts. With no `cwd` (work that belongs to no project) the agent starts in `/tmp`, in its space or a new one. A closed window is opened first; when it cannot be opened or `herdr-app` is missing, nothing is started and the answer says why. The window runs the program in your login shell. A template runs its command with its instructions ahead of the task as the first message. `program` is optional: left out, it starts the default program (`default_program` under `[agents]` in the voice app's settings, Default program on its Agents page), and with no default set it answers that the person must be asked which program to start; `serve` and `stdio` have no default. A task worded as a report about the person ("The user wants…") is refused and nothing starts: it must read as the person would type it. Returns the handle and the space it is in. |
| `send_message` | Types a message into an agent, written in the language of that agent's conversation (English when unknown). `agent` (here and in the other tools) takes a project, a name, words of the session title, or a handle; a misheard name resolves to the one clearly closest, and the result says which it used. With `wait_seconds` (up to 50), also waits for the turn to end and returns the end of the screen. Text worded as a report about the person ("The user wants…") is refused and nothing is sent: it must read as the person would type it. |
| `read_agent` | The last lines of an agent's screen and history, without padding, borders, runs of blank lines, or an agent's input box at the bottom (a closing line says when it was left out): 40 by default, up to 200, capped near 8,000 characters. |
| `wait_agent` | Waits up to 50 seconds for an agent to stop working and says whether it did. For a program that reports no status, it waits for the screen to stay unchanged for 4 seconds instead. |
| `interrupt_agent` | Presses the agent's stop key to end its current turn. |
| `stop_agent` | Ends the agent's program. |

`check_agents` remembers what it reported and which agents are ignored in `noberro/state.json` under the per-user state folder (`~/.local/state` on Linux; the local data folder on macOS and Windows). Deleting it only means the next check reports every agent again.

Work is asynchronous: start or send, then wait or read later. Agents started through Noberro live in the Herdr window, in a tab of a space, and keep running after Noberro exits.

## Security

A client that holds the token can do anything these tools allow, on this computer, as your user account:

- start any program or shell command line in any folder, including coding agents that edit files and run commands;
- type text into any live hc terminal, including shells and agents that Noberro did not start;
- read the screen and history of any hc terminal, which can contain code, file contents, and secrets that were printed;
- interrupt or stop any hc terminal.

Treat the token like a password for your account. `--read-only` limits a client to listing and reading, and screens can still show secrets.

The HTTP server has no TLS: requests, the token, and screen text travel unencrypted. On `127.0.0.1` that traffic stays on this computer. With `--bind 0.0.0.0`, anyone who can see the network traffic can read the token and use it, so bind a LAN address only on a network you trust, or put the server behind a VPN or a TLS proxy. Clients that cannot send a header put the token in the URL path, where proxies and client logs may record it; prefer the header form where the client supports it.

If the token leaks, run `noberro token rotate` and set up each client again.

A paired device can do what the person can do by voice at the computer: hold a conversation with the session, and through it use every tool the session offers, the agent tools above included, and read or change the computer's speaking speed. It cannot read the token or reach the MCP endpoint. Pairing sets up mutual TLS with a certificate authority private to this computer: the device makes its own key, which never leaves it, and the computer signs a certificate for it; the computer's certificate is checked against the same authority. The QR code carries a one-time token that expires after 5 minutes, so show it only to the device you are pairing. The pairing files (the authority's key, the listener's key, the paired devices) live in `noberro/remote` in the per-user configuration folder, readable only by your account.

`noberro devices` lists the paired devices; `noberro devices remove <id-or-name>` unpairs one at once and ends a conversation it holds. Remove a device you lost or gave away.

To report a vulnerability in Noberro, see [SECURITY.md](SECURITY.md).

## Development

The workspace has these crates:

- `noberro-agents`: the agent tools with no transport. `Agents::tool_defs` lists them with their JSON Schemas, `Agents::call` runs one by name with JSON arguments, `Agents::watch` long-polls for agents that finished or need the person, and `instructions` is the text that tells a model how to use them.
- `noberro-mcp-server`: those tools as an MCP server, with the bearer token and client setup.
- `noberro-audio`: microphone capture and playback with echo cancellation and noise suppression.
- `noberro-session`: the voice session, its providers, tool sources, and config.
- `noberro-remote`: paired devices: the private certificate authority, pairing, and the listener devices talk to (the wire contract is [docs/remote-protocol.md](docs/remote-protocol.md)). `cargo run -p noberro-remote --example loopback` runs the listener over a scripted conversation and a speaking speed held in memory (adjustable, starting at 1) for the app's tests (`--name` names the computer, Studio by default; `--answer-seconds N` and `--answer-voice speech` make longer, speech-like answers).
- `noberro-app`: the menu bar app.
- `noberro-cli`: the `noberro` command.

The gate is `just check`: formatting, lint inheritance, `cargo deny`, `cargo audit`, `cargo machete`, clippy with warnings as errors, and the tests. CI runs it on pushes to `main` and on pull requests. See [AGENTS.md](AGENTS.md) for the project's conventions.

## License

[MIT](LICENSE.md)
