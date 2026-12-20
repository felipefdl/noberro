# crates/noberro-audio

Voice audio: echo-cancelled, denoised microphone capture and assistant playback, both 24 kHz 16-bit mono at the API. `AudioIo::start` runs one engine; `devices()` lists devices; `microphone_permission()` reads consent.

`Engine::Auto` is the WebRTC engine on every OS, macOS included: on the owner's desk hardware (USB microphone, USB speakers) it cancelled 48-77 dB of echo against 18-29 dB for Apple's voice processing, which stays selectable as `Engine::SystemVoiceProcessing`. Change the default only on new `probe echo` numbers.

## Layout

- `io.rs`: `AudioIo`, the shared state, and the supervisor thread that owns the device streams and rebuilds them on device changes, stream errors, and stalls (sleep and wake).
- `cpal_backend.rs` (WebRTC engine) and `macos/vpio.rs` (system voice processing) build a route: device streams plus the rings the capture thread reads (`route.rs`).
- `dsp.rs`: the capture thread. WebRTC chain per 10 ms frame at 48 kHz: rumble high-pass (`highpass.rs`), the WebRTC module (`processing.rs`, sonora: AEC3, statistical suppression, AGC2), the neural suppressor (`neural.rs`, feature `neural-denoise`), a gain-only module after it, then 48 to 24 kHz, the speech gate (`gate.rs`), and 20 ms chunks (`chunker.rs`). The played signal feeds the echo canceller through a drift-steered resampler (`drift.rs`).
- `filter.rs`: `MicrophoneFilter`, the speech gate, meters, and 20 ms chunks for microphone audio another device already processed (a paired phone's), with the detector on that audio as with system voice processing; `pcm_level` meters a block.
- `clip.rs`: `Clip`, a finished clip played on an output device alone (no microphone, no processing), for voice samples in Settings.
- `playout.rs` and `jitter.rs`: the playback queue, flush, jitter buffer (with `AudioIo::set_playout_lead` for a source that sends audio as it is generated), resampling to the device rate, limiter (`limiter.rs`), meters (`level.rs`).
- `examples/probe/`: measurements on real hardware (devices, recordings, noise floors, echo return loss, round trip, double talk, and the speech gate in `gate.rs`).

## Conventions

- Device callbacks are real-time: no allocation, no blocking lock (`try_lock` only), no logging. Allocate in constructors that run before a stream starts.
- `unsafe` lives only in `macos/permission.rs` (AVFoundation consent), under its file-level `allow` with a reason. Everything else uses safe bindings (`coreaudio-rs`, `cpal`).
- Numeric casts go through `convert.rs` helpers or a local `#[expect]` with a reason.
- Behavior claims about audio quality come from `probe` runs, not from reasoning: rerun `echo` and `noise` after changing the chain and report the numbers.
- The speech gate's speech probability comes from a separate analysis-only run of the neural network on the microphone before any processing (after the rumble filter). On processed audio (denoised, gain-lifted) the network took recorded keystrokes for speech in 42% of frames against 4% on the plain microphone. With system voice processing only the processed signal exists, so the gate there is weaker. A laptop's small speakers make keystrokes ring like voiced sound; measure the gate with a real speaker.
- The echo canceller's suppressor runs on WebRTC's defaults on purpose. Looser settings measured with `probe doubletalk` kept more of a talker as loud as the echo (median loss 33 to 18 dB), but let echo through live: 20 ms blocks of the assistant's own voice reached -44 dBFS with gain control on, enough for a voice model to take as speech. A talker 10 dB over the echo loses under 1 dB on the defaults. Rerun `doubletalk` and `echo` before changing it.
- The probe plays sound on the chosen output. On a laptop with the lid closed the built-in microphone is silent; pass `--input` and `--output`.

## Commands

```sh
just task noberro-audio
cargo run -p noberro-audio --example probe -- devices
cargo run -p noberro-audio --example probe -- echo --input "USB Mic" --output "Desk Speakers"
cargo run -p noberro-audio --example probe -- doubletalk --far assistant.wav --near talker.wav --near-output "Second Speaker"
cargo run -p noberro-audio --example probe -- gate --typing keyboard.wav --speech talker.wav --near-output "Desk Speakers"
```
