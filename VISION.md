# Noberro

## Vision

**A coworker you talk to while you work, who also keeps track of your coding agents.**

Noberro is a voice coworker for a person at their computer. It talks with them like a colleague looking at the same screen and, unlike a colleague, sees what every coding agent under herdr-core (`hc`) is doing: it reads their screens, sends them work, and tells the person when one is ready.

Noberro is open source under the MIT license.

This document defines the intended product and its boundaries. It is the product source of truth, not a feature list (the [README](README.md) has that), an implementation spec, or a plan.

## Who it serves and why

Noberro serves a person who works at their computer with several coding agents running at once in herdr-core terminals. Each agent finishes, gets stuck, or asks a question on its own schedule, and an agent that waits on the person may wait unnoticed. Keeping up means switching between terminals, reading long output, and typing replies, which pulls the person away from the work in front of them.

The change Noberro is for: the person keeps their eyes and hands on their own work and asks out loud, as they would ask a colleague at the next desk. "Check my agents." "Tell the billing one to go ahead." "What is this error on my screen?" The answer comes in a sentence or two, and the errand gets done. The person decides; Noberro carries the request and brings back the news.

## Product principles

- **Spoken like a colleague.** Everything Noberro says is heard, not read: one or two short sentences with the point in plain words, and more only when asked. It does not read out code, and it never speaks a machine identifier (a commit hash, a handle, a port) unless the person asks for that exact value; it says what happened instead.
- **The conversation belongs to the person.** Whoever opened it, a conversation stays open until the person ends it: a spoken goodbye, the shortcut, or a click. A pause or "hold on" does not end it, and Noberro never mutes the microphone; only the person does. With a provider that bills a connection by its duration, the connection rests through silence and comes back at the next word, so an open conversation costs nothing while nobody speaks.
- **It keeps track without being asked.** When an agent the conversation worked with finishes, gets blocked, or fails, Noberro says so at the next pause. It never promises to check back and never waits on an agent mid-conversation: work is asynchronous, and the news comes when it is ready. Other agents' news waits until the person asks; with Watch on, every agent's news is told, and Noberro opens a conversation to tell it. A catch-up happens only when the person asks for one.
- **It never talks about its own bookkeeping.** What Noberro remembers, ignores, or has queued stays behind the voice. Its tools and the app's messages state facts for the model, never a line to relay, so the person hears about their work and not about Noberro.
- **The person's voice to the agents.** Text Noberro types into an agent reads as if the person typed it: a direct request in the language of that agent's conversation, carrying only what the agent does not already have, with numbers, names, and paths as the person said them. A report about the person ("The user wants...") is refused and nothing is sent. After sending, Noberro names the agent that got it, so a wrong recipient is heard at once.
- **Agents live where the person can see them.** Every agent Noberro starts gets a tab in the Herdr window, in a space for the project it works on, and the window shows it. When the window cannot be opened, nothing starts and Noberro says why. Agents keep running after Noberro exits.
- **Unclear means the agents; the screen only when named.** A request that is unclear is about the coding agents. Noberro looks at the screen only when the person's words name the screen, a window, or looking.
- **The computer holds the conversation.** The voice session, the provider connection, the tools, and the agents stay on the computer. A paired iPhone, Apple Watch, or car is the microphone, the speaker, and a small status screen for that same conversation, and it reaches the computer directly, on the local network or over a VPN, with mutual TLS. One device holds the conversation at a time.
- **Costs and data in plain view.** While a conversation is open, Noberro shows how long it has been open, an estimate of what it has cost, and how much of it the model holds. API keys stay in the system keychain, audio is never written to a log, and the conversation memory lives in memory only: an app restart starts it empty.
- **Platform-agnostic, macOS first.** macOS is the first target, and no part of the design may assume it.

## Boundaries

| Out of scope | Why |
| --- | --- |
| A coding agent of its own | Work on code goes to the agents under hc; Noberro carries requests and news |
| A terminal manager | hc keeps the terminals and the Herdr window shows them; Noberro never exposes hc's command execution, file access, or other machines |
| A screen watcher | It looks at the screen when the person asks, and only then |
| A reader of long text | Answers are short and spoken; text meant to be read goes to the clipboard when the person asks for it |
| A phone or watch assistant with its own logic | Paired devices are thin clients of the session on the computer |
| A hosted service | No Noberro account or relay: the computer talks to the voice provider with the person's own key, and paired devices reach the computer directly |

## What success looks like

A person running several agents does not open a terminal to learn which one needs them: they ask out loud and get the answer in a sentence, or hear it at the next pause without asking. A request reaches the right agent in words the agent can act on, and a wrong recipient is caught the moment Noberro names it. The person steps away from the desk and the same conversation continues on the phone, the watch, or in the car. A conversation ends when the person says so and not before, and nothing Noberro says is about Noberro.
