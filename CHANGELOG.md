# Changelog

What changed in each release of Noberro, newest first, written for the people who use it. Each release has a `## <version> - <YYYY-MM-DD>` heading, then one `- ` line for each change. A change may start with a short `**title.**` in bold; the rest is plain text. A release's section opens its notes on GitHub.

## 0.17.1 - 2027-01-01

- **The assistant keeps up when you switch devices.** After you moved from one device to another, it could still answer as if you were on the earlier one.

## 0.17.0 - 2027-01-01

- **Your assistant knows which device you're using.** It's told whether you're at the computer, on iPhone, iPad, Apple Watch, or CarPlay, for both voice and chat.
- **Update the Mac and your devices together.** This version of the Mac app connects only to the matching iPhone, iPad, and Apple Watch apps, and the other way around.

## 0.16.1 - 2027-01-01

- **Screen is off by default.** Turn it on for each assistant under **Connectors**. Saved choices stay as they are. If your config omits `screen`, that assistant has no screen access.
- **Shorter spoken replies.** Assistants without Herdr work quietly through routine requests and give one brief answer. Ask for technical details when you want them.
- Assistants are instructed to stick to the action and target you named. For example, Home looks for the RGB light on a fan instead of adjusting the white light's color temperature.
- **Generate** starts from your chosen template and uses connector guides to write a shorter role focused on your usual requests. Your saved role stays in place until you choose **Use**.

## 0.16.0 - 2026-12-31

- **Noberro follows the agents it gives work to.** When an agent you sent work to, or asked Noberro to follow, answers, needs a decision or fails, Noberro tells you what it said in two to four sentences. You no longer turn Watch on for that.
- **Watch adds every other agent.** With Watch on you also hear one sentence about agents you never touched. With it off they stay quiet.
- **Updates say only what is new.** An update no longer repeats what an earlier one already told you.
- Noberro names an agent by its project and session title, never by its short id, and says what a commit changed instead of its hash.
- With Focus agents on, the Herdr window moves to each agent as Noberro names it, including when it read several agents, and skips an agent that has no tab.
- The log has a line for every agent report and what became of it.
- A writer in Discuss says one word after its first draft and no longer asks whether it works.
- On iPhone, a Bluetooth output shows a neutral wireless symbol. AirPods symbols appear only for AirPods.
- On iPhone Duo, Chat fits every pose: a sheet in narrow windows, a panel beside the voice screen in wide ones, and always open on the left half of a half-open display.
- Settings on iPhone closes with one Done button that saves your changes, and the talk button shows Noberro's mark.

## 0.15.0 - 2026-12-30

- **Noberro on iPad and iPhone Duo.** The iPhone app also runs on iPad, fits both displays of iPhone Duo, and works in every orientation.
- **Voice comes first on iPhone.** The talk button is the home screen. Tap the assistant's name at the top to pick an assistant or a computer. Chat opens as a sheet on iPhone and as a column beside the voice screen on iPad.
- **Apple Watch pages.** Turn the Digital Crown to move between Talk, your buttons and the conversation. During a call the screen shows only the call, and the crown sets the volume. When a conversation ends because of a problem, the watch explains it in an alert.
- The iPhone and iPad app needs iOS 27.1 or later.
- These changes are in the iPhone, iPad and Apple Watch apps from TestFlight. The Mac app works as before.

## 0.14.0 - 2026-12-30

- **Switch assistants from your devices.** The iPhone, Apple Watch and CarPlay list your assistants and let you pick one. The choice becomes the active assistant on the Mac and every paired device, as if you had switched in the menu bar. The picker is unavailable during a call.
- The iPhone and Apple Watch apps need the matching build from TestFlight to show the picker. Older builds keep following the Mac's active assistant.
- Setting `NOBERRO_CONFIG` to a file path makes Noberro use that config file.

## 0.13.0 - 2026-12-30

