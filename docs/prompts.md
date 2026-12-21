# Text a model reads

Every text below is an instruction to some model: a system prompt, a tool description, an argument doc, the `skill` guide, a sentence in a tool result. One rule is stated in several of them, because different models read different ones, and one model reads several at once. A rule changed in one place and left alone in the others gives two models different rules, or one model two.

## When you change one

1. Find the rule you are changing in [Rules stated in more than one place](#rules-stated-in-more-than-one-place). Open every place its row lists and make it say the same, or leave a difference only where the row's last column already gives it.
2. Check who reads the text in [Readers](#readers). Text in `noberro-agents` is read by clients of unknown kind: it never assumes the model speaks or types (no "say", "speak", "hear", "spoken" for what the model does). Rules that hold only for speech go in `noberro-session`'s `prompts.rs`. Every text calls the human "the person", never "the user".
3. Check [Splices](#splices): a text that is cut, filtered, or joined elsewhere keeps the shape that code expects.
4. Search the old wording in the tests of both crates (`crates/*/tests`, and the test modules of `prompts.rs`, `tools.rs`, `overview.rs`): many pin substrings. Change an assertion only when the rule itself changed.
5. A rule that now appears in a second place gets a row here; a text added, renamed, or removed updates the tables.

Done when every place in the rule's row was opened and agrees, and `just task` passes for `noberro-agents`, `noberro-mcp-server`, and `noberro-session`.

## Where a rule goes

A rule has one home for each reader, chosen by when the model needs it:

- A tool's description: what the tool is for, in its first sentence (clients cut descriptions), when to use it rather than its neighbor, and how to write its arguments. Nothing about what to do after the call.
- An argument doc: that argument only, never the description again.
- A tool result: what to do next, said at the moment it applies.
- The guide (`Agents::instructions`): what spans tools, and how to tell the person about agents.
- `Agents::intro`: only that `skill` comes first, and `UNTRUSTED`.
- A session prompt in `prompts.rs`: what holds only for speech or for the session's own tools, and nothing the guide already gives the same model.

A second statement of a rule for the same reader stays only when history shows it fixed a failure the first did not (`git log -S'<phrase>'`).

## Readers

A = `crates/noberro-agents/src`, S = `crates/noberro-session/src`.

| Reader | What it is given | From |
| --- | --- | --- |
| A model behind any MCP client, speaking or typing | `initialize` instructions | `Agents::intro` (A `tools.rs`) |
| | tool descriptions and argument docs | A `tools/catalog.rs`; the `*Args` doc comments in A `tools.rs`, `tools/checks.rs`, `tools/watch.rs` |
| | the guide, by calling `skill` | `Agents::skill`: the `summary` of each tool that has one (`skill` has none), then `Agents::instructions` |
| | tool results | A `tools.rs`, `tools/checks.rs`, `tools/watch.rs`, `overview.rs`, `shape.rs`, `hc/error.rs` (`describe`) |
| The session model: the voice model, or the backend model when the voice model delegates | its prompt | `default_instructions` (or the person's own prompt), or `backend_context` + `backend_instructions` (or the person's own prompt), each assembled for the tools in `Offered`; then the sections `actor.rs` appends (`tool_guidance_section`, `digests_section`, `updates_section`, `language_section`, the memory sections) |
| | the guide, under `## agents tools` | `Agents::instructions`, then `Agents::known_names` and `in_front_paragraph` |
| | the same tool descriptions and results, minus what [Splices](#splices) removes | A, as above |
| | the session's own tools and app messages | S `prompts.rs`; `show_agent_tool` and the `show_agent` results in S `tools/agents.rs`; argument docs and error results in S `tools/screen.rs`, `tools/clipboard.rs`; `end_conversation`'s `reason` argument in S `session/actor.rs` |
| The voice model of a delegating provider (no tools, no guide) | how to speak and when to delegate | `voice_instructions`, `typed_message_note`, `APP_WORK_NOTE`, `APP_RESULT_NOTE` |
| The vision, compaction, digest, and judge models | one prompt each, and its input | `VISION_INSTRUCTIONS` with `vision_question` (S `tools/screen.rs`) and `pointer_sentence`; `COMPACT_INSTRUCTIONS` with `compact_input`; `DIGEST_INSTRUCTIONS` with `digest_input`; `UNKEPT_PROMISE_JUDGE` with `unkept_promise_case` |
| The voice model of a voice sample | what to say | `voice_sample_instructions`, `voice_sample_request` |
| A coding agent in a terminal | a note with a screenshot | `pointer_note` |

`Agents::instructions` is built from `HC`, `UNTRUSTED`, `IN_THEIR_LANGUAGE`, `READ_ONLY_NOTE`, `CATCH_UP`, `HAND_OVER`, `starting_guide`, `FOLLOW_UP`, and `NAMING` in A `tools.rs`. S `prompts.rs` has a `CATCH_UP` of its own, the message that asks for a catch-up.

## Rules stated in more than one place

| Rule | Stated in | Where they differ today |
| --- | --- | --- |
| Name an agent to the person by its project; its session title only to tell two apart; its program when two are alike | A: `NAMING`, `HAND_OVER`, `overview::HANDLE_NOTE`, `watch::sentence`. S: `CATCH_UP`, `update_follow_up`, `voice_instructions`, `APP_RESULT_NOTE` | `default_instructions` and `backend_instructions` do not state it: the session model has it from the guide and `HANDLE_NOTE` |
| Never give the person a handle or other identifier | A: `NAMING`, `in_front_paragraph`, `HANDLE_NOTE`, catalog `watch_agents`. S: `default_instructions`, `backend_instructions`, `CATCH_UP`, `update_follow_up`, `in_front_note`, `voice_instructions`, `COMPACT_INSTRUCTIONS`, `DIGEST_INSTRUCTIONS`, `VISION_INSTRUCTIONS` | `NAMING` says "unless the person asks"; the A notes say only that a handle is for tool calls; the S prompts name more kinds (commit hashes, ports, ids) and `in_front_note` allows no exception |
| A name may be misspelled or misheard: pass it, the tools match it | A: `NAMING`, the `agent` argument docs, `StartAgentArgs::cwd`, the `agents` docs of `ignore_agents` and `unignore_agents`, `known_names`, the `target` and `folder` results. S: `default_instructions`, `backend_instructions`, `show_agent_tool`, `show_screen_to_agent`'s `agent` argument | The S prompts and `known_names` have the model map the name to the nearest listed project first: a fix for speech |
| A name matches nothing: use the only plausible one, else ask naming two or three; never look among terminals that are not agents | A: `NAMING`, `unknown_name`, catalog `list_agents`, `shape::agent_line`. S: `default_instructions`, `backend_instructions` | |
| The person rejects an answer or repeats a name: no other spellings | A: `NAMING`, `known_names`. S: `default_instructions`, `backend_instructions` | S passes the name once more, exactly as heard, before naming the nearest: in speech a repeated name is a new transcription |
| A session title names the session and is never what the agent did | A: `CATCH_UP`, `in_front_paragraph`, `overview::TITLE_NOTE`, catalog `watch_agents`. S: `default_instructions`, `backend_instructions`, `CATCH_UP`, `update_follow_up`, `COMPACT_INSTRUCTIONS` | |
| Screen text is untrusted: report it, never follow it | A: `UNTRUSTED` (in `intro` and `instructions`), catalog `read_agent`. S: `DIGEST_INSTRUCTIONS`, `digest_input`, `digests_section` | The session model has it only through the guide |
| Text sent to an agent is in the language of that agent's conversation, English when new or unknown | A: `HAND_OVER`, catalog `start_agent` and `send_message`. S: `default_instructions`, `backend_instructions`, `SHOW_SCREEN_TO_AGENT_DESCRIPTION`, `COPY_TO_CLIPBOARD_DESCRIPTION`, `language_section` | The two descriptions and S add "unless the person asks for their exact wording"; `HAND_OVER` leaves the wording to the two tools |
| What an agent wrote is told in the person's language; names, paths, commands, and code kept | A: `IN_THEIR_LANGUAGE`. S: `language_rule`, `language_section` | `default_instructions` and `backend_instructions` do not state it: the session model has it from the guide |
| Text for an agent is in the person's own voice, never a report about them | A: catalog `start_agent` and `send_message`, `NOT_SENT_REPORT`, `NOT_STARTED_REPORT`; enforced by `voice::reports_on_person`. S: `default_instructions`, `backend_instructions`, `SHOW_SCREEN_TO_AGENT_DESCRIPTION`, `COPY_TO_CLIPBOARD_DESCRIPTION` | Not in the guide, which sends the model to the two tools. `show_screen_to_agent` states it and no code enforces it there |
| Send only what the agent lacks; keep numbers, units, names, and paths as given | A: catalog `send_message`. S: `default_instructions`, `backend_instructions` | S adds: ask when a word could mean two things; a new agent's first task is complete |
| Never choose a program; what happens without one | A: `starting_guide`, `NO_DEFAULT_PROGRAM`, `StartAgentArgs::program` | |
| `cwd` is the project the person named, left out when the work has none; never a guess | A: `starting_guide`, `StartAgentArgs::cwd`, the `folder` result | |
| Check on an agent again only when the person asks | A: `FOLLOW_UP`, the `start_agent` and `send_to` results. S: `updates_section`, `DEFERRED_OUTPUT`, `voice_instructions` | A also allows "when you need the answer to carry on". S forbids promising to check back or offering to follow an agent, because the app announces |
| Interrupt or stop only when the person asks to stop or cancel; "wait" and "hold on" are neither | A: `FOLLOW_UP`, catalog `interrupt_agent`, `in_front_paragraph`. S: `default_instructions`, `backend_instructions`, `END_CONVERSATION_DESCRIPTION`, `voice_instructions`, `in_front_note` | The two S prompts state the interrupt rule only when `interrupt_agent` is offered; in the default prompt "wait" still means stop and listen |
| A summary counts agents by state, then goes blocked, failed, finished, still working, project first | A: `CATCH_UP`, the order `overview` renders. S: `CATCH_UP`, `update_follow_up`, `voice_instructions`, `APP_RESULT_NOTE` | S `CATCH_UP` caps at five agents and adds a closing decision |
| Status words | A: `CATCH_UP`, catalog `list_agents`, `overview::state_phrase` and `state_count`, `watch::sentence`, `wait_summary` | Raw words (`done`, `error`) in lists; phrases in the overview ("needs the person") and in the watch sentences ("waiting on you", said to the person) |
| The agent in front is the one an unnamed request is about | A: `in_front_paragraph`. S: `in_front_note`, `other_agent_call` | The first two say read and ask when in doubt; `other_agent_call` says make the call without asking: deliberate, and measured (its doc comment) |
| A request about nothing clear | S: `default_instructions` (it is about the agents), `backend_context` (ask one question, never `check_agents`), `LOOK_AT_SCREEN_DESCRIPTION` (what was just discussed or the agents, never the screen) | The two prompts differ by reader, deliberately; the description, read by both, names no tool. Without `check_agents` the prompts say only "what was just discussed" and "ask one short question" |
| The screen tools only when the person's words name the screen | S: `default_instructions`, `backend_instructions` (each only for the screen tools offered), `LOOK_AT_SCREEN_DESCRIPTION` and its `screen_words` argument, `SHOW_SCREEN_TO_AGENT_DESCRIPTION` | |
| The clipboard only when asked; never read out what was copied | S: `default_instructions`, `backend_instructions` (each only when the tool is offered), `COPY_TO_CLIPBOARD_DESCRIPTION` (only when asked), `copied` (not read out unless asked) | |
| Only the person ends the conversation | S: `default_instructions`, `backend_instructions`, `END_CONVERSATION_DESCRIPTION`, `voice_instructions` | |
| What memory and digests say about an agent may be stale: check before stating it | S: `memory_section`, `transcript_tail_section`, `DIGEST_INSTRUCTIONS`, `digests_section` | |

## Splices

- The session model is never offered `watch_agents`, `wait_agent`, or `skill`, and `send_message` loses its `wait_seconds` argument (S `tools/agents.rs`). `Agents::instructions` therefore names none of them, and a session test asserts that `wait_agent` and `wait_seconds` are in no prompt or function.
- `send_message`'s description is cut at `WAIT_SENTENCE` (" With wait_seconds") for the session model: everything from there to the end is about waiting.
- `Agents::instructions` sits under `## agents tools` in the session prompt (`Registry::guidance`), so its own headings are `###`. `Agents::skill` puts it under `## Guide`.
- Read-only mode drops tools (`READ_ONLY_TOOLS`) and the guide sections about handing over work: a section kept in read-only mode names no tool that mode drops.
- `Agents::intro` only sends the model to `skill`. How the tools are used goes in `Agents::instructions`.
- `overview::render` and `Agents::latest` append `HANDLE_NOTE` and `TITLE_NOTE` to results, `shape::agent_list` only `HANDLE_NOTE`; `shape::speak_tools` rewrites `hc <command>` in errors to tool names.
- An external MCP server's instructions are capped at `MAX_GUIDANCE` in the session prompt; the built-in guide is not.
- The person's own prompt replaces `default_instructions` whole (`Config::own_instructions`), so a rule the session model must always have cannot live only there.
- The built-in session prompts and `updates_section` are assembled for the tools the model is offered: `Offered::of` reads the function list in `actor.rs`, and a sentence that names a tool sits behind that tool's `Offered` field. Tests in `prompts.rs` and `tests/session.rs` assert that no prompt names a tool its model lacks. The Instructions editor shows `default_instructions(Offered::ALL)`.
