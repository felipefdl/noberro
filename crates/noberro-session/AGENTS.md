# crates/noberro-session

One computer-hosted conversation behind the cheap `Session` handle. Voice connections and typed turns share the tools, memory, and transcript. The module docs of `session.rs`, `session/*.rs`, `provider/*.rs`, and `herdr_app.rs` describe the behavior; this file holds what an editor must keep.

## Modules

- `session.rs` and `session/`: `Session` and the actor (`actor.rs`), shared transcript (`history.rs`), model memory (`memory.rs`), agent digests (`digests.rs`), the microphone side of a resting connection (`rest.rs`), usage (`usage.rs`), and how much of an answer has been heard (`speech.rs`).
- `provider.rs` and `provider/`: the `VoiceProvider` seam and the provider catalog; `xai.rs` and `openai.rs` (GPT-Live with Responses delegation), each with its `sequencer.rs`; `meta.rs` (Muse, whose backend is the typed-chat loop in `chat.rs`); `responses.rs` (the shared Responses HTTP API); `sample.rs` (voice samples).
- `tools.rs` and `tools/`: the `Registry` over `ToolSource`s: `agents.rs`, `screen.rs`, `clipboard.rs`, `mcp.rs`, and `import.rs` (MCP JSON import).
- `prompts.rs`: every text the session adds to a conversation; see `docs/prompts.md` before changing one. `tone.rs`: the start tone.
- `herdr_app.rs`: peeks, briefs, and the agent in front in the Herdr window; the brief overlay mod it installs is `herdr-app-mod/`.
- `audio.rs` (`AudioDevice`, `AudioOpener`), `screen.rs` (capture and pixel work), `config.rs`, `secrets.rs`, `logging.rs`, `util.rs` (`util::Task`).

## Conventions

