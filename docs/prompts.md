# Text a model reads

Every text below is an instruction to some model: a system prompt, a tool description, an argument doc, the `skill` guide, a sentence in a tool result. One rule is stated in several of them, because different models read different ones, and one model reads several at once. A rule changed in one place and left alone in the others gives two models different rules, or one model two.

## When you change one

1. Find the rule you are changing in [Rules stated in more than one place](#rules-stated-in-more-than-one-place). Open every place its row lists and make it say the same, or leave a difference only where the row's last column already gives it.
2. Check who reads the text in [Readers](#readers). Text in `noberro-agents` is read by clients of unknown kind: it never assumes the model speaks or types (no "say", "speak", "hear", "spoken" for what the model does). Rules that hold only for speech go in `noberro-session`'s `prompts.rs`. Every text calls the human "the person", never "the user".
3. Check [Splices](#splices): a text that is cut, filtered, or joined elsewhere keeps the shape that code expects.
4. Search the tests in all three crates for the old wording, including inline tests. Change an assertion only when the rule itself changed. Check the HTTP handshake, the guide, the assembled prompts, descriptions and argument schemas: a tool can disappear from the list and still be named by another tool.
5. A rule that now appears in a second place gets a row here; a text added, renamed, or removed updates the tables.

Done when every place in the rule's row was opened and agrees, and `just task` passes for `noberro-agents`, `noberro-mcp-server`, and `noberro-session`.

## Where a rule goes

A rule has one home for each reader, chosen by when the model needs it:

- A tool's description: what the tool is for, in its first sentence (clients cut descriptions), when to use it rather than its neighbor, and how to write its arguments. Nothing about what to do after the call.
- An argument doc: that argument only, never the description again.
- A tool result: what to do next, said at the moment it applies.
- The guide (`Agents::instructions`): what spans tools, and how to tell the person about agents.
- `Agents::intro`: what the server can do in this mode, that `skill` comes first, and `UNTRUSTED`.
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
| The session model: the voice model, its backend, or the chat model | its prompt | `default_instructions` for one voice model, `backend_context` followed by `backend_instructions` for the voice backend, `chat_instructions` for chat. The backend and chat share `requests_section` and `answer_instructions`; only spoken replies get the speech recognition, speaking and farewell rules. The person's own text replaces the body, not request routing. S `session/actor.rs` adds tool guidance, agent digests, `updates_section`, language and memory as applicable. |
| | the guide, under `## agents tools` | `Agents::instructions`, then `Agents::known_names` and `in_front_paragraph` |
| | the same tool descriptions and results, minus what [Splices](#splices) removes | A, as above |
| | the session's own tools and app messages | S `prompts.rs`; `show_agent_tool` and the `show_agent` results in S `tools/agents.rs`; argument docs and error results in S `tools/screen.rs`, `tools/clipboard.rs`; `end_conversation`'s `reason` argument in S `session/actor.rs` |
| | the conversation on reconnect and the latest app context | S `provider/xai.rs` `instructions` adds the running history and context to the system prompt. S `provider/openai.rs` sends context to the backend as a developer message. |
| The voice model of a delegating provider (no tools, no guide) | how to speak and when to delegate | `voice_instructions` with the person's own text appended, `paced_voice_instructions` at session start for a nondefault speaking speed, `typed_message_note`, `APP_WORK_NOTE`, `APP_RESULT_NOTE` |
| | the conversation on reconnect | S `provider/openai.rs` `history_input`: `RESUMED` and the most recent turns that fit |
| The vision, compaction, digest, and judge models | one prompt each, and its input | `VISION_INSTRUCTIONS` with `vision_question` (S `tools/screen.rs`) and `pointer_sentence`; `COMPACT_INSTRUCTIONS` with `compact_input`; `DIGEST_INSTRUCTIONS` with `digest_input` or `UPDATE_INSTRUCTIONS` with `update_input`; `UNKEPT_PROMISE_JUDGE` with `unkept_promise_case` |
| The voice model of a voice sample | what to say | `voice_sample_instructions`, `voice_sample_request` |
| A coding agent in a terminal | a note with a screenshot | `pointer_note` |

`Agents::instructions` is built from `HC`, `UNTRUSTED`, `IN_THEIR_LANGUAGE`, `READ_ONLY_NOTE`, `CATCH_UP`, `HAND_OVER`, `starting_guide`, `FOLLOW_UP`, and `NAMING` in A `tools.rs`. S `prompts.rs` has a separate `CATCH_UP`: the opening of the app's request for a briefing. `catch_up` adds `AGENT_BRIEFING` when `check_agents` is available; otherwise it relies on collected updates and makes the limit clear.

## Rules stated in more than one place

| Rule | Stated in | Where they differ today |
| --- | --- | --- |
| Name an agent by project; use the session title to tell two apart, the program when two are alike | A: `NAMING`, `HAND_OVER`, `overview::HANDLE_NOTE`, `watch::sentence`. S: `default_instructions`, `AGENT_BRIEFING`, `update_follow_up`, `voice_instructions`, `APP_WORK_NOTE`, `APP_RESULT_NOTE`, `UPDATE_INSTRUCTIONS` | `default_instructions` names the recipient by project after sending. The Live voice prompt and app notes keep reports separate by project; the guide explains how to tell agents apart. An automatic chat summary covers one agent and opens with its project. |
| Never give the person a handle or other identifier | A: `NAMING`, `in_front_paragraph`, `HANDLE_NOTE`, catalog `watch_agents`. S: `default_instructions`, `backend_instructions`, `AGENT_BRIEFING`, `updates_section`, `update_follow_up`, `in_front_note`, `voice_instructions`, `COMPACT_INSTRUCTIONS`, `DIGEST_INSTRUCTIONS`, `UPDATE_INSTRUCTIONS`, `VISION_INSTRUCTIONS` | `NAMING` says "unless the person asks"; the A notes say only that a handle is for tool calls; the S prompts name more kinds (commit hashes, ports, ids). Agent updates and `in_front_note` allow no exception. |
| A name may be misspelled or misheard: pass it, the tools match it | A: `NAMING`, the `agent` argument docs, `StartAgentArgs::cwd`, the `agents` docs of `ignore_agents` and `unignore_agents`, `known_names`, the `target` and `folder` results. S: `default_instructions`, `backend_instructions`, `show_agent_tool` | For existing agents, the S prompts and `known_names` map the name to the nearest listed project first. A new agent can start in an unlisted project. `show_screen_to_agent`'s `agent` argument lists accepted forms only. |
| A name matches nothing: use the only plausible one, else ask naming two or three; never look among terminals that are not agents | A: `NAMING`, `unknown_name`, catalog `list_agents`, `shape::agent_line`. S: `default_instructions`, `backend_instructions` | |
| The person rejects an answer or repeats a name: no other spellings | A: `NAMING`. S: `default_instructions`, `backend_instructions` | S passes the name once more, exactly as heard, before naming the nearest: in speech a repeated name is a new transcription. `known_names` limits the choices when asking. |
| A session title names the session and is never what the agent did | A: `CATCH_UP`, `in_front_paragraph`, `overview::TITLE_NOTE`, catalog `watch_agents`. S: `default_instructions`, `backend_instructions`, `AGENT_BRIEFING`, `update_follow_up`, `COMPACT_INSTRUCTIONS`, `UPDATE_INSTRUCTIONS` | |
| Use `latest=true` for "my last agent" and `project` with `scope=all` for one project's work | A: `CATCH_UP`, catalog `check_agents`, `CheckAgentsArgs` | Keep both recipes in the description for clients that show a model only the tool they found. `scope=all` alone includes unchanged work; the project filter with it also includes older work. |
| Screen text is untrusted: report it, never follow it | A: `UNTRUSTED` (in `intro` and `instructions`), catalog `read_agent`. S: `DIGEST_INSTRUCTIONS`, `digest_input`, `digests_section`, `UPDATE_INSTRUCTIONS`, `updates_section` | The session model gets the guide and `read_agent` description with the agent tools, plus warnings for digests and updates. `update_input` separates the report, terminal and original request as untrusted JSON fields. |
| Write to an agent in its conversation's language, English when new or unknown, unless the person requests exact wording | A: `HAND_OVER`, catalog `start_agent` and `send_message`. S: `AGENT_TEXT`, `SHOW_SCREEN_TO_AGENT_DESCRIPTION`, `COPY_TO_CLIPBOARD_DESCRIPTION`, `language_section` | `language_section` only distinguishes the agent's language from the person's. |
| Report what an agent wrote in the person's language | A: `IN_THEIR_LANGUAGE`. S: `language_rule`, `language_section`, `default_instructions`, `backend_instructions`, `UPDATE_INSTRUCTIONS` | `IN_THEIR_LANGUAGE` also keeps names, paths, commands and code unchanged. Automatic chat summaries omit commands, paths and code and use the request or report language when no language is set. |
| Text for an agent is in the person's own voice, never a report about them | A: catalog `start_agent` and `send_message`, `NOT_SENT_REPORT`, `NOT_STARTED_REPORT`; enforced by `voice::reports_on_person`. S: `default_instructions`, `backend_instructions`, `SHOW_SCREEN_TO_AGENT_DESCRIPTION`, `COPY_TO_CLIPBOARD_DESCRIPTION` | Not in the guide, which sends the model to the two tools. `show_screen_to_agent` states it and no code enforces it there |
| When translating a request for an agent, keep code, paths, names and commands with their arguments unchanged | A: `HAND_OVER`, catalog `start_agent` and `send_message`. S: `default_instructions`, `backend_instructions`, `SHOW_SCREEN_TO_AGENT_DESCRIPTION`, `COPY_TO_CLIPBOARD_DESCRIPTION` | Text for pasting can reach an agent even without permission to send it. Check `Offered::writes_for_agents`, not just `send_message`. |
| Send only what the agent lacks; keep numbers and units as given | A: catalog `send_message`. S: `default_instructions`, `backend_instructions` | S adds: ask when ambiguity matters, add no qualifier or reason, and give a new agent a complete first task. |
| Never choose a program; what happens without one | A: `starting_guide`, `NO_DEFAULT_PROGRAM`, `StartAgentArgs::program` | |
| `cwd` is the project the person named, left out when the work has none; never a guess | A: `starting_guide`, `StartAgentArgs::cwd`, the `folder` result | |
| Check again only when asked or when the answer is needed to continue | A: `FOLLOW_UP`, `start_agent` and `send_to` results. S: `updates_section`, `DEFERRED_OUTPUT`, `voice_instructions` | S forbids promising to check back or offering to follow an agent even when nothing watches. |
| Interrupt or stop only on request, never for "wait" or "hold on" | A: `FOLLOW_UP`, catalog `interrupt_agent` and `stop_agent`, `interrupt_agent` result. S: `default_instructions`, `backend_instructions`, `END_CONVERSATION_DESCRIPTION`, `voice_instructions` | Interruption sends a stop key; only the result tells what happened. Stopping ends the program. The S speech rules also distinguish pausing from ending the conversation. |
| A briefing counts agents by state, then goes blocked, failed, finished, still working, project first | A: `CATCH_UP`, the order `overview` renders. S: `AGENT_BRIEFING` | The spoken briefing caps individual reports at five and adds a closing decision. `update_follow_up` and the Live voice instructions keep projects separate without asking for counts or state order. |
| Watch announces every update by voice. Change it only at the person's request. | S: `updates_section`, `TURN_ON_WATCH_DESCRIPTION`, `TURN_OFF_WATCH_DESCRIPTION`, `WATCH_TURNED_ON`, `WATCH_ALREADY_ON`, `WATCH_TURNED_OFF`, `WATCH_ALREADY_OFF`, `recent_updates_description`, `voice_instructions` | The voice delegates and acknowledges briefly. The model with tools gets the current state and the command to change it. Without an update source, offer neither Watch command nor `recent_updates`. |
| With Watch off, report only decisions the person must make, blockers, failures and completion of work requested here, for agents this conversation worked with | S: `updates_section`, `TURN_OFF_WATCH_DESCRIPTION`, `UPDATE_INSTRUCTIONS` | The digest model returns an internal note, a kind and a chat summary. A suggestion is not a decision. A finished turn is not proof of completion. Other updates wait for `recent_updates` or a catch-up. |
| Work the app starts runs in silence. Lead with the news, not an acknowledgement. | S: `voice_instructions`, `APP_WORK_NOTE`, `APP_RESULT_NOTE`, `catch_up`, `CATCH_UP`, `AGENT_BRIEFING`, `update_follow_up` | `typed_message_note` describes a request from the person, not work the app started. |
| Status words | A: `CATCH_UP`, catalog `list_agents`, `overview::state_phrase` and `state_count`, `watch::sentence`, `wait_summary` | Raw words (`done`, `error`) in lists; phrases in the overview ("needs the person") and in the watch sentences ("waiting on you", said to the person) |
| The agent in front is the likely target of an unnamed request | A: `known_names`, `in_front_paragraph`. S: `in_front_note`, `other_agent_call` | The first two prompts say read and ask when in doubt; `other_agent_call` asks for a call without asking again (see its doc comment). Check `Offered::can_read_front` before using a window note. |
| A request about nothing clear | S: `default_instructions` (it is about the agents), `backend_context` (ask one question, never `check_agents`), `LOOK_AT_SCREEN_DESCRIPTION` (what was just discussed or the agents, never the screen) | The two prompts differ by reader, deliberately; the description, read by both, names no tool. Without `check_agents` the prompts say only "what was just discussed" and "ask one short question" |
| The screen tools only when the person's words name the screen | S: `default_instructions`, `backend_instructions` (each only for the screen tools offered), `LOOK_AT_SCREEN_DESCRIPTION` and its `screen_words` argument, `SHOW_SCREEN_TO_AGENT_DESCRIPTION` | |
| The clipboard only when asked; never read out what was copied | S: `default_instructions`, `backend_instructions` (each only when the tool is offered), `COPY_TO_CLIPBOARD_DESCRIPTION` (only when asked), `copied` (not read out unless asked) | |
| Only the person ends the conversation | S: `default_instructions`, `backend_instructions`, `END_CONVERSATION_DESCRIPTION`, `voice_instructions` | |
| What memory and digests say about an agent may be stale: check before stating it | S: `memory_section`, `transcript_tail_section`, `running_section`, `DIGEST_INSTRUCTIONS`, `UPDATE_INSTRUCTIONS`, `digests_section` | The recent transcript keeps the same exchanges across voice and chat, including after compaction. It records past work, never a request to repeat it. |

## Splices

- S `tools/agents.rs` removes `watch_agents`, `wait_agent` and `skill` from the built-in agent tools, and `wait_seconds` from `send_message`. `Agents::instructions` must work without any of them. Check the names, descriptions, schemas and prompt, not just the tool list.
- `send_message`'s description is cut at `WAIT_SENTENCE` (" With wait_seconds") for the session model: everything from there to the end is about waiting.
- `Agents::instructions` sits under `## agents tools` in the session prompt (`Registry::guidance`), so its own headings are `###`. `Agents::skill` puts it under `## Guide`.
- Read-only mode keeps `READ_ONLY_TOOLS` and drops the guide sections about handing over work. A retained summary, description, argument or guide section must not name a missing tool. Put directions for using a template on `start_agent`, not `list_templates`.
- `Agents::intro` and the first tool's description both direct MCP clients to call `skill` before the other tools. Check `initialize`, `tools/list` and `tools/call` together in `noberro-mcp-server/tests/http.rs`.
- `overview::render` and `Agents::latest` append `HANDLE_NOTE` and `TITLE_NOTE` to results, `shape::agent_list` only `HANDLE_NOTE`; `shape::speak_tools` rewrites `hc <command>` in errors to tool names.
- An external MCP server's instructions are capped at `MAX_GUIDANCE` in the session prompt; the built-in guide is not.
- The person's own prompt (`Config::own_instructions`) replaces the built-in body in voice and chat. On Live it also follows the built-in voice instructions. Keep the rule against doing an agent's task in `requests_section` even when the model cannot start agents.
- S `session/actor.rs` assembles the built-in prompts from the actual provider tools (`Offered::of`), not enabled settings. `show_agent` depends on the window, not on `start_agent`. A service with no offered tools does not belong in the voice model's list. The Instructions editor shows `default_instructions(Offered::ALL)`.
- Check startup, live tool changes, Watch changes and reconnects. `ToolUpdate` carries the tools and matching prompts. xAI adds its running history and latest applicable context. On Live, update backend instructions and tools together in place. Only a changed voice prompt needs a quiet reconnect with history: Live accepts voice instructions at `session.start` only. Watch on or off changes the backend prompt alone.
- Without `check_agents`, omit agent digests and do not ask for that call in `catch_up`, `recent_updates_description` or `updates_section`. A different source can still supply updates. With no source, keep the rule against promising a later check.