- **Assistant profiles.** A profile keeps its own role, preferences, voice provider, connectors and conversation. Switch from the menu bar, with `Ctrl+Alt+P`, or with a shortcut you give a profile. Start one from the Coding, Home, General or Personal template, and choose how often it asks before acting.
- **Herdr is a connector you can turn off.** Each profile lists Herdr and Screen beside its own MCP connectors. With Herdr off, Noberro is a voice assistant for whatever the other connectors reach, such as your house.
- **Writers.** Speak and get a draft on your clipboard. **One shot** transcribes and writes once. **Discuss** is a voice conversation over a draft you can also type in, with **Undo** and **Start over**. **Better Prompt** (`Ctrl+Alt+X`, or `Ctrl+Alt+Shift+X` for Discuss) and **Better Email** come built in, and you can add your own.
- A writer can read the text on your clipboard as context. Turn on **Use clipboard as context** for that writer. The panel shows the text and lets you remove it.
- **Buttons.** Each profile has up to three buttons that run an instruction you write, with an optional shortcut. They replace the fixed catch-up in the menu, on iPhone, in CarPlay and on Apple Watch. Coding starts with **Catch me up**.
- **Generate a role.** Describe what a profile is for and Noberro writes its role from the profile's connectors. You compare it with the current one and choose **Use** or **Discard**. **Reference tools** lets it read a connector's guide first.
- **New Settings and menu.** Settings lists your profiles, your writers and the app-wide pages. The menu shows Talk, Chat, the active profile, its buttons and your writers.
- Each profile has its own External apps token. An app that connects with it uses that profile's tools.
- Noberro no longer reads your agents in the background every two minutes. Watch agents updates and timed checks work as before.
- Your settings move to the new layout the first time this version starts.
- The iPhone and Apple Watch apps need the matching build from TestFlight. This GitHub release is for Mac only.

## 0.12.2 - 2026-12-28

- Chat shows deeply nested Markdown as plain text instead of crashing the app.
- Pasting several lines into a single-line field in Settings now puts a space between each line.
- When Noberro closes a command connector, it also stops processes the connector started, even when the command runs through a shell.

## 0.12.1 - 2026-12-27

- **Ask about the agent in front.** Noberro checks Herdr as soon as it hears speech and has clearer instructions to use that report instead of recent activity or a screenshot. It also accounts for Portuguese speech that sounds like "a gente" instead of "agente".
- **Hear the answer before the news.** Watch waits for you and Noberro to finish speaking, then gives you six seconds of quiet. Grok answers tool results separately from announcements, including results that arrive late.
- Grok reconnects if a reply never starts or stalls. A pending tool confirmation can continue without running the tool again.
- Muting in the middle of a sentence no longer leaves Grok waiting for you to finish before it can announce an update or let the connection rest.
- When you ask which agents are still open, Noberro skips terminals that have exited. You can still read their history.

## 0.12.0 - 2026-12-26

- **Talk and chat with Meta Muse.** In **Settings > Voice**, choose **Muse** and add your Meta Model API key. It works in voice and Chat, and can look at your screen and search the web. Muse uses Model API credits, separate from a Muse Code subscription.
- **Use connectors with Muse on This Mac.** Muse can't run connectors set to **Voice provider**. Settings shows which ones to change to **This Mac**. Muse can't search X.
- **Catch-ups follow your conversation.** **Brief me** starts with changes and decisions that matter to what you were discussing, and groups routine progress. Your order in **Settings > Instructions > Catch-up** still applies.
- **Pick up where you left off after a catch-up.** Ask about the news, or say "What were we talking about before that?" to return to the earlier discussion, even if you hang up and call back.
- **Voice no longer gets stuck connecting.** If the provider doesn't connect within 10 seconds, Noberro shows **Reconnecting** and tries again. It keeps what you said while waiting.
- On Apple Watch, the microphone no longer spins after voice reconnects. This fix comes with the Apple Watch app through TestFlight, not this GitHub release, which is for Mac only.

## 0.11.5 - 2026-12-26

- **Follow up without repeating the agent's name.** A clear follow-up goes to the agent you were discussing, even if another one is in front. If it isn't clear which agent you mean, Noberro asks. When you do give a name, it doesn't have to match exactly.
- **Messages go out sooner.** Voice and Chat no longer wait for window or wording checks before sending work to an agent.
- **Speaking again stops the reply, not the action.** Noberro stops talking when you interrupt, but it no longer automatically holds or cancels a pending action. If you change your mind, say what to correct.
- **Screen requests no longer get a second review.** The model you're talking to decides whether you asked it to look at or share your screen. Asking it to look is not a request to share. Your screen setting and macOS permission still apply.

