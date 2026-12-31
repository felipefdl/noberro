# crates/noberro-remote

Paired devices: the computer side of `docs/remote-protocol.md`, which the Apple side (`apple/NoberroKit`) implements too. Read the contract before changing anything here.

## Modules

- `store.rs`: `Store`, the folder `<config>/noberro/remote/` (CA, listener certificate, `devices.json`, `offers.json`, `lock`). Read-modify-write steps hold the lock file and every file is read on every use, so `noberro pair` and the menu bar app work against a running listener.
- `pki.rs`: the CA and what it signs with `rcgen`: the listener's certificate (reissued at start under `RENEW_DAYS` left or under a new CA) and one client certificate per device.
- `offer.rs`: the `noberro://pair?...` URI and its hosts, and `QrMatrix`. An offer names only addresses the listener answers on.
- `listener.rs`: TLS 1.3 and ALPN `h2` only, hyper HTTP/2, and the routes of the contract. `talk.rs`: `/v1/talk`, the `Hub` that knows which device holds the conversation, resume, and the mapping of `SessionEvent`s to messages. `frame.rs`: the frame codec. `speed.rs`: the `SpeedSetting` seam behind `/v1/speed`.
- `profiles.rs`: `ProfileChoice` behind `GET /v1/profiles` and `PUT /v1/profile`. Use the computer's own selection path and reply after the route changes. Never select a different id when the requested one is missing.
- `codec.rs`: Opus through the `opus` crate, whose `opusic-sys` builds libopus from source (CMake and a C compiler on every OS). One encoder and one decoder per talk stream, a resume included.
- `switch.rs`: `AudioSwitch`, the session's `AudioOpener`, and `RemoteDevice`. `conversation.rs`: the `Conversation` seam, implemented for `Session`.

## Conventions

- The listener drives the session only through `Conversation`, and its audio only through `AudioSwitch`. Chat streams subscribe independently to the shared transcript. Never attach a chat viewer to the voice `Hub` or end voice when a viewer disconnects.
- Publish only button ids and names in profile order. Same-generation edits refresh both streams without retiring the route. Validate a button id against the current route before taking the audio. A stale id never falls back to another button or to Talk.
- A device is its certificate's SHA-256, looked up among the paired devices on every request; a talk stream checks every second (`PAIRED_CHECK`) that its device is still paired. Trust is the standard verifier plus that lookup, nothing hand-written.
- `offers.json` keeps a SHA-256 of each token, never the token. A failure of this computer reaches the device as a generic 500 with the detail in the log.
- `played` from a device counts wire samples. `Downlink` keeps the silence padding and the samples a flush dropped apart, so it maps back to the session's samples exactly.
- A stretch's partial last packet goes out padded once no audio has come for `TAIL_WAIT` (60 ms), so an answer's end is never held back.
- A new message, field, or frame type changes, in one change: `docs/remote-protocol.md`, `frame.rs` (`DeviceMessage`, `ServerMessage`), the `SessionEvent` mapping in `talk.rs` when the session is its source, and `apple/NoberroKit/Sources/NoberroKit/Protocol/Messages.swift`. Both sides skip an unknown `type` and also a known one they cannot read, so a field mismatch shows only as a message that never arrives: a codec test on each side covers the new shape. A change an older peer cannot read raises `offer::PROTOCOL`, Swift's `remoteProtocolVersion`, and the contract's "Protocol version" together. Proof: `just task noberro-remote`, then `just apple-test` (the loopback integration tests).

## Tests

- `tests/support/`: `scripted.rs`, the deterministic conversation behind `Conversation` (the tests and `examples/loopback.rs` share it; extend it rather than adding a second fake), `profiles.rs` (Coding and Home with separate conversations), `speed.rs` (a speaking speed in memory), `device.rs` (a paired test device over rustls), and `rig.rs` (a listener on `127.0.0.1:0` with a store in a temporary folder). Tests never touch the real config folder.
- Audio frames and session events reach the device on separate paths and interleave; a test waits for both rather than for an order.
- `ListenerOptions::resume_window` is shortened only in tests.

```sh
just task noberro-remote
cargo run -p noberro-remote --example loopback -- --name Studio   # the listener over the scripted conversation; prints an offer URI as JSON
```
