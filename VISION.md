# Noberro

## Vision

**Direct your Herdr agents in one conversation, wherever you are.**

Noberro keeps track of the coding agents a person runs under herdr-core (`hc`). It can start an agent, pass along a decision, or explain what needs attention. Voice is the primary way to work with it. When the person would rather type or read, chat picks up at the same point.

Noberro is open source under the MIT license.

This document defines the intended product and its boundaries. It is the product source of truth, not a feature list (the [README](README.md) has that), an implementation spec, or a plan.

## Who it serves and why

Noberro serves a person who works at their computer with several coding agents running at once in herdr-core terminals. Each agent finishes, gets stuck, or asks a question on its own schedule, and an agent that waits on the person may wait unnoticed. Keeping up means switching between terminals, reading long output, and typing replies, which pulls the person away from the work in front of them.

At the desk, the person says, "Ask the billing agent to fix the failed test." On the train, they type, "What did it find?" In the car, they say, "Tell it to open a PR." They never have to name the project again just because they switched devices. The person decides; Noberro carries the request and brings back the news.

## Product principles

- **One conversation per computer.** Voice and chat share the same history, decisions and work in progress. A device can leave and come back without losing the thread. Only the person can start over. After 12 hours of quiet the model starts from what the agents are doing now; chat still shows the earlier lines.
- **MCP continues the conversation by default.** An external app sends requests through Noberro, with the same history and personal instructions. Both sides appear in chat. The person can share direct agent tools instead, or offer both routes. When both are available, the app should use direct tools only if the person explicitly asks to bypass Noberro's model. A failed request is never permission to repeat the work another way.
- **Reply the way the person asked.** Spoken requests get short spoken answers that also appear in chat. Typed requests get written answers without opening a microphone or playing audio. Leave out machine identifiers in speech unless asked. Preserve exact names, paths and commands in writing.
- **Personal preferences add to the rules.** The person chooses tone, detail, names and catch-up priorities. Those choices never grant a permission, enable a tool or replace the rules of a spoken or written reply.
- **Voice is under the person's control.** A goodbye, shortcut or click ends voice, not the conversation. A pause or "hold on" does neither. Only the person mutes the microphone. Until they do, Noberro takes what it hears as meant for it, with no wake word and no filter for other people. Prompt, reliable answers come first. Where connection time costs money, the voice connection rests through silence.
- **Keep track without being asked.** Noberro summarizes decisions, blockers, failures and the results of work the person requested. Routine turns stay quiet unless the person enables notifications for all agents. During voice, announcements wait for a pause. Outside voice, a notification and a chat summary are the default. Speaking automatically is a choice.
- **Catch up on request.** Lead with what matters to the person and group routine progress. A catch-up leaves room for questions about the news or a return to the earlier discussion, even after hanging up.
- **Know the work under discussion.** Keep context current even when notifications are off. When an agent the person is working with responds, explain its actual answer in the context of the request. For a decision, explain the options and recommend one when the evidence supports it. Other announcements stay brief. Background work never gives permission to act.
- **Check later when asked.** A timer belongs to one agent terminal. It can repeat the original check for as long as the person asked. Ending voice leaves it running. Noberro confirms a check only after scheduling it and never waits on an agent mid-conversation.
- **Keep the focus on the work.** Noberro reports what happened and what needs a decision. It leaves out its own bookkeeping.
- **The person's voice to the agents.** Text Noberro types into an agent reads as if the person typed it: a direct request in the language of that agent's conversation, carrying only what the agent does not already have, with numbers, names, and paths as the person said them. After sending, Noberro names the agent that got it, so a wrong recipient is heard at once.
- **Agents live where the person can see them.** Every agent Noberro starts gets a tab in the Herdr window, in a space for the project it works on, and the window shows it. When the window cannot be opened, nothing starts and Noberro says why. Agents keep running after Noberro exits.
- **Follow the conversation.** A clear follow-up goes to the agent whose work is under discussion, even if another agent is in front. The window helps explain "this agent". Noberro doesn't wait for it or make the person repeat a name. When the action or recipient is genuinely unclear, ask one short question.
- **Look only on request.** Noberro looks at the screen when asked. Sending the image to an agent needs a separate request to share it.
- **Report what happened.** A delivery is not a promise that work started. If the outcome of an action is unknown, check or ask instead of repeating it. Speaking again interrupts the answer. Changing an instruction already sent means correcting it with the agent that received it.
- **The computer hosts the conversation.** It runs the tools and connects to the providers. Chat can be open on the Mac and iPhone at once. Only one device holds the microphone and speaker at a time. Apple Watch and CarPlay join by voice. Paired devices use mutual TLS. Direct connections work over the local network or a VPN. With Tailcat enabled on the Mac, the same QR code also works over cellular. The iPhone prefers a direct connection and can fall back to Tailcat. Choosing Direct opts out without unpairing.
- **Costs and data in plain view.** The desktop app keeps recent messages on the computer across restarts. Starting over clears that history and the model's context. API keys stay in the system keychain. Audio stays out of logs and history. During voice, Noberro shows duration, estimated cost when known, and how much context the model holds.
- **Platform-agnostic, macOS first.** macOS is the first target, and no part of the design may assume it.

## Boundaries

| Out of scope | Why |
| --- | --- |
| A coding agent of its own | Work on code goes to the agents under hc; Noberro carries requests and news |
| A terminal manager | hc keeps the terminals and the Herdr window shows them; Noberro never exposes hc's command execution, file access, or other machines |
| A screen watcher | It looks at the screen when the person asks, and only then |
| A general-purpose chatbot | Chat is a way to direct agents, ask about the work and act on the answer |
| A phone or watch assistant with its own logic | Paired devices are thin clients of the session on the computer |
| A hosted service | No Noberro account or Noberro relay. The computer talks to providers with the person's own key. Optional Tailcat connections can use public relays. |

## What success looks like

A person can find out which agent needs a decision and send that decision without opening a terminal. Noberro names the recipient so the person can catch a mistake. The next question makes sense on another device, by voice or in writing, without a recap.
