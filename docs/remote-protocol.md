# Remote protocol

How a paired device (the iPhone app with its CarPlay scene, the Apple Watch app) reaches the conversation on a computer. The computer side is `crates/noberro-remote`; the device side is `apple/NoberroKit`. A device can follow the transcript and send typed messages, or capture and play audio. The computer keeps the conversation, runs the tools, and connects to the providers.

The iPhone, Apple Watch and CarPlay follow the computer's active assistant. Choosing an assistant on any of them switches it on the computer and every paired device. Each stream stays with the profile it joined until the stream ends. Writers are local to the computer and have no paired-device API.

Protocol version: `5`.

Version 5 requires `surface` on every stream. The pairing offer and the stream `hello` must use the same protocol version. A mismatched `hello` gets `ended` with `reason: "error"` and a message naming which app to update, before the stream starts or audio changes hands. Existing certificates stay valid after both apps update.

## Trust

The computer keeps a private certificate authority (CA) that signs two kinds of certificates, all with P-256 keys:

- The listener's certificate: subject alternative name `noberro` (DNS), extended key usage server authentication, valid 397 days, reissued when the listener starts with under 30 days left.
- One certificate per paired device: common name is the device id, extended key usage client authentication.

The listener speaks TLS 1.3 only and offers ALPN `h2` only. A client certificate is optional in the handshake, so one port serves pairing (no certificate yet) and everything else (certificate required).

A device verifies the listener against the CA alone, never the system roots, and always for the name `noberro`, whatever address it dialed. The computer recognizes a device by the SHA-256 of the certificate it presents, looked up among the paired devices on every request. Open streams check pairing every second. Chat also checks after `hello` and before acting on `text` or `reset`.

A device's private key is created on the device and never leaves it (Secure Enclave when the device has one). Keys and certificates on the device are readable after first unlock, this device only, so a locked phone on CarPlay still connects.

## Pairing offer

