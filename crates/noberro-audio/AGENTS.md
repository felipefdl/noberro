# crates/noberro-audio

Voice audio: echo-cancelled, denoised microphone capture and assistant playback, both 24 kHz 16-bit mono at the API. `AudioIo::start` runs one engine; `devices()` lists devices; `microphone_permission()` reads consent.

## Modules

- `io.rs`: `AudioIo` and the supervisor thread that owns the device streams and rebuilds them on device changes, stream errors, and stalls (sleep and wake).
- `cpal_backend.rs` (the WebRTC engine) and `macos/vpio.rs` (system voice processing) build a route: device streams plus the rings the capture thread reads (`route.rs`).
- `dsp.rs`: the capture thread, per 10 ms frame at 48 kHz: rumble high-pass (`highpass.rs`), WebRTC processing (`processing.rs`: AEC3, suppression, AGC2), the neural suppressor (`neural.rs`, feature `neural-denoise`), then 48 to 24 kHz, the speech gate (`gate.rs`), and 20 ms chunks (`chunker.rs`). The played signal reaches the echo canceller through a drift-steered resampler (`drift.rs`).
- `filter.rs`: `MicrophoneFilter`, the gate and chunking for audio another device already processed (a paired phone's).
- `playout.rs`, `jitter.rs`, `limiter.rs`, `level.rs`: the playback queue, flush, jitter buffer, limiter, and meters. `clip.rs`: `Clip`, a finished clip on an output alone (voice samples in Settings).
- `examples/probe/`: measurements on real hardware; its module doc lists the subcommands.

## Conventions

- `Engine::Auto` is the WebRTC engine on every OS, macOS included: on a USB microphone with USB speakers it cancelled 48-77 dB of echo against 18-29 dB for Apple's voice processing (`Engine::SystemVoiceProcessing`). Change the default only on new `probe echo` numbers.
- Device callbacks are real time: no allocation, no blocking lock (`try_lock` only), no logging. Allocate in constructors that run before a stream starts.
- Numeric casts go through the `convert.rs` helpers or a local `#[expect]` with a reason.
- Audio quality claims come from `probe` runs. After changing the chain, rerun `echo` and `noise` and report the numbers.
- The speech gate reads its speech probability from a separate run of the neural network on the microphone before processing (after the high-pass): on processed audio it took recorded keystrokes for speech in 42% of frames against 4% on the plain microphone. System voice processing exposes only the processed signal, so the gate is weaker there.
- The echo canceller's suppressor runs on WebRTC's defaults. Looser settings kept more of a talker as loud as the echo (median loss 33 to 18 dB in `probe doubletalk`) but let 20 ms blocks of the assistant's own voice through at -44 dBFS, enough for a voice model to take as speech. Rerun `doubletalk` and `echo` before changing it.

## Tests

Unit tests run on synthetic signals and need no device. `probe` plays sound on the chosen output; measure the gate with a real speaker (a laptop's small speakers make keystrokes ring like voice), and pass `--input` and `--output` on a laptop with the lid closed, whose built-in microphone is then silent.

```sh
just task noberro-audio
cargo run -p noberro-audio --example probe -- devices
cargo run -p noberro-audio --example probe -- echo --input "USB Mic" --output "Desk Speakers"
cargo run -p noberro-audio --example probe -- doubletalk --far assistant.wav --near talker.wav --near-output "Second Speaker"
cargo run -p noberro-audio --example probe -- gate --typing keyboard.wav --speech talker.wav --near-output "Desk Speakers"
```
