# Noberro

## Vision

**Talk to the assistant you need, wherever you are.**

An assistant can help with coding agents, control the house, sort out mail or answer everyday questions. The person chooses which assistants to keep and what each can do. They can speak or pick up the same conversation in writing. A writer helps them work out what to say without involving an assistant.

Noberro is open source under the MIT license.

This document defines the intended product and its boundaries. It is the product source of truth, not a feature list (the [README](README.md) has that), an implementation spec, or a plan.

## Who it serves and why

The Coding profile serves a person who works at their computer with several coding agents running at once in herdr-core terminals. Each agent finishes, gets stuck, or asks a question on its own schedule, and an agent that waits on the person may wait unnoticed. Keeping up means switching between terminals, reading long output, and typing replies, which pulls the person away from the work in front of them.

At the desk, the person says, "Ask the billing agent to fix the failed test." On the train, they type, "What did it find?" In the car, they say, "Tell it to open a PR." They never have to name the project again just because they switched devices. The person decides; Noberro carries the request and brings back the news.

## Product principles

- **One conversation per profile.** Voice and chat share history, decisions and work in progress within a profile. Switching profiles ends voice on the old one. Returning to a profile resumes its own conversation. Only the person can reset it. After 12 hours of quiet the model leaves earlier exchanges behind, but chat still shows them.
- **A profile is a whole assistant.** Coding, Home, General and Personal are starting points. Each profile has its own role, preferences, provider, voice, models, connectors and permissions for other apps. Herdr and Screen are built in. Each assistant keeps its own Herdr settings and MCP connections. Duplicating one copies the connections and their credentials, without sharing future edits. The person can keep the built-in role, write one or review a proposal based on the available tools. Editing a profile does not switch conversations.
- **Confirmation is a request, not a guarantee.** The person can ask the model to confirm risky actions, confirm every change or add no extra confirmation. To rule out an action, leave out the connector or tool that can perform it.
- **Keep only what you use.** A person can have assistants without writers, writers without assistants, both or neither. With no assistant, paired devices stay paired and say so. Nothing else takes over the conversation or starts watching agents.
- **One writer, two ways to write.** Dictate in One shot or talk through revisions in Discuss. Switching keeps the same draft and undo history. A writer has its own instruction, provider and models. It runs on the computer, outside the assistant's conversation, tools and paired devices. Finishing copies the result to the clipboard. Switching modes never copies it or submits the same request twice.
- **Choose what other apps can do.** A client connects to the assistant that issued its token, even while another assistant is active. Ask sends a silent message to that conversation. The person can offer direct tools from the same assistant's Herdr connector instead, or offer both. Read-only access rules out Ask without adding any tools. Revoking access to one assistant leaves the others alone. A failed request is never permission to repeat the work another way.
- **Do what the person asked.** Match the requested action and target. Ask only for a missing detail or required confirmation. If the requested action is unavailable, say so instead of substituting another one. Acknowledge a confirmed action once, in a few words. Leave out unsolicited advice, offers and follow-up questions.
- **Reply the way the person asked.** Spoken requests get short spoken answers that also appear in chat. Give useful results in everyday terms. Leave out technical details and machine identifiers in speech unless asked. Typed requests get written answers without opening a microphone or playing audio. Preserve exact names, paths and commands in writing.
- **Personal preferences add to the rules.** The person chooses tone, detail and names for each profile. Those choices never grant a permission, enable a tool or replace the rules of a spoken or written reply.
- **Voice is under the person's control.** A goodbye, shortcut or click ends voice, not the conversation. A pause or "hold on" does neither. Only the person mutes the microphone. Until they do, Noberro takes what it hears as meant for it, with no wake word and no filter for other people. Prompt, reliable answers come first. Where connection time costs money, the voice connection rests through silence.
- **Only the active profile watches agents.** With Herdr enabled, it follows the agents it gave work to and any agent the person asks it to follow. It tells the person when one of them answers, needs a decision or fails, and each announcement says only what is new. Watch agents does the same for all agents. Switching pauses that choice until the person returns. Quitting forgets it. Announcements wait for a pause in voice. Outside voice, a notification and chat summary are the default. Speaking automatically is a choice.
- **Save frequent requests as buttons.** Each profile has room for three. The person chooses the names, instructions and optional Mac shortcuts. A button starts a spoken reply in the same conversation on the Mac or a paired device. The person can interrupt, ask a follow-up or return to the earlier discussion. Coding starts with an editable **Catch me up** button. Buttons work with or without Herdr.
- **Know the work under discussion.** When an agent the person is working with responds, Noberro explains the answer in the context of the request. Voice and chat share the answer for follow-up questions. For a decision, Noberro explains the options and recommends one when the evidence supports it. Other announcements stay brief. A report never gives permission to act.
- **Check later when asked.** A scheduled check belongs to one profile and one agent terminal. It can repeat for as long as the person asks. Ending voice or switching assistants leaves it running. An inactive assistant can finish a request it accepted and deliver scheduled checks. Its notifications name the assistant and never open the microphone. Noberro confirms a check only after scheduling it.
- **Keep the focus on the work.** Noberro reports what happened and what needs a decision. It leaves out its own bookkeeping.
- **The person's voice to the agents.** Text Noberro types into an agent reads as if the person typed it: a direct request in the language of that agent's conversation, carrying only what the agent does not already have, with numbers, names, and paths as the person said them. After sending, Noberro names the agent that got it, so a wrong recipient is heard at once.
- **Agents live where the person can see them.** Every agent Noberro starts gets a tab in the Herdr window, in a space for the project it works on, and the window shows it. When the window cannot be opened, nothing starts and Noberro says why. Agents keep running after Noberro exits.
- **Follow the conversation.** A clear follow-up goes to the agent whose work is under discussion, even if another agent is in front. The window helps explain "this agent". Noberro doesn't wait for it or make the person repeat a name. When the action or recipient is genuinely unclear, ask one short question.
- **Look only on request.** Screen is off by default for every assistant. When enabled, Noberro looks at the screen only when asked. Sending the image to an agent needs a separate request to share it.
- **Report what happened.** A delivery is not a promise that work started. If the outcome of an action is unknown, check or ask instead of repeating it. Speaking again interrupts the answer. Changing an instruction already sent means correcting it with the agent that received it.
- **The computer hosts the conversations.** It runs the tools and connects to the providers. Chat can be open on Mac, iPhone, and iPad at once. Only one device holds the microphone and speaker at a time. Apple Watch and CarPlay join by voice. The assistant knows which device the person is using. Paired devices talk to the active profile over mutual TLS. Choosing an assistant on any paired device makes it active on the computer and every other device. Direct connections work over the local network or a VPN. With Tailcat enabled on the Mac, the same QR code also works over cellular. Both iPhone and iPad prefer a direct connection and can fall back to Tailcat. Choosing Direct opts out without unpairing.
- **Costs and data in plain view.** The desktop app keeps recent messages from each profile on the computer across restarts. Starting over clears only the active profile's history and model context. Writer sessions are never saved. API keys, connector header values and external app tokens stay in the system keychain. Audio stays out of logs and history. During shared voice, Noberro shows duration, estimated cost when known, and how much context the model holds.
- **Platform-agnostic, macOS first.** macOS is the first target, and no part of the design may assume it.

## Boundaries

| Out of scope | Why |
| --- | --- |
| A coding agent of its own | Work on code goes to the agents under hc; Noberro carries requests and news |
| A terminal manager | hc keeps the terminals and the Herdr window shows them; Noberro never exposes hc's command execution, file access, or other machines |
| A screen watcher | It looks at the screen when the person asks, and only then |
| A phone, tablet, or watch assistant with its own logic | Paired devices are thin clients of the session on the computer |
| A hosted service | No Noberro account or Noberro relay. The computer talks to providers with the person's own key. Optional Tailcat connections can use public relays. |

## What success looks like

A person can find out which agent needs a decision and send that decision without opening a terminal. Noberro names the recipient so the person can catch a mistake. The next question makes sense on another device, by voice or in writing, without a recap.