## 0.11.4 - 2026-12-26

- **Noberro no longer tries to ignore other people.** The check that decided whether you were talking to Noberro is gone. It slowed replies and could lose your request, leaving the panel on **Thinking** with no answer.
- **Mute when you talk to someone else.** Noberro takes whatever the microphone hears as meant for it. Other people's speech can get an answer or start an action.
- **Everything heard appears in Chat.** If the voice model misses something you said, your words are still there and Noberro remembers them.
- Grok's replies and actions start as soon as they're ready, without waiting for the transcript of what you said.

## 0.11.3 - 2026-12-25

- **Interrupt Grok as soon as you speak.** Noberro stops playback when it detects speech instead of waiting to decide who you're talking to. A nearby conversation can also cut off an answer.
- **Hear replies sooner.** Grok can start answering while Noberro checks whether you were talking to it. If you meant someone else, you may hear the start of a reply before it stops. Actions still wait for the check, and side conversations stay out of Chat.
- You can speak at the opening tone. Noberro keeps your first words while it connects, and the floating panel no longer mistakes the tone for a reply.
- Captions follow the new answer when you interrupt, even if the previous answer hasn't finished.

## 0.11.2 - 2026-12-25

- **"This agent" means the one in front in Herdr.** Voice and Chat check which agent is in front before sending work, even if you haven't switched projects. If the request could go to the wrong project, Noberro asks which one you mean.
- If another agent was in front when you sent a message, Noberro asks which agent you meant before sending a correction. This applies even if Noberro automatically brought the recipient to the front.

## 0.11.1 - 2026-12-25

- **Steadier Tailcat connections.** Chat and voice requests over Tailcat no longer stall at the end when a closing packet is lost. When your iPhone and Mac connect through a relay, large transfers are paced so fewer packets are lost. Top speed on fast relays can be lower. Update Noberro on both your Mac and iPhone to get the full fix.

## 0.11.0 - 2026-12-25

- **Grok ignores side conversations more reliably.** Before Grok speaks or acts, Noberro checks whether you were talking to it. Talk to someone else in the room and nothing is said, done or added to Chat. The check sends the transcript and short excerpts of the last exchange to xAI's text model, which can add a small charge.
- **Say "wait, don't" while Noberro is working.** Pending actions hold until it knows whether you were correcting it. If it can't tell, it doesn't act and asks you to say it again.
- **Hear the actual result.** When an agent you're working with replies, Noberro explains what it found, what's still open and which option it recommends. News about other agents stays short.
- **Noberro is up to date when you start talking.** It checks active agents about every two minutes, even with notifications off, and summarizes only what changed. Summaries use your provider's text model and can incur charges.
- **Review your saved instructions.** **Settings > Instructions > Conversation** now adds your preferences to Noberro's built-in rules instead of replacing them. If you edited a copy of the old built-in prompt, it's kept for review but not used. Replace it with just your preferences.
- **Review connectors that use Voice provider.** **All tools** no longer gives the provider access. In **Settings > Connectors**, turn on each tool it may run by itself. Tools that can change things ask you to confirm.
- Looking at your screen no longer allows Noberro to send the picture. Ask it to share the screen with an agent.
- If you switch agents in Herdr and a request could mean either one, Noberro asks which you meant.
- Timed checks repeat only when you ask them to.
- For Grok, Portuguese and Spanish need a region in **Language**, such as `pt-BR` or `es-MX`. Settings tells you when a code isn't supported.
- Noberro no longer repeats a connector action when it can't tell whether the first one went through.

## 0.10.0 - 2026-12-25

- **Fewer replies to side conversations.** Noberro asks both voice providers to ignore speech meant for someone else and keep listening when unsure. You can still ask a follow-up without saying Noberro's name.
- **Use iPhone call controls.** Mute or hang up from the Lock Screen or your car's Bluetooth controls. Hanging up keeps your chat.
- **Call again from Recents.** Tap a Noberro call in **Phone > Recents** to talk to the last computer you selected.
- On iPhone, turn on **Settings > Show Noberro's logo on calls** to add a read-only contact so compatible cars can show Noberro's name and logo.
- The iPhone Action button can start **Talk** again while Noberro is in the background. The shortcut uses the computer you saved or the last one you selected.
- On Apple Watch, you can cancel pairing or tap **Retry** if your iPhone doesn't respond.
- Apple Watch retries the microphone if it doesn't start and shows an error instead of **Listening** if it still can't hear you. When you mute the microphone, the watch shows **Muted**.

