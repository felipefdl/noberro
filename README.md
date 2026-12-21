<br/>
<p align="center">
  <img src="assets/icon.png" width="128" alt="Noberro app icon">
</p>

<h1 align="center">Noberro</h1>

<p align="center">A voice coworker that sees what your coding agents are doing.</p>

---

Noberro sits with you at your computer. It lives in the menu bar, listens, and talks back like a colleague looking at the same screen: it can look at what is on the screen when you ask, and it knows which agent you have in front. Unlike a colleague, it also sees every coding agent running under [herdr-core](https://github.com/herdrdev/herdr-core): it reads their screens, sends them work, and tells you when one is ready.

- **A conversation is yours.** It stays open until you end it: say goodbye, press the shortcut, or click.
- **Keeps track of the agents.** When an agent the conversation worked with finishes, gets blocked, or fails, Noberro tells you at the next pause.
- **Goes with you.** The iPhone app (with CarPlay) and the Apple Watch app hold the same conversation away from the desk.
- **An MCP server too.** The `noberro` command serves the agent tools to any MCP client, so a chat app or another coding agent can start agents, send them tasks, wait for them, and read what they printed.

## Features

- **Menu bar app.** Talk, Brief me, Watch, Mute microphone, the voice provider, and Settings, from the menu bar or from global shortcuts. A floating panel shows what Noberro hears and says.
- **Sees the screen.** On request, Noberro looks at the window in front (`look_at_screen`) or hands a screenshot to an agent (`show_screen_to_agent`).
- **Starts and steers agents.** Starts a template or a command line in a tab of the [Herdr desktop app](https://github.com/herdrdev/herdr-app), types tasks into running agents, interrupts or stops them.
- **Catch-ups.** Brief me speaks where your agents stand. With Watch on ("Tell me when an agent is ready" in the menu, or ask out loud), Noberro opens a conversation on its own to tell you about any agent.
- **Two voice providers.** xAI or OpenAI, each with its own key, model, voice, and options. Switch from the menu.
- **No billing for silence.** With xAI, which bills a voice session by its duration, the connection rests after 20 seconds in which nobody spoke and comes back at your next word, with what was said so far. The panel shows the time, an estimated cost, and how much context the model holds.
- **Other MCP servers.** Give the conversation more tools from your own MCP servers, over Streamable HTTP or stdio, in Settings, MCP servers.
- **Updates itself.** The latest published release installs in the background, then the menu offers **Restart to update to \<version\>**.

## Requirements

- A Mac with Apple Silicon and macOS 13 or later, for the prebuilt app and command.
- [herdr-core](https://github.com/herdrdev/herdr-core), with `hc` on `PATH`. Noberro talks to it through `hc connect`.
- The [Herdr desktop app](https://github.com/herdrdev/herdr-app), with `herdr-app` on `PATH`, to start agents: each one gets a tab in its window.
- An API key from [xAI](https://x.ai/api) or [OpenAI](https://platform.openai.com/), for the voice.

## Install

```sh
brew install --cask felipefdl/tap/noberro
```

Or download from [Releases](https://github.com/felipefdl/noberro/releases):

- `Noberro_<version>_aarch64.dmg`: the menu bar app, signed and notarized. Open it and drag Noberro to Applications.
- `noberro_<version>_aarch64-apple-darwin.tar.gz`: the `noberro` command, signed and notarized, with the third-party license notices. Put `noberro` somewhere on your `PATH`.

To build either one yourself, see [Build from source](#build-from-source).

## First run

1. Open Noberro. It has no Dock icon; look for its waveform in the menu bar.
2. Choose **Settings...**, then **Voice**: pick a provider and paste its API key. The key goes to the system keychain, never to the config file. From a terminal, `noberro key set xai` (or `openai`) reads it from stdin.
3. Press `Ctrl+Alt+Space`, or choose **Talk**, and allow the microphone when macOS asks.

macOS asks for two more permissions the first time they are needed:

- **Screen & System Audio Recording**, the first time you ask Noberro to look at the screen.
- **Accessibility**, to pause and resume what is playing while you talk (**Pause media while talking** in Settings, off by default).

A short tone plays when a conversation opens, so you know Noberro is listening before the voice model has connected. Pick another tone, or none, in Settings.

## The `noberro` command

| Command | What it does |
| --- | --- |
| `noberro serve [--bind <addr:port>]` | Serves the MCP server over Streamable HTTP at `/mcp`, behind the bearer token, plus `GET /health`. Default `127.0.0.1:3040`. |
| `noberro stdio` | Serves the same tools on stdin and stdout, without a token. |
| `noberro setup [<harness>] [--endpoint <url>]` | Prints the command that adds the server to a harness: `claude-code`, `codex`, `grok`, `pi`, `omp`, `hermes`, `openclaw`, `antigravity`, or `json`. Without one, lists them all. |
| `noberro token [show\|rotate]` | Prints the token, or replaces it. Running servers accept only the new one from the next request on. |
| `noberro key set\|clear <provider>` | Stores a voice provider's API key, read from stdin, in the system keychain, or removes it. `<provider>` is `xai` or `openai`. |
| `noberro talk` | A voice session on the microphone and speakers, printing what happens, until Ctrl+C. With paired devices on, it also serves them. |
| `noberro brief [--no-audio]` | Speaks a catch-up of where your agents stand, then exits. `--no-audio` prints it only. |
| `noberro say [--no-audio] <turn>...` | Sends typed turns to a voice session in order and prints what the assistant said and each tool call. `sleep:N` waits N seconds; `stop` ends the session and `talk` opens the next one. |
| `noberro pair [--host <addr-or-name>]...` | Shows a QR code that pairs a phone or watch, and waits until one pairs or the code expires. |
| `noberro devices [list]` | Lists the paired devices with their ids. |
| `noberro devices remove <id-or-name>` | Unpairs a device. A conversation it holds ends within seconds. |

- `serve` and `stdio` take `--read-only` (see [Tools](#tools)) and `--hc <path>` (or `NOBERRO_HC`) for the `hc` executable.
- `talk`, `brief`, and `say` take `--key-file <path>` (or `NOBERRO_KEY_FILE`) to read the provider key from a file for one run instead of the keychain.
- Logs go to stderr. `NOBERRO_LOG` sets the level, for example `NOBERRO_LOG=debug`.

## MCP server

### Set it up

```sh
noberro serve
```

It listens on `http://127.0.0.1:3040/mcp`. The first run creates a bearer token in `noberro/token` under the per-user configuration folder (`~/Library/Application Support` on macOS, `~/.config` on Linux, `%APPDATA%` on Windows).

Then add it to a client. `noberro setup` prints the command for each harness with the token filled in, and each one registers the server as `herdr`:

```sh
noberro setup claude-code   # one harness
noberro setup codex         # Codex cannot send a header: the token goes in the address
noberro setup json          # a standard {"mcpServers": ...} object for other clients
```

A client that starts its MCP servers itself can use stdio, which needs no token:

```json
{ "mcpServers": { "herdr": { "command": "noberro", "args": ["stdio"] } } }
```

To reach the server from another device, bind every interface and give `setup` the address that device uses. Read [Security](#security) first.

```sh
noberro serve --bind 0.0.0.0:3040
noberro setup json --endpoint http://192.168.1.20:3040/mcp
```

The menu bar app serves the same endpoint while **Share my agent tools** is on in Settings, Other clients (`[endpoint] enabled`, off by default). That page also copies the token and each harness command.

### Tools

Work is asynchronous: start or send, then wait or read later. Agents started through Noberro live in the Herdr window and keep running after Noberro exits.

| Tool | What it does | `--read-only` |
| --- | --- | --- |
| `skill` | The guide to the tools below: what each one is for and how to work with agents through them. The server's instructions and the tool's own description tell a model to call it before any other tool. | yes |
| `check_agents` | An overview for "check my agents": a headline counting agents by state, then each recent agent with its project, state, and the end of its screen. By default only the agents that changed since the last check. | yes |
| `read_agent` | The last lines of an agent's screen and history: 40 by default, up to 200. | yes |
| `list_agents` | Live terminals, including shells: project, name, status (`working`, `blocked`, `done`, `idle`, `error`, `none`, `finished`), program, folder, session title, and a handle. `all` adds the ones that exited. | yes |
| `list_templates` | hc templates: ready-made agent roles by name and description. | yes |
| `start_agent` | Starts a template or command line in a Herdr tab, with an optional first task, project name or folder (`cwd`), and tab name. | |
| `send_message` | Types a message into an agent, and with `wait_seconds` (up to 50) waits for the turn to end. `agent` takes a project, a name, words of the session title, or a handle. | |
| `wait_agent` | Waits up to 50 seconds for an agent to stop working and says whether it did. | |
| `interrupt_agent` | Presses the stop key to try to cancel the current turn and reports what happened. The program may exit, keep working, or give no indication either way. | |
| `stop_agent` | Ends the agent's program. | |
| `ignore_agents` | Hides agents, or every agent in a project, from `check_agents` until they change, or with `until: "forever"` until shown again. | yes |
| `unignore_agents` | Shows ignored agents again. | yes |
| `watch_agents` | A long poll: returns as soon as an agent finishes, becomes blocked, or hits an error, or after `wait_seconds` (up to 50). The cursor carries the state, so the server keeps nothing per client. | yes |

`check_agents` keeps what it reported and which agents are ignored in `noberro/state.json` under the per-user state folder. Deleting it only means the next check reports every agent again.

## Paired devices

The Noberro app on an iPhone (with its CarPlay scene) and on an Apple Watch talks through the session running on the computer: the device is the microphone, the speaker, and a small status screen, and everything else (the voice provider, the tools, the agents) stays on the computer. It reaches the computer on the local network or over a VPN. Audio travels as Opus, so a watch that reaches the network through its phone over Bluetooth keeps up.

Pair a device once, from **Settings, Devices** in the menu bar app or from a terminal:

```sh
noberro pair                                 # a QR code to scan with the app
noberro pair --host studio.tail1234.ts.net   # name a VPN address first
```

- The code works once, for 5 minutes. `pair` turns on paired devices (`[remote] enabled`) if they are off and says so.
- A device connects only while the menu bar app or `noberro talk` runs.
- A watch without a camera pairs through an iPhone already paired with the computer.
- The iPhone and watch apps pair with several computers. Each paired computer also shows up as its own Talk and Catch me up shortcut for Siri, Spotlight, the Action button, and the Shortcuts app.
- One device holds the conversation at a time, and the computer's microphone and speakers stay closed while it does. A device that loses its connection has 20 seconds to come back to the same conversation.

The apps run on iOS 27 and watchOS 27 and are built from `apple/` with Xcode: see [apple/AGENTS.md](apple/AGENTS.md). The CarPlay scene needs Apple's entitlement for voice-based conversational apps on a real car or phone; the simulator runs without it. The wire contract is [docs/remote-protocol.md](docs/remote-protocol.md).

## Configuration

Settings in the menu bar app writes `noberro/config.toml` in the per-user configuration folder; the command reads the same file. Every key has a default, so a partial file loads.

```toml
provider = "xai"                 # or "openai"
hotkey = "Ctrl+Alt+Space"

[providers.xai]                  # each provider keeps its own block
voice = "eve"

[audio]
start_tone = "blip"              # off, blip, pip, rise, step, double, climb, lift

[screen]
enabled = true                   # look_at_screen and show_screen_to_agent

[agents]
project_folders = ["~/Projects", "~/Projects/studio"]

[endpoint]
enabled = false                  # the MCP server, from the menu bar app
bind = "127.0.0.1:3040"

[remote]
enabled = false                  # serve paired devices
bind = "0.0.0.0:3440"
hosts = ["studio.tail1234.ts.net"] # addresses pairing codes name first

[[mcp_servers]]                  # more tools for the conversation
label = "docs"
url = "https://mcp.example.com/mcp"
headers = ["Authorization"]      # values live in the keychain
```

- **Providers.** A switch from the menu or Settings is saved as `provider` and applies to the next conversation; the command has no switch, so set `provider` in the file. Settings plays a sample of each voice.
- **Projects.** In Settings > Projects, add the folders that contain your projects. For example, add `~/Projects/studio` to say "Start an agent in billing" for `~/Projects/studio/billing`, even if it's not open in Herdr. Noberro checks only the subfolders directly inside each folder you add. If two projects match, it asks which one you mean. Removing a folder from the list leaves its files alone.
- **Logs.** The menu bar app writes one log per launch to `~/Library/Logs/noberro/` and keeps them 90 days. **Debug logs** in Settings (`[app] debug_logs`) records each conversation in detail. Audio, API keys, the MCP token, and MCP headers never go to a log.

## Security

A client that holds the MCP token can do anything these tools allow, on this computer, as your user account:

- start any program or shell command line in any folder, including coding agents that edit files and run commands;
- type text into any live hc terminal, including shells and agents that Noberro did not start;
- read the screen and history of any hc terminal, which can contain code, file contents, and secrets that were printed;
- interrupt or stop any hc terminal.

Treat the token like a password for your account. `--read-only` limits a client to listing and reading, and screens can still show secrets.

The HTTP server has no TLS: requests, the token, and screen text travel unencrypted. On `127.0.0.1` that traffic stays on this computer. With `--bind 0.0.0.0`, anyone who can see the network traffic can read the token and use it, so bind a LAN address only on a network you trust, or put the server behind a VPN or a TLS proxy. Clients that cannot send a header put the token in the URL path, where proxies and client logs may record it; prefer the header form where the client supports it. If the token leaks, run `noberro token rotate` and set up each client again.

A paired device can do what you can do by voice at the computer, the agent tools included, and read or change the speaking speed. It cannot read the token or reach the MCP endpoint. Pairing sets up mutual TLS with a certificate authority private to the computer: the device makes its own key, which never leaves it, and the computer signs a certificate for it. The QR code carries a one-time token, so show it only to the device you are pairing. Remove a device you lost or gave away with `noberro devices remove <id-or-name>` or from Settings.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Build from source

You need Rust 1.100 or later, CMake with a C compiler (libopus, the audio codec of paired devices, is built from source), Xcode's command line tools, and [just](https://github.com/casey/just).

On Linux, where the `noberro` command and the libraries build, install the development packages they link first (Debian and Ubuntu names):

```sh
sudo apt-get install pkg-config clang libclang-dev libasound2-dev libgtk-3-dev libayatana-appindicator3-dev \
  libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libxcb-randr0-dev libxcb-render0-dev libxcb-shm0-dev \
  libxcb-xfixes0-dev libwayland-dev libegl-dev libgbm-dev libdrm-dev libpipewire-0.3-dev libspa-0.2-dev \
  libfontconfig-dev libfreetype-dev libvulkan-dev
```

```sh
git clone https://github.com/felipefdl/noberro.git
cd noberro
cargo install --path crates/noberro-cli   # the noberro command
just run-app                              # the menu bar app, as target/release/bundle/Noberro.app, then opens it
```

| Command | What it does |
| --- | --- |
| `just app` | Build the menu bar app bundle without opening it |
| `just check` | Quality gate: format, lint inheritance, supply chain, clippy, tests |
| `just apple-gen` | Generate the Xcode project for the iPhone and Apple Watch apps with [XcodeGen](https://github.com/yonaskolb/XcodeGen) |
| `just apple-check` | Format lint, tests, and simulator builds of the Apple apps |

`just app` signs the app ad hoc; set `NOBERRO_SIGNING_IDENTITY` to an Apple Development identity to keep the microphone permission across rebuilds. A build from source does not update itself. Device builds of the Apple apps need your team in `apple/Local.xcconfig`.

The workspace's crates, from the bottom up: `noberro-agents` (the agent tools, no transport), `noberro-audio`, `noberro-session` (the voice session), `noberro-mcp-server`, `noberro-remote` (paired devices), `noberro-app` (the menu bar app), and `noberro-cli` (the `noberro` command). [AGENTS.md](AGENTS.md) maps them in detail.

## More

- [VISION.md](VISION.md): what Noberro is for, and what it is not
- [CHANGELOG.md](CHANGELOG.md): what changed in each release
- [docs/release.md](docs/release.md): how a release is built, signed, and published
- [docs/remote-protocol.md](docs/remote-protocol.md): the protocol between the computer and paired devices

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Sponsors

If Noberro is useful, you can [sponsor the maintainer on GitHub](https://github.com/sponsors/felipefdl).

## License

[MIT](LICENSE.md)