- Every session state change happens on the actor task. Timers and slow work are `util::Task`s (aborted on drop) that report back through `Internal` with the generation or connection they belong to; reports for an ended session or a replaced connection are dropped.
- Only `provider/` knows a wire protocol. A new provider is a module under `provider/`, an arm in `BuiltinProviders`, an entry in `provider::PROVIDERS`, and defaults in `ProviderSettings::default_for`; its settings live in `Config::providers` under its id.
- Client events that order a conversation (function outputs, user text, follow-ups, `response.create`) go through the provider's sequencer.
- `prompts/conversation.rs` owns the fixed prompts. Keep speaker policy in `voice_instructions`, separate from `backend_context` and `backend_with_preferences`. Use `single_voice_instructions` for Grok and `chat_instructions` for written replies.
- A built-in prompt names only the tools its model is offered. `prompts::Offered::of` reads the provider's tool list, never settings. Gate each tool reference on its `Offered` field, including in descriptions and app messages. `Offered::ALL` is for tests, not the Instructions editor. Add preferences to each role's policy. Never import a saved template as active policy.
- On a tool or Watch change, keep the open conversation's tools, instructions for both models and base prompt for reconnects in sync. Check the initial setup and the live `ToolUpdate` in `tests/session.rs`, and the provider payloads in the wire tests.
- Model-facing text calls the human "the person", never "the user"; `User:` stays only as the role label of transcript lines and in a provider's `role` field.
- Tool names: built-in agent tools unprefixed, MCP tools `<label>__<tool>`, sanitized and made unique in `tools::routes`. The session gets the guide directly, never the built-in `skill`, `watch_agents` or `wait_agent` tools. Drop `send_message`'s `wait_seconds` argument and its sentence from the description: the session never waits on an agent.
- Voice ends only by the person (`end_conversation` after a spoken farewell, `Session::stop`, `Session::toggle`) or a failure. Only the person mutes the microphone (`Session::set_muted`) and only the person starts a catch-up.
- `Session::chat` is silent and must work without audio or a realtime voice connection. `Session::send_text` is the CLI path into an open voice session. Only `reset_context` clears shared history. Tests opt into persistence with a temporary path, never the app's file.
- Built-in tool outputs and app messages in `prompts.rs` state facts for the model, never a line it could relay to the person. Confirm a later check only when `set_timer` succeeded. Keep scheduled checks tied to the conversation, not the voice connection.
- `herdr-app` calls for peeks, briefs, and the agent in front are optional: each is bounded by `herdr_app::CALL_TIMEOUT` and a failure is a debug line. Starting agents is not optional: the agents source builds `Agents` with `HerdrAppSettings::window` whether `[herdr_app] enabled` is on or off.
- The agent in front is context for "this agent", not a condition for delivery. Refresh that context in the background. Send text and run calls immediately, even when the window is slow, unavailable or showing a different agent.
- An `in_front_note` claims the person just moved, so it goes out only when the agent in front differs from the one the model was last told of. Voice and the first typed turn start from a baseline read (`check_front(true)`), and typed turns keep `front_told` between them.
- Wake a resting connection before logging what the model is still to tell: the record a connection opens with counts as already said.
- Hold microphone input before opening audio or playing the start cue. Keep Connecting through tool discovery and the handshake. Release held audio in order on `Ready`, never to a later session. `connection_lost` clears the state of the turn it cut off, since that turn's closing events never come. New per-turn state goes in `drop_turn` too.
- What was said has one record: the running log (`session/memory.rs`). `renew_prompt` hands it to every provider before a connection after the first (`provider::Record`), typed turns another model answered included, and a restart for changed voice settings goes on with it. A provider keeps no history of its own. Words are kept whole up to `WORDS_CHARS`; only tool lines and app lines are shortened further, and a cut to a total falls between entries.
- An answer whose playback was cut is logged with `prompts::interrupted`: what the person heard, then what they did not. The transcript people see keeps the full text.
- A tool that gives an agent work belongs in `updates::assignment`. A correction replaces or withdraws the assignment used to review the agent's reports.
- On Grok, flush output at speech detection, including after `TurnDone`. Preserve the heard position. Do not change microphone or device behavior to fix provider delays.
- Keep utterance tracking for history and captions independent of playback and tool dispatch. Exercise both transcript orders: before and after the first audio or call.
- Every transcribed utterance goes in the chat and the record, answered or not. A `ProviderEvent::UserRecord` begins no request. New speech interrupts playback, not tool dispatch.
- Keep screen use on request in the prompts and tool descriptions. A look is not permission to share. Enforce tool availability and validate the actual arguments before capture.
- An audio device closes itself by ending its microphone; the actor then opens audio again through the `AudioOpener`. That is how `noberro-remote`'s `AudioSwitch` moves the audio to a device and back: the actor knows nothing of devices.
- Prices (`ProviderInfo::voice_prices`) and context windows come only from a published page cited in the code; without one the value is `None`.
- Secrets never go in `Config` or logs; key names come from `secrets::keys`. Anything carrying a session start payload or tool definitions is logged through `logging::redacted`. Audio payloads are logged as sizes only.

## Measured provider behavior

Keep live measurements unless a new measurement says otherwise, and record the new numbers where the old ones were. Wire tests alone do not establish what a service accepts.