## 0.9.0 - 2026-12-23

- **Schedule agent checks.** Ask "Check the build in five minutes" or "Check every ten minutes until it passes." Each terminal can have one timer. Hanging up leaves it running. Ask Noberro to cancel it or close the agent to stop it.
- **Get Mac notifications without starting a call.** Turn on **Agent notifications** for updates when any agent needs input, hits an error, or finishes a turn. Choose notifications, speech, or both in **Settings > Agents > When voice is off**. During a call, Noberro still waits for six seconds of quiet.
- **Catch up in Chat.** The menu shows the unread count next to **Chat**. Open Chat to jump to the first unread update, or click a notification to open that update.
- **Terminal reads include visible input.** Unsent drafts and autocomplete suggestions can reach the model along with agent output. Noberro asks the model to ignore them in summaries.

## 0.8.1 - 2026-12-23

- On Mac, turning off **Tell me when an agent is ready** after a voice session closes the floating bar instead of leaving it on **Off**.
- On iPhone, captions and the waveform follow long replies until Noberro finishes speaking.

## 0.8.0 - 2026-12-23

- **Use Noberro over cellular.** In **Settings > Devices** on your Mac, turn on **Tailcat (experimental)** to pair and connect your iPhone without a VPN or an open port. The same code works on Wi-Fi and cellular. Tailcat is off by default.
- **Already paired?** While your iPhone can reach your Mac over Wi-Fi or VPN, choose **Automatic** in **Settings > Connection** on your iPhone. Noberro tries a direct connection first and uses Tailcat when needed. You can switch to **Direct only** or **Tailcat only** without pairing again.

## 0.7.0 - 2026-12-22

- **MCP now shares your conversation by default.** Apps with write access get just `ask_noberro`. They use your history and instructions, and both the question and the answer appear in Chat. Read-only clients can't join the conversation.
- **Choose how apps manage agents.** In **Settings > External apps > Tools**, choose **Agent tools only** to keep the previous behavior, or **Ask Noberro + agent tools** to let an app bypass Noberro when you ask. Reconnect apps that remember the old tool list.
- `noberro stdio` and `noberro serve` use the running Mac app or `noberro talk` for chat. To manage agents without either one, pass `--tools agents`.
- **Customize your catch-ups.** In **Settings > Instructions > Catch-up**, choose what to cover and in what order. Noberro still checks your agents first.
- Voice keeps up with Chat when it reconnects, wakes after a pause, or switches voices. Say "go on" after interrupting an answer to pick up where you left off.
- After 12 hours of quiet, Noberro starts from what your agents are doing now. Earlier messages stay in Chat.
- A dropped connection no longer leaves Noberro busy or loses what you say while it reconnects.
- Long messages now reach the next turn in full.
- If an agent's result arrives while you're speaking, Noberro answers it separately.
- GPT-Live now gets your whole correction, so it can tell when you canceled a message.
- Chat no longer reports an agent switch you didn't make.
- xAI sticks more closely to your words when passing work to an agent and confirms the handoff once.
- Announcements follow the language you last spoke.

## 0.6.0 - 2026-12-21

- **Check for updates yourself.** **Settings > About** shows your version, and **Check for updates** looks for a newer one right away. When it's installed, **Restart** opens it. Noberro still checks on its own.
- **Each provider keeps its own vision model.** Before, a model you set for one provider was still used after you switched to the other, which could stop Noberro from seeing your screen. If you had set a vision model, enter it again in **Settings > Agents**.
- **Settings > Other clients** is now **External apps**.
- Noberro asks before it replaces your instructions with the built-in ones, and before it replaces the token that external apps use.
- Point at an error in Settings to read all of it.

## 0.5.0 - 2026-12-21

