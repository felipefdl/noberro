# Changelog

What changed in each release of Noberro, newest first, written for the people who use it. Each release has a `## <version> - <YYYY-MM-DD>` heading, then one `- ` line for each change. A change may start with a short `**title.**` in bold; the rest is plain text. A release's section opens its notes on GitHub.

## 0.1.1 - 2026-12-20

- Nothing changes in how Noberro works. This release confirms that a copy installed from 0.1.0 updates itself: it installs in the background, then the menu offers Restart to update.

## 0.1.0 - 2026-12-20

- **Noberro is a voice coworker for coding agents.** It lives in the menu bar, listens, and talks back like a colleague looking at the same screen. It can look at your screen when you ask, and it sees what every coding agent under herdr-core is doing: it reads their screens, sends them work, starts new ones in the Herdr window, and tells you when one is ready.
- **A conversation stays open until you end it,** by saying goodbye, with the shortcut, or with a click. A floating panel shows how long it has been open, what it has cost so far by the provider's published prices, and how much of it the model holds.
- **Watch tells you every agent's news.** With Watch on, Noberro opens a conversation on its own when an agent finishes, becomes blocked, or fails. Turn it on or off from the menu bar, with its shortcut, or by voice. With Watch off, only the agents a conversation worked with are reported, at the next pause.
- **Two voice providers, xAI and OpenAI.** Each keeps its own API key in the system keychain, and its own model, voice, and language. Switch between them from the menu bar, and play a voice in Settings before you choose it.
- With xAI, a conversation where nobody speaks for 20 seconds drops its connection and connects again at your first word, with what was said so far, so silence is not billed.
- A short tone plays the moment a conversation opens. Pick another tone in Settings, or turn it off.
- **Talk from an iPhone, Apple Watch, or CarPlay.** Pair a device with a QR code from Settings, Devices, or with `noberro pair`, then talk through it on the local network or over a VPN. The computer's voice provider, tools, and agents do the work; the device is the microphone and the speaker.
- **The `noberro` command** serves the same agent tools to any MCP client, over HTTP with a bearer token or over stdio. `noberro setup` prints the command that adds it to Claude Code, Codex, and other harnesses, and `--read-only` limits a client to listing and reading.
- The menu bar app can open at login, and it updates itself: once a new version is installed, its menu offers Restart to update.
- Each launch of the menu bar app writes its own log to `~/Library/Logs/noberro`. Debug logs, in Settings, General, records a conversation in detail when something goes wrong.