- Muse (`provider/meta.rs`): its module doc lists what was measured about replies and interruptions. Replies to each utterance are automatic, and speech cancels the reply in progress. Newer words also stop the backend, so what they stopped is handed to the next turn: without that, an action followed at once by a question was lost in 2 of 4 runs, and with it 16 of 16 ran exactly once. Six seconds of speech sent at two and four times playback speed were transcribed whole. A session seeded with two assistant items in a row opens, then refuses its first `response.create`: `turns::history` joins them. One 8,000-byte history item was accepted and remembered.
- GPT-Live (`provider/openai.rs`): its module doc lists what was measured, and the rules derived from it have wire tests in `provider/openai/wire_tests.rs`, among them: silence stands in for the microphone when no audio comes (`fill_input`; a Live session with no input audio never speaks), and an answer given with no backend work is judged and the backend started when work was due (`judge_answer`). `session.commentary.append` was spoken one time in three, so nothing relies on it.
- GPT-Live settings (`gpt-live-1.1` with `gpt-6.3-astra`): `session.update` rejects `session.instructions` with `unknown_parameter` and drops the whole update. The next turn still called the removed tool. Send only `delegation.responses.instructions` and `delegation.responses.tools` together. A direct probe confirmed the continuation used the new instruction even when the update preceded the pending function result. In five turns through `Session`, Live acknowledged all three updates: two sent before returning the spoken Watch commands' results and one for a tool reload. The next turn used the replacement tool and backend prompt before the quiet reconnect. Only the changed voice prompt required a new `session.start`; the conversation recalled a first-turn detail afterward.
- GPT-Live pace (`gpt-live-1.2`, `marin`, `gpt-6.3-astra`): a live session called a function and spoke its result. For 0.75x, 1x and 1.5x, a percentage at the end of the voice prompt gave median durations of 4372, 4771 and 4576 ms. Leading with delivery cues and the target gave 5416, 4437 and 4540 ms. Slowing down worked better; 1.5x was not reliably faster. Treat speeds as directions, not playback rates. Compare five matching `send_follow_up` readings per setting from first to last speech sample; `send_text` adds a variable spoken acknowledgement.
- xAI context (`VoiceProvider::send_context`): the answer to a spoken turn ignores a text item added before or during it, while an instructions update is silent and used by the next answer. Context therefore goes into the instructions (`session.update`) as quoted data, never into a conversation item, and a message to answer waits in the sequencer until the spoken turn has its own answer. OpenAI's backend gets the note as data without a `response.create`. Typed turns get role-bearing history and separate app data before the current message.
- xAI tools: a `session.update` with instructions and no `tools` keeps the session's tools (the next turn called one in 6 of 6 runs), so an unchanged list is not sent again.
- xAI prompt (`grok-voice-latest`, typed Portuguese requests, scripted tool results): allowed one line before the first tool call and told to name the recipient after, the model acknowledged a handover twice in 11 of 11 runs. With `single_voice_instructions` it called the tool first and spoke once in 11 of 11. Given a failed send, it had sent again unasked (8 sends in 3 runs); with the request rules it reported the failure after one.
- xAI padding (`grok-voice-latest`): asked to pass on "commit everything", it sent a brief with steps and limits nobody named. Replaying 16 moments of real conversations that were not used for tuning, five runs each, 44 of 80 messages asked for something the person had not. A prompt rule, the tool's description, its argument docs, and an argument quoting the person made texts shorter but left most of them padded. An earlier length check reduced this to 19 of 80 but made the model repeat all 32 rejected calls. Keep length guidance in the prompt.
- xAI interruptions: a record that held an interrupted briefing as fully said made "go on" fail (0 of 6 runs told the unheard part). With `prompts::interrupted` 5 of 6 did, and the mark was never read aloud.
- xAI announcement language (`language_rule`): told only the configured language, the model announced in it after the person had switched to another (0 of 6 right). Allowing the language last spoken made 6 of 6 right. In 30 of 30 other runs it kept the configured one: no switch, a switch back, English words in a Portuguese sentence, and speaking first.
- xAI resume: the service accepts any `conversation_id`, an unknown one included, and silently starts empty; a real resume replays kept items before `session.updated`, and after 60 to 300 s it replayed only the assistant's reply. The text record (`VoiceProvider::send_history`, `# This conversation so far`) is what carries a conversation across a rest (a question right after reconnecting was answered from it in 3 of 3 runs); the id is still sent.
- xAI bills a connection for its whole duration, so its connection rests after `REST_AFTER` of quiet (`ProviderInfo::rests`). After a rest, `Ready` came 0.6 s after connecting, and held audio (0.5 s of silence, then 4 s of speech) sent in one burst right after `Ready` was transcribed in full and answered: that is why `session/rest.rs` holds audio and replays it then. The microphone is digitally silent between words only through the audio crate's speech gate, so with the gate off a connection never rests.

## Tests

- `tests/session.rs`: `FakeProviders`, `FakeSource`, `FakeAudio` on paused tokio time; extend them rather than adding network or audio.
- `tests/agent_in_front.rs` and `tests/session.rs` drive a fake `herdr-app` (`FakeWindow`); every other test keeps `[herdr_app]` off, so none reaches a real window or app home.
- `tests/clipboard.rs` injects a fake clipboard with `DefaultSources::with_clipboard`. Pixel work lives in `screen::process` and is tested on synthetic images.
- `tests/screen.rs` uses `fake-hc-for-session`, this crate's build of the `noberro-agents` `fake-hc`.

```sh
just task noberro-session
just t noberro-session 'binary(session)'
```

## Rules (from actual mistakes)

1. Announcements and briefs leave the microphone open. Muting it until their audio played kept the person from interrupting, and a turn that ended without a turn end left the session muted for good.
