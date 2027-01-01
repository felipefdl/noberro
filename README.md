<br/>
<p align="center">
  <img src="assets/icon.png" width="128" alt="Noberro app icon">
</p>

<h1 align="center">Noberro</h1>

<p align="center">Talk to your assistants across devices and turn spoken ideas into drafts on your Mac.</p>

---

Noberro lives in your Mac's menu bar. Give each assistant a job, a voice and the tools it needs. For example, the Coding profile can check coding agents running under [herdr-core](https://github.com/herdrdev/herdr-core), start one in a project or pass along a decision. For writing without an assistant, open a writer.

- **Talk or type.** Speak and hear the answer, or type and get a silent reply. Both appear in chat. Ending voice leaves the conversation intact.
- **Keeps track of the agents.** When an agent you're discussing replies, Noberro explains what it found, what remains open and which option it recommends when there's enough evidence. Other alerts stay brief.
- **Pick up on another device.** Talk on your Mac, follow up in writing on your iPhone or iPad, then continue by voice on Apple Watch or CarPlay.
- **Continue in another app.** Give an MCP client access to one assistant's conversation, its direct Herdr tools or both. Switching profiles on your Mac leaves the client connected to the same assistant.

## Features

- **Menu bar.** Click the waveform to talk or stop. With a writer open or no assistant, clicking opens the menu instead. The menu lists **Talk** or **Stop**, **Chat** and the active profile by name when you have an assistant. The menu shows the active profile’s buttons in order, followed by **Watch agents** when Herdr is on. **Writers** appears when you have writers. **Mute microphone** controls whoever is recording, including a writer. **Settings** and **Quit Noberro** are always available.
- **Profiles.** Open the menu named for the active profile and choose another assistant. A checkmark marks the one in use. Press `Ctrl+Alt+P` to cycle without starting voice, or give a profile its own shortcut to switch to it and toggle voice.
- **Chat.** Press `Ctrl+Alt+C` or choose **Chat** to read updates and type. The unread count takes you to the first unread update. Use **Talk** to start voice. Show context or confirm **New conversation** in Chat. Closing Chat keeps your draft and leaves voice as it was.
- **Writers.** Choose a writer in the menu to open it in its last mode. The menu shows that mode and its shortcut. **Better Prompt** opens in **One shot** with `Ctrl+Alt+X` or **Discuss** with `Ctrl+Alt+Shift+X`. While the writer is open, either of its shortcuts presses the main button: **Finish**, **Copy and close**, **End and copy** or **Try again**. To switch modes, use the **One shot** or **Discuss** control in the panel. Escape closes without copying.
- **Writer templates.** **Better Prompt** turns speech into an English prompt. **Better Email** writes a ready-to-send email in the language you speak unless you ask for another language or specify the recipient's language. It starts without shortcuts. In Settings, choose **+** next to **Writers** to add either template or start with **Blank**. New writers have no shortcuts until you assign them.
- **One shot.** Choose **Finish** to turn your recording into a draft. If you said nothing, the panel closes or keeps your existing draft open without copying it. A new draft is copied automatically. **Copied** disappears when you edit it. Choose **Copy and close** or press either writer shortcut to copy the current draft and close the panel. Escape closes without copying again.
- **Start over.** Click the counterclockwise arrow or press `Cmd+R` in the writer to discard a recording or start a fresh discussion without copying. **Undo** restores the cleared draft, not the recording or conversation.
- **Clipboard context.** Turn on **Use clipboard as context** in a writer's settings to send copied text to that writer's provider as reference material. It's off by default. The writer reads plain text once when it opens, up to 16 KiB. The panel shows a preview and says if the text was shortened. Switching modes or starting over keeps it. **Remove** starts over without it for the rest of the session. It can't recall text already sent.
- **One draft across modes.** Switch to Discuss while recording and your words become your first request. If writing has started, the discussion opens with the result. Without speech, it opens ready to listen. If transcription fails, retry without recording again. Switch back to One shot to dictate a revision. Type directly in the draft, use **Undo** to reverse the writer's last change or **Redo** to restore it with your edits.
- **Floating panel and orb.** Drag the panel by its top row. Click the mark at the left edge to minimize it to the orb. Click the orb to start or stop voice, or its edge button to return to the panel. Set **Toggle orb** in **Settings > App > Shortcuts**.
- **Sees the screen on request.** Turn on **Screen** in the profile's **Connectors** tab. Ask Noberro to look at the window in front (`look_at_screen`) or send a screenshot to an agent (`show_screen_to_agent`). The model is instructed to share the picture only when you ask it to share.
- **Starts and steers agents.** Start an agent in a [Herdr desktop app](https://github.com/herdrdev/herdr-app) tab, send it work, interrupt it or stop it. Say "tell it to fix that" without repeating the name, even if another agent is in front.
- **Personal instructions.** In the profile's **Instructions** tab, choose **Preferences** to set tone, detail and terminology. These preferences apply alongside the built-in rules at the next pause in voice or the next message in Chat.
- **Buttons.** In a profile’s **Buttons** tab, add up to three requests you use often. Give each one a name, an instruction and, optionally, a keyboard shortcut. Choose the button in the menu to hear the answer. The microphone stays open so you can interrupt or ask a follow-up. Coding starts with **Catch me up**, which asks about progress, failures and decisions. You can edit or delete it. Other templates start with no buttons.
- **Watch agents.** Noberro follows every agent it gives work to and tells you when it answers, needs a decision or fails. Ask it to follow any other agent the same way. Turn on **Watch agents** from the menu or by voice to hear this for all agents. Each update says only what is new. During voice, Noberro waits for six seconds of quiet. Outside voice, you get a notification and a summary in Chat by default. Choose notifications, speech or both under **Connectors > Herdr > Configure > When voice is off**. Turning Watch off never ends a call.
- **Timed checks.** Ask "Check the billing agent in five minutes" or "Check the build every ten minutes until it passes." Each check reads that agent's current status and visible output. Checks repeat only when requested. A new timer replaces the previous one for that terminal. Ask to cancel it, close the agent, or start a new conversation to stop it. Timers survive hanging up, not quitting Noberro.
- **Three voice providers.** You can start speaking at the opening tone. You don't need a wake word. With Grok and Muse, speaking cuts off playback immediately. xAI, OpenAI, and Muse hear everything the microphone picks up. Other people's speech appears in Chat, and it can get an answer or start an action. Mute when you're not talking to Noberro.
- **No billing for silence.** With xAI and Muse, which bill a voice session by its duration, the connection rests after 20 seconds in which nobody spoke and comes back at your next word, with what was said so far. The panel shows the time, an estimated cost, and how much context the model holds.
- **Connectors.** Select a profile in Settings and open **Connectors**. Under **Built in**, turn on **Herdr** or **Screen**. Under **Your connectors**, choose **Add** to enter an HTTP address or a command, or paste MCP JSON. Set credentials and tool permissions together. Turning off a connector keeps its settings.
- **Updates.** When an update is ready, choose **Restart to update** from the menu. To check now, use **Check for updates** in **Settings > App > About**.

## Requirements

- A Mac with Apple Silicon and macOS 13 or later, for the prebuilt app and command.
- [herdr-core](https://github.com/herdrdev/herdr-core), with `hc` on `PATH` for coding agent features. Noberro talks to it through `hc connect`.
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

1. Open Noberro and look for the waveform in the menu bar. If `hc` is available, you start with **Coding**. Otherwise, the **General** template creates a profile named **Assistant**. You also get two writers, **Better Prompt** and **Better Email**. Installing `hc` later leaves your profiles alone.
2. Open **Settings**. Choose a provider in your profile's **Voice** tab or your writer's **Model** tab. Add its key in **App > API keys**. The key goes to the system keychain, never to the config file. From a terminal, `noberro key set xai` (or `openai` or `meta`) reads it from stdin.
3. Choose **Chat** to type without microphone access, or press `Ctrl+Alt+Space` to talk and allow the microphone when macOS asks.

macOS asks for two more permissions the first time they are needed:

- **Screen & System Audio Recording**, the first time you ask Noberro to look at the screen.
- **Accessibility**, to pause and resume what is playing while you talk (**Pause media while talking** in Settings, off by default).

A short tone plays when voice opens, so you know Noberro is listening before the voice model has connected. Pick another tone, or none, in Settings.

If the voice provider doesn't connect within 10 seconds, Noberro shows **Reconnecting** and retries automatically.

## One conversation per profile

Ask by voice, "Have the billing agent fix the failed test." Later, open Chat on your paired iPhone or iPad and type "What did it find?" You can read the answer without starting voice. Open voice again on any device to follow up.

The menu bar app saves the last 200 completed transcript lines per profile, including spoken turns, as plain text beside `config.toml`. The profile with ID `coding` uses `noberro/conversation.json`. Other profiles use separate `chat-*.json` files named from the profile ID. Renaming a profile keeps its conversation. Deleting it removes its saved conversation, agent check and ignore lists, connector credentials and external app token. Noberro restores recent context when you return. The model gets a bounded excerpt, not the full history. After 12 hours of quiet the model starts fresh, but Chat still shows the earlier lines. **New conversation** clears only the active profile's history and context. It does not stop your agents.

Paired devices follow the active profile. Choose an assistant on your Mac, iPhone, iPad, Apple Watch, or CarPlay to switch it on the Mac and every paired device. Switching ends voice and updates open chats. External apps use the profile that issued their token, even when another profile is active. With no profiles, devices stay paired and show that no assistant is available. Writers still work.

Only the active profile watches agents, and only if Herdr is on. Switching pauses that profile's Watch choice and restores it when you return. Quitting forgets it. An inactive profile finishes requests it accepted and keeps scheduled checks. Its notifications start with its name and never speak.

Writers are separate. They have no access to the shared conversation, personal instructions, agents, screen, connectors or search. Their drafts and transcripts aren't saved or shown to paired devices. Starting a writer ends voice on the Mac. If a paired device holds the microphone, end voice there first. While a writer is open, agent updates arrive as notifications instead of speech.

## The `noberro` command

| Command | What it does |
| --- | --- |
| `noberro serve [--profile <name>] [--bind <addr:port>] [--tools <mode>]` | Serves one enabled profile over Streamable HTTP at `/mcp` with its bearer token, plus public `GET /health`. Default `127.0.0.1:3040`. Use a different port from the app to forward chat to it. |
| `noberro stdio [--profile <name>] [--tools <mode>]` | Serves the selected tools on stdin and stdout. The client does not need a token. |
| `noberro setup [<harness>] [--profile <name>] [--endpoint <url>]` | Prints the command that adds the server to a harness: `claude-code`, `codex`, `grok`, `pi`, `omp`, `hermes`, `openclaw`, `antigravity`, or `json`. Without one, lists them all. |
| `noberro token [--profile <name>] [show\|rotate]` | Prints or replaces this profile's token. Running servers accept only the new one from the next request on. |
| `noberro key set\|clear <provider>` | Stores a voice provider's API key, read from stdin, in the system keychain, or removes it. `<provider>` is `xai`, `openai`, or `meta`. |
| `noberro talk [--profile <name>]` | A voice session on the microphone and speakers, printing what happens, until Ctrl+C. Also serves paired devices and every enabled External apps profile. |
| `noberro button <name-or-id> [--profile <name>] [--no-audio]` | Runs a saved request, such as `noberro button "Catch me up"`, and exits after the reply. `--no-audio` prints the answer without opening the microphone or speakers. |
| `noberro say [--profile <name>] [--no-audio] <turn>...` | Sends typed turns to a voice session in order and prints what the assistant said and each tool call. `sleep:N` waits N seconds; `stop` ends the session and `talk` opens the next one. |
| `noberro pair [--host <addr-or-name>]...` | Shows a QR code for pairing an iPhone, iPad, or Apple Watch and waits until a device pairs or the code expires. |
| `noberro devices [list]` | Lists the paired devices with their ids. |
| `noberro devices remove <id-or-name>` | Unpairs a device. A conversation it holds ends within seconds. |

- `serve` and `stdio` use the selected profile's **External apps** choice and Herdr settings. Override it with `--tools ask`, `--tools all`, or `--tools agents` (see [Tools](#tools)), or use `--read-only` to limit access to listing and reading. Set `--hc <path>` or `NOBERRO_HC` for a different `hc` executable.
- `serve`, `stdio`, `setup`, `token`, `talk`, `button` and `say` use the active profile unless you pass `--profile <name>`. Names match regardless of case. For buttons, an exact id takes precedence over a matching name. This does not change the menu bar selection. `talk`, `button` and `say` keep their own history in memory.
- `talk`, `button`, and `say` take `--key-file <path>` (or `NOBERRO_KEY_FILE`) to read the provider key from a file for one run instead of the keychain.
- Logs go to stderr. `NOBERRO_LOG` sets the level, for example `NOBERRO_LOG=debug`.

## MCP server

### Set it up

In **Settings**, select the profile you want the client to use. Open **External apps**, turn on **Allow external apps** and choose which [tools](#tools) to share. Choose **Add to an app** and copy the setup command or JSON. The app and `noberro talk` each serve all enabled profiles on one listener. The default is `http://127.0.0.1:3040/mcp`. Change the shared address in **App > General**.

Each profile has its own bearer token in the system keychain. **Copy** gets that profile's token. **Rotate** replaces it for every client of that profile, without affecting other profiles. Set those clients up again. To stop access without changing the token, turn off **Allow external apps**. The listener stops when no profile allows access.

From a terminal, `noberro setup` prints setup instructions for the active profile unless you specify `--profile`. Each harness registers the server as `herdr`. Keep the output private. Hermes prompts for the token separately. Use **Copy** on the same profile or run `noberro token --profile Coding show` for the examples below.

```sh
noberro setup claude-code --profile Coding
noberro setup codex --profile Coding  # the token goes in the address
noberro setup json --profile Coding   # a standard MCP configuration for other clients
```

A client that starts its own MCP servers can use stdio:

```json
{ "mcpServers": { "herdr": { "command": "noberro", "args": ["stdio", "--profile", "Coding"] } } }
```

`noberro stdio` and `noberro serve` forward `ask_noberro` to the running app or `noberro talk` using the configured address and the selected profile's token. They never open a separate conversation. They run direct agent tools themselves, so `noberro stdio --tools agents` works without the app when the profile has Herdr on. Give `serve` a different port from the conversation host. Before exposing that second endpoint on the network, read [Security](#security):

```sh
noberro serve --profile Coding --bind 0.0.0.0:3041
noberro setup json --profile Coding --endpoint http://192.168.1.20:3041/mcp
```

### Tools

Choose **Tools** in the profile's **External apps** tab. Direct tools use that profile's Herdr settings, including its `hc` command, Herdr window, default program and search folders. If Herdr is off, **Direct only** offers no tools and **Both** offers only Ask. Reconnect clients that cache the tool list after a change.

**Read only** in External apps or on an enabled Herdr connector excludes `ask_noberro` and restricts direct access to reading and listing. It never adds direct access: **Ask only** offers no tools in this case.

| Tools | `--tools` | When to choose it |
| --- | --- | --- |
| **Ask only** (default) | `ask` | Continue the same chat across apps. Clients get just `ask_noberro`, with no separate guide to load. |
| **Both** | `all` | Use Noberro normally, but have the option to say "Bypass Noberro and list the agents directly." The `skill` guide tells clients to use `ask_noberro` unless you explicitly request direct control. |
| **Direct only** | `agents` | Let the other app manage agents itself. It gets `skill` and the direct tools, without `ask_noberro` or access to your conversation through it. |

`ask_noberro` sends a silent chat message using the token owner's model, instructions and conversation history. Noberro opens that conversation as needed, without switching the active profile or starting voice. Both the request and answer appear in Chat. You can ask a follow-up from another app or device. If the conversation is busy or unavailable, the client should report the error rather than repeat the work.

Direct calls skip Noberro's model and personal instructions and stay out of Chat. Agent work is asynchronous: start or send, then wait or read later. Agents started through Noberro live in the Herdr window and keep running after Noberro exits.

Timed checks belong to the shared conversation. You can request them through `ask_noberro`, by voice, or in Chat. The assistant uses `set_timer(agent, minutes, reason, repeat)` and `cancel_timer(agent)`. `repeat` defaults to false. The reason includes any condition for stopping. These aren't direct MCP tools.

Agent reads, update reviews, and timed checks can send visible terminal text to the model, including the input area. Autocomplete suggestions, placeholders, and unsent drafts look like ordinary text. Noberro asks the model to ignore them in summaries. You can still ask it to read what's in the input area.

If you correct a prompt you already sent, Noberro sends the replacement to the original agent, even if you switched windows. If the agent is still working, Noberro presses its stop key and sends the correction only if the turn stops. If the agent is waiting for an answer or permission, answer it first. A correction does not rewind the conversation or undo changes.

| Tool | What it does | `--read-only` |
| --- | --- | --- |
| `skill` | The guide to using direct agent tools. When available, call it once before using the other tools. | yes |
| `ask_noberro` | Sends `request` to the token's assistant and returns its answer. Requires a profile and a writable endpoint. | |
| `check_agents` | An overview for "check my agents": a headline counting agents by state, then each recent agent with its project, state, and the end of its screen. By default only the agents that changed since the last check. | yes |
| `read_agent` | The last lines of an agent's screen and history, including visible input, under a line naming the agent: 40 by default, up to 200. | yes |
| `list_agents` | Live terminals, including shells: project, name, status, program, folder, session title, and a handle. `done` means the agent finished a turn and is still live. `all=true` adds exited terminals (`finished`) after the live ones. You can read their history but can't show or close them. | yes |
| `list_templates` | hc templates: ready-made agent roles by name and description. | yes |
| `start_agent` | Starts a template or command line in a Herdr tab, with an optional first task, project name or folder (`cwd`), and tab name. | |
| `send_message` | Types a message into an agent. `agent` takes a project, name, words of the session title or handle. You can pass `t7` or copy `[handle t7]` from a result. A shell requires its exact handle. Delivery alone doesn't mean work started. `wait_seconds` (up to 50) waits for the turn to end. | |
| `correct_message` | Takes back a sent prompt. Pass the complete replacement in `text` or omit it for none. `retraction` supplies the take-back sentence in the agent's language when sending a replacement after delivery. Wrong agent? Retract there, then use `send_message` for the right agent. For an older prompt, set `earlier=true` and include everything still needed from later messages. This removes the last message if queued, then stops the running turn. Otherwise, removing the last queued message leaves the running turn alone. With no queue, either mode stops a running turn. Refuses if it cannot identify the queued message. Never undoes changes. | |
| `wait_agent` | Waits up to 50 seconds for an agent to stop working and says whether it did. | |
| `interrupt_agent` | Presses the stop key to try to cancel the current turn and reports what happened. The program may exit, keep working, or give no indication either way. | |
| `stop_agent` | Asks the agent's program to exit and reports whether it stopped. | |
| `ignore_agents` | Hides agents or a project from checks in the current profile or, for direct MCP calls, across direct clients, until they change or, with `until: "forever"`, until shown again. An exact name wins. A partial project name must be unambiguous. | yes |
| `unignore_agents` | Shows ignored agents again, using the same name matching. | yes |
| `watch_agents` | A long poll: returns as soon as an agent finishes, becomes blocked, or hits an error, or after `wait_seconds` (up to 50). The cursor carries the state, so the server keeps nothing per client. | yes |

Each profile keeps its own check and ignore list in `noberro/state-<id>.json` under the per-user state folder. Direct MCP clients share `noberro/state.json` instead. Removing a state file clears that list and makes the next check report every agent again.

## Paired devices

Noberro on iPhone (including iPhone Duo), iPad, and Apple Watch connects to the computer over the local network or a VPN. On iPhone and iPad, you can also [use Tailcat](#try-tailcat-on-iphone-and-ipad) to pair and connect over cellular. The providers, tools and agents stay on the computer. Voice travels as Opus so a watch connected through its phone over Bluetooth can keep up. Update the computer and Apple apps together: they must speak the same protocol.

Pair a device once, from **Settings > App > Devices** in the menu bar app or from a terminal:

```sh
noberro pair                                 # a QR code to scan with the app
noberro pair --host studio.tail1234.ts.net   # name a VPN address first
```

- The code works once, for 5 minutes. `pair` turns on paired devices (`[remote] enabled`) if they are off and says so.
- A device connects only while the menu bar app or `noberro talk` runs.
- On iPhone and iPad, the app opens to voice. Tap the microphone to talk. When voice is idle, tap the title to switch assistants, choose a computer, or pair another one.
- Tap **Chat** to read and type. Chat opens as a sheet in a narrow window or beside voice in a wide one. Closing Chat keeps your draft and leaves voice as it was.
- Use the iPhone Lock Screen or your car's Bluetooth call controls to mute or hang up. Hanging up ends voice and keeps your chat. Tap a Noberro call in **Phone > Recents** to start Talk with the last computer you selected.
- To give iOS a photo for Noberro calls, tap **Settings > Show Noberro's logo on calls** on your iPhone. If you approve, a read-only Noberro card appears in Contacts. Noberro can't read your personal contacts. Tap the same button to remove the card.
- With the card enabled, Noberro uses 555-0100 for caller ID so a car that syncs the card over Bluetooth can show the name and logo. **Don't dial the number.** It's reserved for fictional use in the North American Numbering Plan, but it could reach someone elsewhere. Start voice from Noberro instead.
- On Apple Watch, tap **Pair with iPhone** after pairing your iPhone with the computer. You can cancel while you wait. If the iPhone doesn't answer, open Noberro on it and tap **Retry** on the watch.
- Turn the Digital Crown to move between **Talk**, **Buttons**, and **Conversation**. On Talk, tap the assistant name to switch assistants or the orb to start voice. Buttons shows the assistant's buttons. Conversation previews the last answer. Tap it to open the history.
- Live voice has its own watch screen with mute and end controls. Turn the crown to adjust volume. When you mute the microphone, the watch shows **Muted** instead of **Listening**. You can still hear replies.
- If the microphone doesn't start after an automatic retry, dismiss the alert, keep Noberro open, and tap **Talk** again.
- You can pair an iPhone, iPad, or Apple Watch with several computers. On iPhone, iPad, Apple Watch, and CarPlay, choose a button by its name on the active profile. For Siri, Shortcuts or the Action button, select a computer and one of its current buttons. If you delete the button, select another one in the shortcut.
- Your assistant knows which device you're using.
- Multiple devices can follow chat at once. Only one holds voice. While a paired device holds voice, the computer's microphone and speakers stay closed. A dropped voice stream has 20 seconds to reconnect. Chat loads the latest messages when it reconnects.

The apps require iOS 27.1 on iPhone, iPadOS 27.1 on iPad, or watchOS 27.0 on Apple Watch. To build them with Xcode, see [apple/AGENTS.md](apple/AGENTS.md). The CarPlay scene needs Apple's entitlement for voice-based conversational apps on a real car or phone; the simulator runs without it. The wire contract is [docs/remote-protocol.md](docs/remote-protocol.md).

### Try Tailcat on iPhone and iPad

Tailcat is experimental and off by default. It lets an iPhone or iPad reach your Mac from another network without a VPN. Tailcat uses public relays to connect and can switch to a peer-to-peer path. Relays can see IP addresses and traffic timing, but they can't read your messages or listen to your audio.

1. Build the Mac app with `just app` (stable Rust 1.101.0 or newer, CMake and `jq`). For iPhone and iPad, install Xcode and XcodeGen, run `just apple-gen`, then open `apple/Noberro.xcodeproj` in Xcode. Swift Package Manager downloads the Tailcat client. For a debug build of `noberro talk`, run `just tailcat` to put the helper next to the command.
2. On the Mac, open **Settings > App > Devices**, turn on **Let paired devices connect** and **Tailcat (experimental)**, then wait for **Ready**.
3. Click **Pair** and scan the code on your iPhone or iPad. Keep it private. It works once and expires after five minutes.

A code marked **Wi-Fi or cellular** works on either network. If Tailcat is unavailable, you can still pair over your local network or VPN. Choose **New code** when Tailcat is ready if you need to pair over cellular.

An iPhone or iPad paired with Tailcat starts in **Automatic**. It tries your Mac directly over Wi-Fi or VPN first and uses Tailcat if it can't reach the Mac. In **Settings > Connection**, **Connected via** shows which route chat and voice are using.

Under **Mode**, choose **Direct only** to stop using Tailcat or **Tailcat only** to use only the tunnel. You can switch back to **Automatic** without pairing again. The app remembers your choice for each computer, even after a restart.

Already paired, or scanned a code from `noberro pair`? Choose **Automatic** while your iPhone or iPad can reach the Mac over Wi-Fi or VPN. That one-time setup doesn't require a new code. Apple Watch always connects directly. Turning off Tailcat on the Mac stops it for every device. Unpair a device to revoke its access.

Both apps use the same [tailcat-rust](https://crates.io/crates/tailcat-rust) release. Run `just tailcat-test` on a Mac to test pairing and connecting through Tailcat with the direct route blocked. It uses public relays, temporary keys, scripted replies and synthetic audio. The regular tests don't contact Tailcat relays.

## Configuration

Open **Settings** from the menu bar. The sidebar lists **Assistant profiles**, **Writers** and **App**. Choose **+** beside either list to add an item. You can keep either list empty, including both at once. Selecting a profile edits it. To use it, choose **Switch to** in the editor header. A checkmark identifies the active assistant. The header menu offers **Duplicate** and **Delete**. Confirm deletion in the editor.

| Editor | What you can change |
| --- | --- |
| Profile > General | Name, confirmation and shortcut. Choose Coding, Home, General or Personal when creating a profile. |
| Profile > Instructions | Role and Preferences. Generate a role here, optionally with **Reference tools**, and compare Original with Proposed before choosing **Use** or **Discard**. |
| Profile > Buttons | Up to three buttons. Add, edit, reorder or delete them; each has a name, an instruction and an optional shortcut. |
| Profile > Voice | Provider, key status, voice, voice and backend models, reasoning, speed, language, search and vision model. |
| Profile > Connectors | Herdr, Screen and this profile's MCP servers. Turn on Herdr and choose **Configure** for read-only access, the Watch agents shortcut, update delivery, default program, search folders, previews, focus, `hc` command, `herdr-app` path and app home. |
| Profile > External apps | Allow access, choose tools and read-only access, copy or rotate the token and set up a client. |
| Writer > Writer | Name, One shot and Discuss shortcuts, clipboard context, and the instruction for both modes. |
| Writer > Model | The writer's provider, voice, voice model, text model, reasoning effort, speaking speed and spoken language. |
| App | General, Audio, Shortcuts, API keys, Devices and About. General includes the shared External apps listener address. |

Controls save when you change them. Press Enter in a single-line field or leave a text editor to commit text. Changing pages, closing Settings and quitting also commit text. If a name or shortcut is invalid, the reason appears below the control. If another action uses a shortcut or the system refuses it, the previous shortcut stays in effect. Renaming an item keeps its shortcuts.

**App > Shortcuts** covers Talk, Chat, Next profile, Toggle orb, Mute microphone, New conversation, Context and Settings. Assistant shortcuts are unavailable without an assistant. Profile switches and writer shortcuts work across profiles. An empty string clears a binding.

Set a button’s shortcut in the profile’s **Buttons** tab. Set **Watch agents** under **Connectors > Herdr > Configure**. These shortcuts work only while their profile is active. Watch also needs Herdr on. You can reuse a key in different profiles, but not twice in one profile or for an app action, profile switch or writer.

The app and command share `noberro/config.toml` under the per-user configuration folder (`~/Library/Application Support` on macOS, `~/.config` on Linux, `%APPDATA%` on Windows). Set `NOBERRO_CONFIG` to the path of another file to use that one. Each profile and writer needs an `id`, `name` and `provider`. An invalid file produces an error and stays untouched.

```toml
active_profile = "coding"        # defaults to the first profile when absent or unknown
hotkey = "Ctrl+Alt+Space"

[app]
chat_hotkey = "Ctrl+Alt+C"
profile_hotkey = "Ctrl+Alt+P"
orb_hotkey = ""                  # optional, like mute_hotkey,
                                 # new_conversation_hotkey, context_hotkey and settings_hotkey

[audio]
start_tone = "blip"              # off, blip, pip, rise, step, double, climb, lift

[endpoint]
bind = "127.0.0.1:3040"          # shared by all enabled profiles

[remote]
enabled = false
tailcat = false
bind = "0.0.0.0:3440"
hosts = ["studio.tail1234.ts.net"]

[[profiles]]
id = "coding"
name = "Coding"
template = "coding"
provider = "xai"
confirmation = "none"
instructions = "Use short answers."
screen = false

[[profiles.buttons]]
id = "decisions"
name = "Decisions"
instruction = "Check my agents and explain which decisions need my attention."
shortcut = "Ctrl+Alt+D"

[profiles.providers.xai]
voice = "eve"

[profiles.herdr]
enabled = true
watch_hotkey = "Ctrl+Alt+W"
read_only = false
delivery = "notifications"       # notifications, speech or both
project_folders = ["~/Projects", "~/Projects/studio"]
default_program = "omp"
hc = "hc"
program = "herdr-app"
# home = "/path/to/herdr-app-home"
previews = true
focus = false

[profiles.endpoint]
enabled = true
tools = "ask"                    # ask, all or agents
read_only = false
[[profiles]]
id = "home"
name = "Home"
template = "home"
provider = "meta"
shortcut = "Ctrl+Alt+H"
confirmation = "low"
screen = false

[profiles.providers.meta]
voice = "jade"
backend_model = "muse-spark-1.3"

[profiles.herdr]
enabled = false

[[profiles.connectors]]
enabled = true
id = "studio-docs"
label = "docs"
url = "https://mcp.example.com/mcp"
headers = ["Authorization"]      # values live in the keychain
enabled_tools = []               # tool names to share
hosted_approved = []             # approved subset for automatic calls through the provider
all_tools = false                # share every tool, including new ones, on This Mac only

[[writers]]
id = "review"
name = "Review request"
provider = "xai"
instruction = "Turn my notes into a short request for a code review."
one_shot_hotkey = "Ctrl+Alt+R"
discuss_hotkey = "Ctrl+Alt+Shift+R"
voice = "eve"
```

- **Collections.** For no assistants, put `profiles = []` before the first table instead of adding `[[profiles]]` entries. Do this even if you only use writers. Omit `writers` or use `writers = []` for none. IDs are permanent and unique within their list: 1 to 64 lowercase ASCII letters, digits, hyphens or underscores. Names are 1 to 40 characters and unique within the list, ignoring case. A single-assistant file with neither list loads as **Coding** with **Better Prompt** and **Better Email** using that provider. The Coding profile keeps all its connectors, including disabled ones, their credentials and the existing External apps token.
- **Buttons.** Each `[[profiles.buttons]]` entry needs an `id`, `name` and nonblank `instruction`. `shortcut` is optional. Order the entries as you want them to appear. Omit them for no buttons. Each profile has its own list, independent of Herdr. When upgrading a single assistant, your custom wording becomes part of **Catch me up** and its shortcut moves with it. The Watch agents shortcut moves to `[profiles.herdr]`.
- **Built in.** Screen is off by default for every template, including Coding. Turn it on under **Connectors** or set `screen = true` for that profile. Only Coding turns on Herdr by default. Every template starts with no MCP servers.
- **Role.** Write `role` or leave it unset for the template's built-in text. **Generate** starts with the built-in role, not your saved edits. It sends that role, your brief and descriptions of the available tools to the profile's provider. Describe the things you do most often. The proposal focuses on how to handle those requests, not on listing every tool. Review it before choosing **Use** or **Discard**.
- **Everyday requests.** You don't need to generate a role for concise replies. Assistants are asked to stick to the action and target you named, acknowledge success once and skip unsolicited suggestions. Ask for technical details when you want to hear them. Coding keeps its handoffs and agent reports.
- **Home.** The assistant looks for the right control on the device or in the room you named. For example, if a fan has separate white and RGB lights, a request for a color belongs to the RGB light.
- **Reference tools.** To help the model learn a connector's conventions, pick a tool that returns its guide. Nothing is picked by default. Only local tools that require no arguments and aren't marked destructive appear. Check the read-only hint before picking a tool. Each time you generate, Noberro calls the tools you picked with no arguments and sends their text to the model. Picks last until you close Settings. You can still review the proposal if a tool fails or its text is shortened. **Use** saves the role and its connector labels (`role_connectors`), not the tool results.
- **Confirmation.** `none` adds no extra requests. `low`, the default for Home and Personal, asks before risky or irreversible actions. `high` asks before any change. These are instructions to the model, not a security boundary. Leave a connector off to prevent its actions.
- **Writers.** Set `instruction` for both modes. Set `clipboard_context = true` to include copied text when opening this writer. `voice_model`, `voice` and `speed` (such as `1.25`) apply to Discuss. Omit `speed` for the provider's default. `language_hint` (such as `pt-BR`) guides transcription in both modes and spoken replies in Discuss. Leave it blank to detect the language. The draft follows `instruction`. `model` selects the text model for One shot and the backend for Discuss. `effort` applies where that model supports it. The writer never follows a profile's provider. The file contains no mode, copied text, drafts or transcripts.
- **Connectors.** Connector IDs must be unique across profiles. Labels need to be unique only within one profile. Renaming keeps the credentials. Duplicating a profile copies connectors and credentials under new IDs and gives the copy a separate External apps token. Deleting a connector removes its credentials. Choose **Test connection** and select individual tools. With **Voice provider**, approve the tools the provider may run automatically. Tools that can change things or lack a read-only declaration need confirmation when you enable them. **All tools** applies only on **This Mac**. On **This Mac**, an interrupted call is retried only if the server marked it read-only. Check an unknown outcome before repeating the action.
- **Language.** For Grok transcription use a region for Portuguese (`pt-BR` or `pt-PT`) and Spanish (`es-MX` or `es-ES`). A language without a supported hint can still guide replies while Grok detects speech.
- **Providers.** Each profile keeps separate settings under `[profiles.providers.<id>]`. Choose the profile's provider and play a voice sample in its **Voice** tab.
- **Muse.** The cost estimate covers [connected voice time](https://dev.meta.ai/docs/pricing-rate-limits), not text model tokens, images, or web searches. For MCP connectors, choose **This Mac**. Muse can't run connectors through **Voice provider** or search X.
- **Speaking speed.** Set the pace in the profile's **Voice** tab or on a paired device. xAI applies the multiplier directly. GPT-Live and Muse treat it as a request. GPT-Live can slow down, but settings above 1x may make little difference. Changes take effect at the next quiet moment.
- **Reasoning.** xAI always uses high reasoning effort for voice and chat. For OpenAI and Muse, **Backend reasoning effort** in the profile's **Voice** tab affects both voice and chat. On selects high effort. Off (the default) selects low or none, depending on the backend model.
- **Projects.** Under **Connectors > Herdr > Configure > Search folders**, add the folders that contain your Git projects. Noberro looks only at direct subfolders with a `.git` directory or file, so linked worktrees count too. For example, add `~/Projects/studio` to say "Start an agent in billing" for `~/Projects/studio/billing`, even if it's not open in Herdr. If two projects match, Noberro asks which one you mean. Removing a folder from the list leaves its files alone.
- **Logs.** The menu bar app writes one log per launch to `~/Library/Logs/noberro/` and keeps them 90 days. Look for `voice admission` to see which speech got an answer, and for `agent report` and `report reviewed` to see what became of each agent's report. Logs can contain everything said while the microphone was on, and tool results. **Debug logs** in Settings (`[app] debug_logs`) adds wire details. Treat logs as private. Noberro omits audio, API keys, MCP tokens and MCP headers.

## Security

A client that holds a profile's MCP token can use the tools you share with that profile, as your user account. Depending on your selection, it can:

- ask Noberro about the profile's conversation, add messages to it, and use the tools enabled for chat through your provider account;
- start any program or shell command line in any folder, including coding agents that edit files and run commands;
- type text into any live hc terminal, including shells and agents that Noberro did not start;
- read the screen and history of any hc terminal, which can contain code, file contents, and secrets that were printed;
- interrupt or stop any hc terminal.

Only connect apps you trust. **Ask only** hides the direct tools but still lets Noberro act on a request. With both routes enabled, the guide tells clients when to bypass the model, but it cannot enforce that choice. Treat the token like a password for your account. `--read-only` and the app's **Read only** setting exclude `ask_noberro` and prevent clients from controlling terminals. Clients with direct access can still list and read terminals and change the direct clients' ignore list. Screens can still show secrets.

The HTTP server has no TLS: requests, the token, and screen text travel unencrypted. On `127.0.0.1` that traffic stays on this computer. With `--bind 0.0.0.0`, anyone who can see the network traffic can read the token and use it, so bind a LAN address only on a network you trust, or put the server behind a VPN or a TLS proxy. Clients that cannot send a header put the token in the URL path, where proxies and client logs may record it; prefer the header form where the client supports it. If the token leaks, rotate it in that profile's **External apps** tab and set up its clients again.

A paired device can list assistants, switch the active profile, read and reset its conversation, use its tools, and read or change the speaking speed. It cannot read MCP tokens or reach the MCP endpoint. Pairing sets up mutual TLS with a certificate authority private to the computer: the device makes its own key, which never leaves it, and the computer signs a certificate for it. The QR code carries a one-time token, so show it only to the device you are pairing. Remove a device you lost or gave away with `noberro devices remove <id-or-name>` or from Settings.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Build from source

You need stable Rust 1.101.0 or later, CMake with a C compiler (libopus, the audio codec of paired devices, is built from source), Xcode's command line tools, `jq`, and [just](https://github.com/casey/just).

On Linux, where the `noberro` command and the libraries build, install the development packages they link first (Debian and Ubuntu names):

```sh
sudo apt-get install pkg-config clang libclang-dev libasound2-dev libgtk-3-dev libayatana-appindicator3-dev \
  libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libxcb-randr0-dev libxcb-render0-dev libxcb-shm0-dev \
  libxcb-xfixes0-dev libwayland-dev libpipewire-0.3-dev libspa-0.2-dev \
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
| `just apple-gen` | Generate the Xcode project for the iPhone, iPad, and Apple Watch apps with [XcodeGen](https://github.com/yonaskolb/XcodeGen) |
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
