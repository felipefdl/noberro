# crates/noberro-remote

Paired devices: the computer side of `docs/remote-protocol.md`. The Apple side (`apple/NoberroKit`) implements the same file; read it before changing anything here, and change the contract, this crate, and the Swift side together.

## Layout

- `store.rs`: `Store`, the folder `<config>/noberro/remote/`: the CA (`ca.der`, `ca.key`), the listener's certificate (`listener.der`, `listener.key`, `listener.json` with its expiry and CA), `devices.json`, `offers.json` (a SHA-256 of each token, never the token), and `lock`. Read-modify-write steps hold the lock file, so `noberro pair` and the menu bar app work against a running listener. Files are written atomically and private (`cfg(unix)` modes).
- `pki.rs`: the CA and what it signs with `rcgen`: the listener (SAN `noberro`, server authentication, 397 days, reissued at start under 30 days left or under a new CA) and one client certificate per device for the raw P-256 point it sends.
- `offer.rs`: the `noberro://pair?...` URI, the hosts it lists (extra hosts, then, for a listener on every interface, IPv4 addresses and the `.local` name, else the bound address only: an offer names only addresses the listener answers on), and `QrMatrix` (modules for the app, terminal text for the CLI).
- `listener.rs`: TLS 1.3 only, ALPN `h2` only, the chain `[listener, CA]`, client certificates optional in the handshake (`WebPkiClientVerifier` with the CA as the only root) and required per route by fingerprint lookup; hyper HTTP/2 with keep-alive pings; the four routes.
- `talk.rs`: `/v1/talk`: the `Hub` (who holds the conversation), take over, resume within the window, hang up, removal, the end at the computer (after the device reports the audio sent as played), and the mapping of `SessionEvent`s to messages.
- `frame.rs`: the frame codec and the messages both ways; an audio frame is one Opus packet.
- `codec.rs`: the wire audio, Opus through the `opus` crate (libopus built from source by `opusic-sys` with CMake: CMake and a C compiler on every OS, which the CI images have). `Downlink` re-chunks what the session plays into 20 ms packets (24 kHz mono, Voip, voice, 32 kbit/s), pads a stretch's tail with silence, and keeps the padding and the samples a flush dropped before the wire apart, so a device's `played` (wire samples) maps back to the session's samples exactly. `Uplink` decodes the microphone; a packet that does not decode is dropped with a debug line. One encoder and one decoder per talk stream, a resume included.
- `switch.rs`: `AudioSwitch` and `RemoteDevice`. The switch closes an audio device by ending its microphone; the session then opens audio again through the switch's opener (see `noberro_session::audio::AudioOpener`). `RemoteDevice` counts positions in samples the session played into it; `played` reports count from the start of the bound stream; flushed audio and audio played while no stream is bound count as played.
- `conversation.rs`: the `Conversation` seam, implemented for `Session`.
- `tests/support/scripted.rs`: the deterministic conversation behind the seam that the tests and `examples/loopback.rs` run. Extend it rather than adding a second fake.

## Conventions

- The listener drives the session only through `Conversation`, and audio only through `AudioSwitch`; nothing here reaches into the session's actor.
- Recognize a device by the SHA-256 of the certificate it presents, looked up on every request; a stream checks every second that its device is still paired. No certificate checks beyond the standard verifier and that lookup.
- Never log a token, an offer URI, or a key. A failure of this computer reaches the device as a generic 500; the detail goes to the log.
- A stretch's partial last packet goes out padded once no audio has come for 60 ms (`TAIL_WAIT` in `switch.rs`), so an answer's end is never held back. Audio frames go to the device as the session plays them; session events follow on their own path, so the two interleave. Tests wait for both rather than for an order.
- Tests use temporary stores and `127.0.0.1:0`; they never touch the real config folder. `ListenerOptions::resume_window` is shortened only in tests.

## Commands

```sh
just task noberro-remote
cargo run -p noberro-remote --example loopback -- [--bind 127.0.0.1:0] [--dir <path>] [--host <h>]... [--answer-seconds N] [--answer-voice tone|speech]
```
