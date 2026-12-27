<br/>
<p align="center">
  <img src="assets/icon.png" width="128" alt="Noberro app icon">
</p>

<h1 align="center">Noberro</h1>

<p align="center">Direct your Herdr agents by voice or chat, in one conversation across devices.</p>

---

Noberro lives in your Mac's menu bar. Ask it to check your coding agents, start one in a project, or pass along a decision. It works with the agents you run under [herdr-core](https://github.com/herdrdev/herdr-core). It knows which agent is in front and can look at your screen when you ask.

- **Talk or type.** Speak and hear the answer, or type and get a silent reply. Both appear in chat. Ending voice leaves the conversation intact.
- **Keeps track of the agents.** When an agent you're discussing replies, Noberro explains what it found, what remains open and which option it recommends when there's enough evidence. Other alerts stay brief.
- **Pick up on another device.** Talk on your Mac, follow up in writing on your iPhone, then continue by voice on Apple Watch or CarPlay.
- **Continue in another app.** An MCP client can join the same conversation. You can also let it manage agents directly, or give it only the direct tools.

## Features

- **Menu bar app.** Talk with `Ctrl+Alt+Space`. The floating panel has microphone and end-call buttons. Drag its top row to move it, or point at the row and click the small mark at its left edge to minimize it to the orb. The menu also offers Brief me, Agent notifications, the provider, and Settings.
- **Chat.** The menu shows the number of unread agent updates next to **Chat**. Open Chat from the menu, press `Ctrl+Alt+C`, or click the chat bubble to jump to the first unread update and clear the count. Click **Talk** at the top to start voice. Close Chat or press Escape to collapse it without losing your draft or ending voice.
- **Mini mode.** Choose **Minimize to orb** from Chat's **⋯** menu or the menu bar. Drag the orb anywhere. Click it to start or end voice, or click the small button at its edge to return to the floating panel. Its wave has the panel's colors. A crossed-out microphone replaces the wave while you are muted, and a pause mark while the connection rests. Captions appear below the orb and disappear after a pause. Right-click the orb for **Expand to panel**, **Open Chat**, **Mute microphone**, and the other menu bar actions. The menu bar also offers **Expand to panel** while the orb is showing. Set **Toggle orb** in **Settings → Shortcuts** to switch between the floating panel and the orb.
- **Sees the screen on request.** Ask Noberro to look at the window in front (`look_at_screen`) or send a screenshot to an agent (`show_screen_to_agent`). The model is instructed to share the picture only when you ask it to share.
- **Starts and steers agents.** Start an agent in a [Herdr desktop app](https://github.com/herdrdev/herdr-app) tab, send it work, interrupt it or stop it. Say "tell it to fix that" without repeating the name, even if another agent is in front.
- **Personal instructions.** Use **Settings > Instructions > Conversation** to set tone, detail and terminology. Your preferences apply alongside Noberro's built-in rules, at the next pause in voice or your next message in Chat. If you saved a copy of the old built-in prompt, the editor keeps it for review. Replace it with just your preferences to use them again.
- **Background updates.** With agent tools enabled, Noberro checks for new work and revisits active agents about every two minutes, even with notifications off. It sends changed visible terminal output to your provider's text model for summaries, which can incur charges. It skips ignored agents and doesn't scroll terminals, capture your desktop or open voice for a refresh. Voice and Chat use the same notes.
- **Catch-ups.** **Brief me** highlights what changed in the work you discussed, what went wrong and what needs your decision. Ask about the news, or say "What were we talking about before that?" to return to the earlier discussion, even on your next call. Choose what the briefing covers in **Settings > Instructions > Catch-up**.
- **Agent notifications.** Turn this on in the menu or by voice for updates when any agent needs input, fails, or finishes a turn. During voice, Noberro waits for six seconds of quiet. Outside voice, you get a notification and a summary in Chat by default. In **Settings > Agents > When voice is off**, you can choose speech instead, or both. Click a notification to open Chat, **Show agent** to switch to that terminal, or **Talk** to discuss the update. Turning notifications off never ends a call.
- **Timed checks.** Ask "Check the billing agent in five minutes" or "Check the build every ten minutes until it passes." Each check reads that agent's current status and visible output. Checks repeat only when requested. A new timer replaces the previous one for that terminal. Ask to cancel it, close the agent, or start a new conversation to stop it. Timers survive hanging up, not quitting Noberro.
- **Three voice providers.** You can start speaking at the opening tone. You don't need a wake word. With Grok and Muse, speaking cuts off playback immediately. xAI, OpenAI, and Muse hear everything the microphone picks up. Other people's speech appears in Chat, and it can get an answer or start an action. Mute when you're not talking to Noberro.
- **No billing for silence.** With xAI and Muse, which bill a voice session by its duration, the connection rests after 20 seconds in which nobody spoke and comes back at your next word, with what was said so far. The panel shows the time, an estimated cost, and how much context the model holds.
- **Connectors.** Add your own MCP servers over Streamable HTTP or stdio in **Settings > Connectors**. New and imported connectors and their tools start off. Turn on the connector and only the tools you need.
- **Updates itself.** The latest published release installs in the background, then the menu offers **Restart to update to \<version\>**. To check right away, use **Check for updates** in **Settings > About**.

## Requirements

- A Mac with Apple Silicon and macOS 13 or later, for the prebuilt app and command.
- [herdr-core](https://github.com/herdrdev/herdr-core), with `hc` on `PATH`. Noberro talks to it through `hc connect`.
- The [Herdr desktop app](https://github.com/herdrdev/herdr-app), with `herdr-app` on `PATH`, to start agents: each one gets a tab in its window.
- An API key from [xAI](https://x.ai/api), [OpenAI](https://platform.openai.com/), or [Meta](https://dev.meta.ai/) for voice and chat. Muse uses Model API credits, separate from a Muse Code subscription.

## Install

```sh
brew install --cask felipefdl/tap/noberro
```

Or download from [Releases](https://github.com/felipefdl/noberro/releases):

- `Noberro_<version>_aarch64.dmg`: the menu bar app, signed and notarized. Open it and drag Noberro to Applications.
- `noberro_<version>_aarch64-apple-darwin.tar.gz`: the signed and notarized `noberro` command and its Tailcat helper, with third-party notices. Put `noberro` on your `PATH`. To use Tailcat, keep `noberro-tailcat` in the same directory.

To build either one yourself, see [Build from source](#build-from-source).

## First run

1. Open Noberro. It has no Dock icon; look for its waveform in the menu bar.
2. Choose **Settings...**, then **Voice**: pick a provider and paste its API key. The key goes to the system keychain, never to the config file. From a terminal, `noberro key set xai` (or `openai` or `meta`) reads it from stdin.
3. Choose **Chat** to type without microphone access, or press `Ctrl+Alt+Space` to talk and allow the microphone when macOS asks.

macOS asks for two more permissions the first time they are needed:

- **Screen & System Audio Recording**, the first time you ask Noberro to look at the screen.
- **Accessibility**, to pause and resume what is playing while you talk (**Pause media while talking** in Settings, off by default).

A short tone plays when voice opens, so you know Noberro is listening before the voice model has connected. Pick another tone, or none, in Settings.

If the voice provider doesn't connect within 10 seconds, Noberro shows **Reconnecting** and retries automatically.

## One conversation

Ask by voice, "Have the billing agent fix the failed test." Later, open chat on your paired iPhone and type "What did it find?" You can read the answer without starting voice. Open voice again on any device to follow up.

The menu bar app saves the last 200 completed transcript lines, including spoken turns, as plain text in `noberro/conversation.json` beside `config.toml`. It restores recent context when it restarts. The model gets a bounded excerpt, not the full history. After 12 hours without a new line, the model no longer gets the old ones and starts from what your agents are doing now; chat still shows them. Starting a new conversation clears the saved transcript and context for everyone connected to that computer. It does not stop your agents.

## The `noberro` command

| Command | What it does |
| --- | --- |
| `noberro serve [--bind <addr:port>] [--tools <mode>]` | Serves MCP over Streamable HTTP at `/mcp`, behind the bearer token, plus `GET /health`. Default `127.0.0.1:3040`. Use a different port from the app to forward chat to it. |
| `noberro stdio [--tools <mode>]` | Serves the selected tools on stdin and stdout. The client does not need a token. |
| `noberro setup [<harness>] [--endpoint <url>]` | Prints the command that adds the server to a harness: `claude-code`, `codex`, `grok`, `pi`, `omp`, `hermes`, `openclaw`, `antigravity`, or `json`. Without one, lists them all. |
| `noberro token [show\|rotate]` | Prints the token, or replaces it. Running servers accept only the new one from the next request on. |
| `noberro key set\|clear <provider>` | Stores a voice provider's API key, read from stdin, in the system keychain, or removes it. `<provider>` is `xai`, `openai`, or `meta`. |
| `noberro talk` | A voice session on the microphone and speakers, printing what happens, until Ctrl+C. With paired devices on, it also serves them. |
| `noberro brief [--no-audio]` | Speaks a catch-up of where your agents stand, then exits. `--no-audio` prints it only. |
| `noberro say [--no-audio] <turn>...` | Sends typed turns to a voice session in order and prints what the assistant said and each tool call. `sleep:N` waits N seconds; `stop` ends the session and `talk` opens the next one. |
| `noberro pair [--host <addr-or-name>]...` | Shows a QR code that pairs a phone or watch, and waits until one pairs or the code expires. |
| `noberro devices [list]` | Lists the paired devices with their ids. |
| `noberro devices remove <id-or-name>` | Unpairs a device. A conversation it holds ends within seconds. |

- `serve` and `stdio` use the saved **External apps** choice at startup. Override it with `--tools ask`, `--tools all`, or `--tools agents` (see [Tools](#tools)), or use `--read-only` to limit access to listing and reading. Set `--hc <path>` or `NOBERRO_HC` for a different `hc` executable.
- `talk`, `brief`, and `say` take `--key-file <path>` (or `NOBERRO_KEY_FILE`) to read the provider key from a file for one run instead of the keychain.
- Logs go to stderr. `NOBERRO_LOG` sets the level, for example `NOBERRO_LOG=debug`.

## MCP server

### Set it up

In **Settings > External apps**, turn on **Enable MCP server** and choose which [tools](#tools) to share. Choose **Add to an app** and copy the setup command or JSON. The default address is `http://127.0.0.1:3040/mcp`. You can also run `noberro talk` with `[endpoint] enabled = true` to share its conversation.

The first run creates a bearer token in `noberro/token` under the per-user configuration folder (`~/Library/Application Support` on macOS, `~/.config` on Linux, `%APPDATA%` on Windows).

Then add it to a client. `noberro setup` prints the command for each harness with the token filled in, and each one registers the server as `herdr`:

```sh
noberro setup claude-code   # one harness
noberro setup codex         # Codex cannot send a header: the token goes in the address
noberro setup json          # a standard {"mcpServers": ...} object for other clients
```

A client that starts its own MCP servers can use stdio:

```json
{ "mcpServers": { "herdr": { "command": "noberro", "args": ["stdio"] } } }
```

`noberro stdio` and `noberro serve` forward `ask_noberro` to the running app or `noberro talk` using the configured address and local token. They never open a separate conversation. They run direct agent tools themselves, so `noberro stdio --tools agents` works without the app. Give `serve` a different port from the conversation host. Before exposing that second endpoint on the network, read [Security](#security):

```sh
noberro serve --bind 0.0.0.0:3041
noberro setup json --endpoint http://192.168.1.20:3041/mcp
```

### Tools

Choose **Tools** in **Settings > External apps**. Reconnect clients that cache the tool list after a change.

| Tools | `--tools` | When to choose it |
| --- | --- | --- |
| **Ask Noberro only** (default) | `ask` | Continue the same chat across apps. Clients get just `ask_noberro`, with no separate guide to load. |
| **Ask Noberro + agent tools** | `all` | Use Noberro normally, but have the option to say "Bypass Noberro and list the agents directly." The `skill` guide tells clients to use `ask_noberro` unless you explicitly request direct control. |
| **Agent tools only** | `agents` | Let the other app manage agents itself. It gets `skill` and the direct tools, without `ask_noberro` or access to your conversation through it. |

`ask_noberro` sends a silent chat message using your model, instructions, and conversation history. Both the request and answer appear in Chat. You can ask a follow-up from another app or device. If the conversation is busy or unavailable, the client should report the error rather than repeat the work.

Direct calls skip Noberro's model and personal instructions and stay out of Chat. Agent work is asynchronous: start or send, then wait or read later. Agents started through Noberro live in the Herdr window and keep running after Noberro exits.

Timed checks belong to the shared conversation. You can request them through `ask_noberro`, by voice, or in Chat. The assistant uses `set_timer(agent, minutes, reason, repeat)` and `cancel_timer(agent)`. `repeat` defaults to false. The reason includes any condition for stopping. These aren't direct MCP tools.

Agent reads and background summaries send visible terminal text to the model, including the input area. Autocomplete suggestions, placeholders, and unsent drafts look like ordinary text. Noberro asks the model to ignore them in summaries. You can still ask it to read what's in the input area.

If you correct a prompt you already sent, Noberro sends the replacement to the original agent, even if you switched windows. If the agent is still working, Noberro presses its stop key and sends the correction only if the turn stops. If the agent is waiting for an answer or permission, answer it first. A correction does not rewind the conversation or undo changes.

| Tool | What it does | `--read-only` |
| --- | --- | --- |
| `skill` | The guide to using direct agent tools. When available, call it once before using the other tools. | yes |
| `ask_noberro` | Sends `request` to the shared conversation and returns Noberro's answer. | |
| `check_agents` | An overview for "check my agents": a headline counting agents by state, then each recent agent with its project, state, and the end of its screen. By default only the agents that changed since the last check. | yes |
| `read_agent` | The last lines of an agent's screen and history, including visible input: 40 by default, up to 200. | yes |
| `list_agents` | Live terminals, including shells: project, name, status, program, folder, session title, and a handle. `done` means the agent finished a turn and is still live. `all=true` adds exited terminals (`finished`) after the live ones. You can read their history but can't show or close them. | yes |
| `list_templates` | hc templates: ready-made agent roles by name and description. | yes |
| `start_agent` | Starts a template or command line in a Herdr tab, with an optional first task, project name or folder (`cwd`), and tab name. | |
| `send_message` | Types a message into an agent. `agent` takes a project, name, words of the session title or handle. You can pass `t7` or copy `[handle t7]` from a result. A shell requires its exact handle. Delivery alone doesn't mean work started. `wait_seconds` (up to 50) waits for the turn to end. | |
| `correct_message` | Takes back a sent prompt. Pass the complete replacement in `text` or omit it for none. `retraction` supplies the take-back sentence in the agent's language when sending a replacement after delivery. Wrong agent? Retract there, then use `send_message` for the right agent. For an older prompt, set `earlier=true` and include everything still needed from later messages. This removes the last message if queued, then stops the running turn. Otherwise, removing the last queued message leaves the running turn alone. With no queue, either mode stops a running turn. Refuses if it cannot identify the queued message. Never undoes changes. | |
| `wait_agent` | Waits up to 50 seconds for an agent to stop working and says whether it did. | |
| `interrupt_agent` | Presses the stop key to try to cancel the current turn and reports what happened. The program may exit, keep working, or give no indication either way. | |
| `stop_agent` | Asks the agent's program to exit and reports whether it stopped. | |
| `ignore_agents` | Hides agents or a project from checks and notifications across apps, until they change or, with `until: "forever"`, until shown again. An exact name wins. A partial project name must be unambiguous. | yes |
| `unignore_agents` | Shows ignored agents again, using the same name matching. | yes |
| `watch_agents` | A long poll: returns as soon as an agent finishes, becomes blocked, or hits an error, or after `wait_seconds` (up to 50). The cursor carries the state, so the server keeps nothing per client. | yes |

`check_agents` keeps what it reported and which agents are ignored in `noberro/state.json` under the per-user state folder. Deleting it only means the next check reports every agent again.

## Paired devices

The iPhone and Apple Watch apps connect to the computer over the local network or a VPN. On iPhone, you can also [use Tailcat](#try-tailcat-on-iphone) to pair and connect over cellular. The providers, tools and agents stay on the computer. Voice travels as Opus so a watch connected through its phone over Bluetooth can keep up. Update the computer and Apple apps together: they must speak the same protocol.

Pair a device once, from **Settings, Devices** in the menu bar app or from a terminal:

```sh
noberro pair                                 # a QR code to scan with the app
noberro pair --host studio.tail1234.ts.net   # name a VPN address first
```

- The code works once, for 5 minutes. `pair` turns on paired devices (`[remote] enabled`) if they are off and says so.
- A device connects only while the menu bar app or `noberro talk` runs.
- On iPhone, tap the microphone to talk or **Chat** to read and type. Closing Chat keeps your draft and leaves voice as it was.
- Use the iPhone Lock Screen or your car's Bluetooth call controls to mute or hang up. Hanging up ends voice and keeps your chat. Tap a Noberro call in **Phone > Recents** to start Talk with the last computer you selected.
- To give iOS a photo for Noberro calls, tap **Settings > Show Noberro's logo on calls** on your iPhone. If you approve, a read-only Noberro card appears in Contacts. Noberro can't read your personal contacts. Tap the same button to remove the card.
- With the card enabled, Noberro uses 555-0100 for caller ID so a car that syncs the card over Bluetooth can show the name and logo. **Don't dial the number.** It's reserved for fictional use in the North American Numbering Plan, but it could reach someone elsewhere. Start voice from Noberro instead.
- On Apple Watch, tap **Pair with iPhone** after pairing your iPhone with the computer. You can cancel while you wait. If the iPhone doesn't answer, open Noberro on it and tap **Retry** on the watch.
- Start voice with Noberro open on your watch. When you mute the microphone, the watch shows **Muted** instead of **Listening**. You can still hear replies.
- If the microphone doesn't start after an automatic retry, keep Noberro open and tap **Talk** again. Dismiss the message to get back to the conversation shortcut.
- The iPhone and watch apps pair with several computers. Each paired computer also shows up as its own Talk and Catch me up shortcut for Siri, Spotlight, the Action button, and the Shortcuts app.
- Multiple devices can follow chat at once. Only one holds voice. While a paired device holds voice, the computer's microphone and speakers stay closed. A dropped voice stream has 20 seconds to reconnect. Chat loads the latest messages when it reconnects.

The apps run on iOS 27 and watchOS 27 and are built from `apple/` with Xcode: see [apple/AGENTS.md](apple/AGENTS.md). The CarPlay scene needs Apple's entitlement for voice-based conversational apps on a real car or phone; the simulator runs without it. The wire contract is [docs/remote-protocol.md](docs/remote-protocol.md).

### Try Tailcat on iPhone

Tailcat is experimental and off by default. It lets an iPhone reach your Mac from another network without a VPN. Tailcat uses public relays to connect and can switch to a peer-to-peer path. Relays can see IP addresses and traffic timing, but they can't read your messages or listen to your audio.

1. Build the Mac app with `just app` (stable Rust 1.100.1 or newer, CMake and `jq`). For iPhone, install Xcode and XcodeGen, run `just apple-gen`, then open `apple/Noberro.xcodeproj` in Xcode. Swift Package Manager downloads the Tailcat client. For a debug build of `noberro talk`, run `just tailcat` to put the helper next to the command.
2. On the Mac, open **Settings > Devices**, turn on **Let paired devices connect** and **Tailcat (experimental)**, then wait for **Ready**.
3. Click **Pair** and scan the code on your iPhone. Keep it private. It works once and expires after five minutes.

A code marked **Wi-Fi or cellular** works on either network. If Tailcat is unavailable, you can still pair over your local network or VPN. Choose **New code** when Tailcat is ready if you need to pair over cellular.

An iPhone paired with Tailcat starts in **Automatic**. It tries your Mac directly over Wi-Fi or VPN first and uses Tailcat if it can't reach the Mac. In **Settings > Connection**, **Connected via** shows which route chat and voice are using.

Under **Mode**, choose **Direct only** to stop using Tailcat or **Tailcat only** to use only the tunnel. You can switch back to **Automatic** without pairing again. The iPhone remembers your choice for each computer, even after a restart.

Already paired, or scanned a code from `noberro pair`? Choose **Automatic** while your iPhone can reach the Mac over Wi-Fi or VPN. That one-time setup doesn't require a new code. Apple Watch always connects directly. Turning off Tailcat on the Mac stops it for every phone. Unpair a phone to revoke its access.

Both apps use the same [tailcat-rust](https://crates.io/crates/tailcat-rust) release. Run `just tailcat-test` on a Mac to test pairing and connecting through Tailcat with the direct route blocked. It uses public relays, temporary keys, scripted replies and synthetic audio. The regular tests don't contact Tailcat relays.

## Configuration

Settings in the menu bar app writes `noberro/config.toml` in the per-user configuration folder; the command reads the same file. Every key has a default, so a partial file loads.

```toml
provider = "xai"                 # or "openai" or "meta"
hotkey = "Ctrl+Alt+Space"
instructions = "Use short answers." # optional preferences for voice and Chat

[app]
agent_delivery = "notifications" # outside voice: notifications, speech, or both
chat_hotkey = "Ctrl+Alt+C"       # empty string disables the shortcut
orb_hotkey = ""                  # optional, for example "Ctrl+Alt+O"; so are brief_hotkey, watch_hotkey,
                                 # mute_hotkey, new_conversation_hotkey, context_hotkey, and settings_hotkey

[providers.xai]                  # each provider keeps its own block
voice = "eve"

[providers.meta]                 # Muse
voice = "jade"
backend_model = "muse-spark-1.3"

[audio]
start_tone = "blip"              # off, blip, pip, rise, step, double, climb, lift

[screen]
enabled = true                   # look_at_screen and show_screen_to_agent

[agents]
project_folders = ["~/Projects", "~/Projects/studio"]

[endpoint]
enabled = false                  # the MCP server in the menu bar app or noberro talk
tools = "ask"                    # ask, all, or agents
bind = "127.0.0.1:3040"

[remote]
enabled = false                  # serve paired devices
tailcat = false                  # also accept Tailcat connections from enrolled phones
bind = "0.0.0.0:3440"
hosts = ["studio.tail1234.ts.net"] # addresses pairing codes name first

[[mcp_servers]]                  # more tools for the conversation
label = "docs"
url = "https://mcp.example.com/mcp"
headers = ["Authorization"]      # values live in the keychain
enabled = false                  # turn on the connector separately from its tools
enabled_tools = []               # tool names to share
hosted_approved = []             # with route = "provider", selected tools approved to run automatically
all_tools = false                # share every tool, including new ones, on This Mac only
```

- **Connectors.** Choose **Test connection** and select individual tools. With **Voice provider**, approve the tools the provider may run automatically. Tools that can change things or lack a read-only declaration need confirmation when you enable them. Old **All tools** selections don't grant access through a provider. Review them in **Settings > Connectors**. On **This Mac**, an interrupted call is retried only if the server marked it read-only. Check an unknown outcome before repeating the action.
- **Language.** For Grok transcription use a region for Portuguese (`pt-BR` or `pt-PT`) and Spanish (`es-MX` or `es-ES`). A language without a supported hint can still guide replies while Grok detects speech.
- **Providers.** A switch from the menu or Settings is saved as `provider` and applies to the next conversation; the command has no switch, so set `provider` in the file. Settings plays a sample of each voice.
- **Muse.** The cost estimate covers [connected voice time](https://dev.meta.ai/docs/pricing-rate-limits), not text model tokens, images, or web searches. For MCP connectors, choose **This Mac**. Muse can't run connectors through **Voice provider** or search X.
- **Speaking speed.** Set the pace in Settings > Voice or on a paired device. xAI applies the multiplier directly. GPT-Live and Muse treat it as a request. GPT-Live can slow down, but settings above 1x may make little difference. Changes take effect at the next quiet moment.
- **Reasoning.** xAI always uses high reasoning effort for voice and chat. For OpenAI and Muse, **Backend reasoning effort** in Settings > Voice affects both voice and chat. On selects high effort. Off (the default) selects low or none, depending on the backend model.
- **Projects.** In Settings > Projects, add the folders that contain your Git projects. Noberro looks only at direct subfolders with a `.git` directory or file, so linked worktrees count too. For example, add `~/Projects/studio` to say "Start an agent in billing" for `~/Projects/studio/billing`, even if it's not open in Herdr. If two projects match, Noberro asks which one you mean. Removing a folder from the list leaves its files alone.
- **Logs.** The menu bar app writes one log per launch to `~/Library/Logs/noberro/` and keeps them 90 days. Look for `voice admission` to see which speech got an answer. Logs can contain everything said while the microphone was on, and tool results. **Debug logs** in Settings (`[app] debug_logs`) adds wire details. Treat logs as private. Noberro omits audio, API keys, the MCP token and MCP headers.

## Security

A client that holds the MCP token can use the tools you share on this computer, as your user account. Depending on your selection, it can:

- ask Noberro about your conversation, add messages to it, and use the tools enabled for chat through your provider account;
- start any program or shell command line in any folder, including coding agents that edit files and run commands;
- type text into any live hc terminal, including shells and agents that Noberro did not start;
- read the screen and history of any hc terminal, which can contain code, file contents, and secrets that were printed;
- interrupt or stop any hc terminal.

Only connect apps you trust. **Ask Noberro only** hides the direct tools but still lets Noberro act on a request. With both routes enabled, the guide tells clients when to bypass the model, but it cannot enforce that choice. Treat the token like a password for your account. `--read-only` and the app's **Read only** setting exclude `ask_noberro` and prevent clients from controlling terminals. Clients can still list and read terminals and change the shared ignore list. Screens can still show secrets.

The HTTP server has no TLS: requests, the token, and screen text travel unencrypted. On `127.0.0.1` that traffic stays on this computer. With `--bind 0.0.0.0`, anyone who can see the network traffic can read the token and use it, so bind a LAN address only on a network you trust, or put the server behind a VPN or a TLS proxy. Clients that cannot send a header put the token in the URL path, where proxies and client logs may record it; prefer the header form where the client supports it. If the token leaks, run `noberro token rotate` and set up each client again.

A paired device can read and reset the shared conversation, use the same agent tools you can, and read or change the speaking speed. It cannot read the token or reach the MCP endpoint. Pairing sets up mutual TLS with a certificate authority private to the computer: the device makes its own key, which never leaves it, and the computer signs a certificate for it. The QR code carries a one-time token, so show it only to the device you are pairing. Remove a device you lost or gave away with `noberro devices remove <id-or-name>` or from Settings.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Build from source

You need stable Rust 1.100.1 or later, CMake with a C compiler (libopus, the audio codec of paired devices, is built from source), Xcode's command line tools, `jq`, and [just](https://github.com/casey/just).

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
cargo install --locked --path tailcat/helper  # optional helper for noberro talk
just run-app                              # the menu bar app, as target/release/bundle/Noberro.app, then opens it
```

| Command | What it does |
| --- | --- |
| `just app` | Build the menu bar app bundle without opening it |
| `just check` | Quality gate: format, lint inheritance, supply chain, clippy, tests |
| `just apple-gen` | Generate the Xcode project for the iPhone and Apple Watch apps with [XcodeGen](https://github.com/yonaskolb/XcodeGen) |
| `just apple-check` | Format lint, tests, and simulator builds of the Apple apps |

`just app` signs the app ad hoc; set `NOBERRO_SIGNING_IDENTITY` to an Apple Development identity to keep the microphone permission across rebuilds. A build from source does not update itself. Device builds of the Apple apps need your team in `apple/Local.xcconfig`.

The workspace's crates, from the bottom up: `noberro-agents` (the agent tools, no transport), `noberro-audio`, `noberro-session` (voice and chat), `noberro-mcp-server`, `noberro-remote` (paired devices), `noberro-app` (the menu bar app), and `noberro-cli` (the `noberro` command). [AGENTS.md](AGENTS.md) maps them in detail.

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