- **Go back from the orb to the floating panel.** Click the small button on the orb, or choose **Expand to panel** from the orb's right-click menu or the menu bar. **Toggle orb** does the same. You return to the small panel or to Chat, whichever you minimized. If voice ended in the meantime, Chat opens.
- **See on the orb that you're muted.** A crossed-out microphone replaces the wave. The orb's microphone button is gone: right-click the orb and choose **Mute microphone**, or set a shortcut for it.
- **More shortcuts.** **Settings > Shortcuts** adds **Mute microphone**, **New conversation**, **Show context**, and **Settings**, all off by default. Click × next to any shortcut to remove it.
- **See when an update is ready.** The menu bar icon gets a small dot, and **Restart to update** is orange in the menu.
- The menu bar menu and the orb's right-click menu have icons.

## 0.4.0 - 2026-12-21

- **Choose which tools each connector shares.** MCP servers are now **Settings > Connectors**. After you update, your existing servers share no tools until you select them: open each connector, click **Test connection**, and turn on the tools you need. A connector that uses **Voice provider** needs **All tools**. New and imported connectors start off.
- **Take back a prompt by voice.** Tell Noberro you didn't mean what it just sent. A prompt still waiting in the agent's queue is removed. If the agent already started, Noberro stops it and sends the correction. It leaves the agent alone when you have unsent text in its input box.
- **CarPlay controls work.** The call screen now has Mute and End buttons, and closing the screen ends the conversation. Before, a closed conversation kept running and **Talk** stopped responding.
- **Drag the floating panel anywhere** by its top row. To minimize it to the orb, point at the top row and click the mark at its left edge. The orb now matches the panel's colors.
- Summaries of omp, Claude Code, and Codex leave out the input box, suggestions, and footer on the agent's screen.
- xAI voice and chat always use high reasoning.
- OpenAI voice adds GPT-Live 1.2, more voices, and a speaking pace setting. GPT-Live 1.1 stays the default, and faster paces may have little effect. The reasoning switch shows the level it sends for the model you choose.
- Finding a project by name only matches folders that are Git repositories.

## 0.3.0 - 2026-12-21

- **Click the orb to start or end voice.** The orb stays in place. Click its microphone to mute or unmute, or right-click the orb for **Open Chat** and the other menu bar actions.
- Set **Toggle orb** in **Settings > Shortcuts** to switch between Chat and the orb without losing your draft. The shortcut is off by default.
- The orb's waveform moves more smoothly as you speak and settles when you pause.
- **Talk** at the top of Chat on Mac starts voice. Ending voice leaves Chat open. A double-click no longer starts and immediately ends a call.
- Chat on Mac, iPhone, and Apple Watch shows formatting such as bold text and inline code in Noberro's replies.
- **Fewer agent updates in Chat.** Noberro summarizes decisions, blockers, failures, and work you asked an agent to finish. Routine progress stays out of Chat. Ask for an update to get the details.

## 0.2.0 - 2026-12-20

- **Update the Mac, iPhone, and Apple Watch apps together.** Older apps can't connect to the new version, even for voice.
- **One conversation across devices.** Talk on your Mac, type a follow-up on your iPhone, and read the answer on your watch. Typed messages get silent replies and don't need microphone access. Ending a call keeps the conversation.
- **Your Mac saves recent history.** The menu bar app saves the last 200 completed lines as plain text in `conversation.json` beside `config.toml`. Paired devices can read and reset this history. Choose **New conversation** to clear the history and context for everyone without stopping your agents.
- **Chat opens below the floating panel.** Press `Ctrl+Alt+C` or click the chat bubble. Escape hides Chat without losing your draft. You can mute the microphone or end the call from the panel.
- **Minimize to orb** in Chat's menu or the menu bar puts the conversation in a small circle you can drag anywhere. Captions appear while someone speaks and disappear after a pause. Click the orb to reopen Chat.
- Mac Settings groups related controls together and gives the sidebar and rows more room.
- **iPhone opens ready to talk.** Tap the microphone to start or **Chat** to type. Calls start on speaker. Lift the phone to your ear to switch to the earpiece, or choose an audio output during the call.
- On Apple Watch, tap **Catch me up** for a spoken update or tap the latest reply to read the conversation. The volume control appears only when you change the volume.
- Noberro can find a project by name in the folders you choose and start an agent there even when the project isn't open in Herdr.
- The MCP server's `skill` tool explains how to use the agent tools. Noberro now tells the model only about tools it can use.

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