A pairing offer is a URI, shown as a QR code (`noberro pair`, or the menu bar app's Settings) or handed to a device by one already paired (`POST /v1/pairings`):

```
noberro://pair?v=5&n=Studio&p=3440&h=192.168.1.20&h=studio.local&ca=<fingerprint>&t=<token>
```

| Field | Meaning |
| --- | --- |
| `v` | Protocol version. |
| `n` | The computer's name, for display. |
| `p` | The listener's port. |
| `h` | An address or host name the listener answers on; one or more, in the order to try. |
| `ca` | SHA-256 of the CA certificate (DER), base64url without padding. |
| `t` | One-time pairing token, 32 random bytes, base64url without padding. It expires 5 minutes after it is made and is spent by the first successful pairing. |
| `tc` | Optional, once only. A percent-encoded compact Tailcat invitation to a temporary server for this code. |

The offer carries no long-lived secret. With Tailcat enabled, the Mac's Pair button tries to start a separate server with a fresh identity and preshared key. Its only destination is a loopback listener that accepts `POST /v1/pair` for this offer alone, on virtual port `p`. Spending the token by either route closes enrollment. Replacing or closing the code, losing the server, or turning off Tailcat retires the pending Tailcat offer.

If Tailcat isn't ready or the temporary server can't start, the Mac issues a direct offer and labels the code for local network or VPN use only. As with CLI and companion offers, it omits `tc`. A code doesn't gain a new route when Tailcat comes online.

## HTTP API

Base URL `https://<host>:<port>`. JSON bodies are UTF-8. An error is a 4xx or 5xx status with `{"error":"<readable message>"}`: 400 malformed request, 401 no certificate or an unknown one, 403 a pairing token that is wrong, spent, or expired, 404 a path the computer does not serve, 405 a method the path does not take, 409 a change the computer's settings do not allow, 500 a failure on the computer.

### `HEAD /v1/pair` (no client certificate)

The ordinary listener answers `204` without reading or spending a token. For a code with `tc`, the iPhone checks the direct addresses in parallel against the pinned CA. It sends one pairing request to a trusted direct address, or through `tc` if none is reachable. It never sends the token with a probe or races two pairing requests.

### `POST /v1/pair` (no client certificate)

The device connects accepting only a certificate chain that contains a certificate whose SHA-256 equals the offer's `ca`, with that certificate as the only trust anchor.

Request:

```json
{ "token": "<t>", "name": "Jordan's iPhone", "platform": "ios", "public_key": "<base64>" }
```

`platform` is `ios` or `watchos`. `public_key` is the device's P-256 public key as the 65-byte uncompressed point (`04 || X || Y`), standard base64.

An iPhone using an offer with `tc` also sends `tailcat_public_key`, a separate nonzero 32-byte node public key in standard base64, even when pairing directly. The temporary server requires this field. A direct client can omit it and pair without Tailcat.

Response `200`:

```json
{ "device_id": "<uuid>", "certificate": "<base64 DER>", "ca": "<base64 DER>", "server": "Studio" }
```

The device checks that `ca` hashes to the offer's fingerprint, stores it as its trust anchor, and stores `certificate` with its private key as its identity.

With `tailcat_public_key`, the computer registers the device and its node key together. The response also includes `tailcat_address`, the permanent server invitation, **only inside the pinned TLS connection**. The iPhone saves it with the node private key in its device-only keychain and discards `tc`. The saved addresses and port come from `h` and `p`, never the temporary port.

`400` means an invalid key or a missing key on the temporary server. `403` includes a code that doesn't authorize the requested enrollment. `409` means Tailcat is off, the platform isn't iOS or another device owns the key. `503` means the helper isn't ready.

### `POST /v1/pairings` (client certificate)

Makes a new pairing offer, for a companion device with no camera. Response `200`: `{ "uri": "noberro://pair?..." }`.

### `DELETE /v1/device` (client certificate)

The device unpairs itself. Response `204`. Removing a device here or on the computer revokes its certificate and removes its saved Tailcat access immediately. A running tunnel has a short window to deliver the `204` or the `removed` stream message. It doesn't authorize further requests.

### `PUT /v1/tailcat` (client certificate)

For a phone that paired without Tailcat, the first switch to Automatic or Tailcat uses the existing direct connection. The iPhone generates a separate Tailcat node key for this computer and sends `{ "public_key": "<base64>" }`, the nonzero 32-byte public key in standard base64. The computer admits one key per paired iPhone. A new key replaces that phone's old one. Unpairing removes the key.

Response `200`: `{ "address": "<Tailcat invitation>" }`. This compact address carries a preshared key and a public relay region ID, not a custom relay list. It is a secret. It travels only inside the paired connection, never in the pairing offer. The iPhone keeps it and the node private key in the pairing's device-only keychain record.

`400` means a malformed key, `401` an unknown device, `409` Tailcat is off, the device isn't an iPhone or the key belongs to another device, and `503` the helper isn't ready. An older computer answers `404`. A failed enrollment leaves Direct selected.

### Connection choice

The Mac leaves Tailcat off by default. A phone enrolled during pairing starts in Automatic. Other phones and Apple Watch start in Direct. The iPhone saves the mode per computer, separately from the active chat and voice routes.

- **Automatic** checks the direct addresses with a trusted `HEAD /v1/pair` before opening a stream, including reconnects. If none answers within 1.5 seconds, it can use the paired Tailcat server. HTTP requests can reuse that decision for up to 10 seconds on the same network and live tunnel. A trust failure or HTTP rejection isn't a reason to try another route. A request already sent is never replayed on the other route.
- **Direct** uses only the saved addresses. Switching to Direct works offline and keeps the pairing.
- **Tailcat** uses only the tunnel. The phone opens TCP to the paired port. The computer forwards only that port to the ordinary listener. The pairing CA, client identity, TLS name, ALPN, messages and audio are unchanged.

### `GET /v1/route` (client certificate)

Read the active assistant before offering a call, even on a voice-only device. This request neither opens a stream nor claims audio. Response `200`:

```json
{ "state": "available", "profile": { "id": "coding", "name": "Coding" }, "buttons": [{ "id": "summary", "name": "Summary" }] }
```

`state` is `available`, `no_assistant` (no profiles, `profile: null`) or `unavailable` (a configured profile without a usable session). Both inactive states keep the pairing and return `buttons: []`. The list contains zero to three `{ "id": string, "name": string }` entries in display order. Each id is stable within its profile. Names can change. The computer keeps instructions and keyboard shortcuts local. Show only the buttons in this list. Refresh on selection, return to the foreground and a profile change. The computer checks the current route again at `hello`. A profile's `id` is stable across renames. Its `name` is for display.

### `GET /v1/profiles` (client certificate)

List the computer's assistants in display order. Response `200`:

```json
{ "active": "coding", "profiles": [{ "id": "coding", "name": "Coding" }, { "id": "home", "name": "Home" }] }
```

`active` is the selected profile's id. With no assistants the response is `{ "active": null, "profiles": [] }`. Ids survive renames. Names are for display only. A host serving one assistant (`noberro talk`) lists only that assistant. If the computer answers `404`, hide the picker and keep following the active assistant.

### `PUT /v1/profile` (client certificate)

Send `{ "profile": "home" }` to choose an assistant by id. Response `200` has the same shape as `GET /v1/profiles`, with `active` set to the chosen id. Choosing the active assistant changes nothing.

The computer saves and applies the choice just as it does for a local switch. Voice ends on the previous assistant. Open streams receive `ended` with reason `profile_changed`. Chat reconnects for a new snapshot. Refresh `/v1/route` for the new assistant's buttons.

`400` means a missing or malformed id. `409` with `{ "error": "…", "code": "unknown_profile" }` means the computer does not serve that id. Reload the list and never retry with another id. `500` means the computer could not save the choice.

### `GET /v1/speed` (client certificate)

The active profile's speaking speed for its current voice provider applies to the computer and every device. Response `200`:

```json
{ "profile": "coding", "provider": "xai", "speed": 1.25, "presets": [0.75, 1.0, 1.25, 1.5], "adjustable": true }
```

`speed` is the multiplier in effect for the voice provider in use. `presets` are the speeds to offer, ascending; a device also shows `speed` itself when it is not one of them. `adjustable` is false when the voice provider in use cannot change its speed.

`profile` and `provider` are ids. Retain both with this response. A missing or unavailable assistant returns `409` with `code: "no_assistant"` or `code: "unavailable"`. A computer that answers `404` has no speaking speed for devices.

### `PUT /v1/speed` (client certificate)

Changes the computer's speaking speed, saved in its config file. An open conversation picks it up once it is quiet, as it does a change made at the computer.

Request:

```json
{ "profile": "coding", "provider": "xai", "speed": 1.25 }
```

Copy both ids from the GET. A different profile or provider returns `409` with `code: "stale_route"` and a readable `error`. Read again and let the person choose a speed. Never retry the write on a different profile or provider. The same inactive states as GET also return `409`.

The computer clamps `speed` to its range, 0.70 to 1.50, to the hundredth. Response `200`: the same object as `GET`, with the speed now in effect. `400` when either id or the numeric `speed` is missing or malformed, `409` when the voice provider in use cannot change its speed, `500` when the computer could not save the setting.

### `POST /v1/talk` (client certificate)

One bidirectional HTTP/2 stream per `hello`. The response headers (`200`, `content-type: application/octet-stream`) come at once; the request body carries frames from the device and the response body carries frames to it, both until the stream ends. A device can open separate chat and voice streams at the same time.

## Frames

```
+--------+-------------------+----------------+
| type 1 | length 4 (BE u32) | payload length |
+--------+-------------------+----------------+
```

| Type | Name | Payload |
| --- | --- | --- |
| `0x01` | audio | One Opus packet: 20 ms (480 samples) of mono audio at 24,000 Hz. |
| `0x02` | message | One JSON object with a `type` field. |

A payload is at most 65,536 bytes, including JSON syntax and escapes. An unknown frame type or unreadable message is skipped. Chat streams carry only messages.

Audio is Opus so a conversation fits a slow link, such as a watch that reaches the network through its phone over Bluetooth: about 32 kbit/s for the assistant's voice and 24 kbit/s for the microphone. Each direction is one continuous Opus stream per talk stream; a new stream starts a new encoder and decoder.

### From the device

On a voice stream, audio frames are the microphone, already echo-cancelled by the device, one packet every 20 ms while voice is open. A muted device sends no audio. On a link too slow to carry it, the device drops its oldest unsent microphone audio and never lets it queue for more than half a second.

| `type` | Fields | Meaning |
| --- | --- | --- |
| `hello` | `protocol: 5`, `surface: "iphone" \| "ipad" \| "watch" \| "carplay"`, `start: "chat" \| "talk" \| "button" \| "resume"`, `button: string` for `start: "button"` | The first frame, required. `chat` follows the conversation without taking the audio. `talk` opens voice or takes over an open voice connection. `button` does the same and runs the selected request by id, for example `{"type":"hello","protocol":5,"surface":"watch","start":"button","button":"summary"}`. `resume` continues voice after a dropped stream. |
| `text` | `text: string` | Chat only. A typed message, not blank and at most 8,192 UTF-8 bytes before JSON escaping. |
| `reset` | | Chat only. Start a new conversation on the computer and all devices. Send only after the person confirms. |
| `mute` | `muted: bool` | Mutes or unmutes the microphone. Sent with the device's state once the stream is ready, on a new conversation (unmuted) and on a resume alike, then on every change; the device's state wins over the computer's from before. |
| `played` | `position: u64` | How many samples of this stream's audio frames (480 a frame) the device has played or dropped so far. Sent at least every 100 ms while it changes, and once more when everything received has played. |
| `end` | | Close this chat stream or hang up voice. The computer answers `ended`. Neither action clears history. |
| `audio_setup` | `route: "speaker" \| "bluetooth_hfp" \| "bluetooth_a2dp" \| "wired" \| "carplay" \| "other"`, `hardware_rate: u32`, `output_rate: u32`, `input: "voice_processing" \| "plain" \| "none"` | How the device plays and records: where it plays, the hardware's sample rate and its output's in Hz, and how it takes the microphone. Sent after `ready` and after every route or configuration change. The computer logs it. |

Every `hello` names the device the person is using. The computer refuses a missing or unknown `surface`, including `computer`. The assistant is told which device it is.

- For `talk`, `button` and `resume`, the iOS app sends `carplay` while its CarPlay scene is connected, otherwise `iphone` or `ipad`. For example: `{"type":"hello","protocol":5,"start":"talk","surface":"carplay"}`.
- For `chat`, the iOS app always sends `iphone` or `ipad`, even while CarPlay is connected. Each typed message uses that stream's surface without changing voice.
- The Apple Watch app always sends `watch`.

The surface stays fixed for the life of the stream. A change of audio route does not change it. `audio_setup` is a log diagnostic only.

### To the device

Audio frames are the assistant's voice, played in the order received. The computer may send audio faster than real time, so the device queues it; the device adds only a small fixed cushion against network jitter. The last frame of a stretch of speech is padded with silence to 20 ms.

| `type` | Fields | Meaning |
| --- | --- | --- |
| `ready` | `protocol: 5`, `server: string`, `profile: { id, name }`, `buttons: [{ id, name }]` | Identifies the assistant for this voice or chat stream. A chat snapshot follows on chat streams. |
| `route` | `profile: { id, name }`, `buttons: [{ id, name }]` | Replace the profile name and ordered button list in place on either stream after an addition, rename, reorder or removal. The profile id stays the same. Do not restart voice or discard a draft. |
| `clear` | `profile: { id, name }` | Chat only. Replace the device's transcript with the snapshot that follows. |
| `chat_state` | `busy: bool`, `error?: string` | Chat only. Ends a snapshot and reports later status changes. `busy` means the computer is answering a typed message. An absent `error` clears a previous error. |
| `accepted` | | Chat only. The computer admitted this stream's `text`. The device can clear the submitted draft. |
| `rejected` | `message: string` | Chat only. The computer refused this stream's `text`. Keep the draft and show the reason. |
| `phase` | `phase: "connecting" \| "reconnecting" \| "listening" \| "thinking" \| "speaking"` | What the session is doing. `connecting` and `reconnecting` are about the voice provider, not this stream. |
| `muted` | `muted: bool` | The microphone's state, whoever changed it. Sent after `ready` and on every change. |
| `flush` | | Drop every queued sample now (the person interrupted). The dropped samples count as played. |
| `transcript` | `id: u64`, `role: "user" \| "assistant"`, `text: string`, `final: bool` | A line of the conversation. A later frame with the same `id` replaces the whole line in place. `final` marks its last update. |
| `tool` | `name: string`, `active: bool` | A tool call started or finished; `name` is a label for a person. |
| `notice` | `text: string` | Something worth showing. |
| `ping` | | Sent every 5 s. A device that receives nothing for 15 s treats the stream as dropped. |
| `ended` | `reason`, `message?: string` | The last frame; the stream closes after it. |

`ended.reason`:

| Reason | Meaning |
| --- | --- |
| `ended` | Voice ended by a spoken farewell or at the computer, or the computer stopped the session. |
| `hangup` | The answer to the device's `end`. |
| `replaced` | Another voice stream took the audio. |
| `removed` | The device was unpaired. |
| `profile_changed` | This route retired. Chat reconnects for a new snapshot. Voice ends without resuming or starting another call. |
| `no_assistant` | No profile is configured. Keep the pairing. |
| `unavailable` | The selected assistant has no usable session. Keep the pairing. |
| `button_unavailable` | The route cannot run this button. An unknown or removed id is refused before taking audio or opening voice. Refresh the route rather than retrying another button. |
| `gone` | `resume` found no voice connection to continue. |
| `error` | The session failed or the `hello` was not acceptable; `message` says why. |

## Conversation rules

The computer keeps one conversation per profile across voice connections, chat streams and desktop app restarts. Spoken and typed turns belong to that conversation. Only **New conversation** clears it.

Switching or removing the active profile retires both streams and any voice resume window. A stream never starts sending a different profile's lines or receiving commands for it. Already admitted turns stay with their original profile.

### Chat

- Any number of paired devices can read and send messages. Chat never takes the microphone or speakers, opens a voice connection, or claims a voice resume window.
- After `ready`, the computer sends `clear`, then the last 200 lines at most, oldest first, then `chat_state`. A device waits for `chat_state` before it treats the snapshot as complete or sends a command.
- Apply live `transcript` messages by `id`. Append unknown lines and keep the newest 200. Intermediate text and status updates can coalesce. If the prior window no longer overlaps, the computer sends another snapshot starting with `clear`.
- Send one `text` at a time. The sending stream gets `accepted` or `rejected` before its updates for that turn. Admission does not guarantee a reply: a later failure appears in `chat_state`. A typed reply needs no voice connection or audio.
- Keep drafts by computer and profile id. Confirm a reset by profile name and dismiss an open confirmation when the route changes.
- `reset` clears the shared history. The sender gets a fresh snapshot, even if history was empty. Other observers replace their old lines with a fresh snapshot too. Line ids do not restart on reset.
- Closing or losing a chat stream does not cancel an admitted turn. Reconnect with `hello` and `start: "chat"`, never `resume`. If the connection dropped before an acknowledgment, never replay the draft automatically, even on the same profile. The computer may have accepted it. A new send requires an explicit action.

### Voice

- Only one voice stream holds the audio. A `talk` or accepted `button` replaces the prior holder, which gets `ended` with `replaced`. Chat streams stay connected.
- While a device holds voice, the computer's own microphone and speakers are closed. Releasing voice returns audio to the computer.
- `end` hangs up voice. A drop without `end` leaves voice open for 20 s. A `resume` within that time continues it. The computer discards audio sent meanwhile and closes voice if the window expires.
- An end at the computer closes the voice stream with `ended` after the device reports the audio already sent as played.
