# crates/noberro-app

The `noberro-app` binary: the macOS menu bar app over `noberro-session`. GPUI Kit (`gpui-kit`) with `gpui-fast`, the tray from `tray-icon` (menus are `muda`), shortcuts from `global-hotkey`. No Dock icon. Chat expands the floating panel. Settings and Context have one window each. Only macOS is wired and checked: on Linux the tray needs GTK's main loop, which GPUI does not run.

## Modules

- `main.rs`, in order: the login shell's PATH (`shell_path.rs`), the single-instance lock (`instance.rs`, `app.lock` beside `config.toml`), logging (`logs.rs`), the tokio runtime, config and secrets, then the GPUI app.
- `controller.rs`: `Controller`, the tokio side. Owns the `Session` (its audio through `noberro-remote`'s `AudioSwitch`), serves the MCP endpoint and, while `[remote] enabled`, the paired-device listener, and sends everything to the main thread as `UiEvent`s over one channel.
- `app.rs`: `AppModel`, the main-thread entity: folds events into `state::AppState`, keeps tray, shortcuts, and panel in step, saves and applies config, and polls the config file for outside edits.
- `state.rs`, `icons.rs`, `hud/wave.rs`, `settings/shortcut.rs`: pure and unit tested.
- `chat.rs`: the conversation below the floating panel's voice row. Use the session's chat snapshots for the transcript and busy state, not voice phase or a local copy of the event stream. Keep the draft until the host accepts it, even across a collapse. Closing Chat never ends voice and ending voice never closes Chat.
- `tray.rs`, `hotkey.rs`, `hud.rs` (the floating panel), `context.rs` (the Context window), `media.rs` (`[app] pause_media`), `platform.rs` (every AppKit, ServiceManagement, and Core Audio call), `demo.rs` (debug builds only).
- `settings/`: a sidebar of sections (`mod.rs`) and pages built from the row helpers in `ui.rs`.
- `updater/` (macOS only): self-update from the latest GitHub release, active only in builds made with `NOBERRO_UPDATES=1`. See `docs/release.md` before changing it.
- `bundle/`: `bundle.sh` (what `just app` runs), `release.sh`, `licenses.sh`, `Info.plist`, `Noberro.entitlements`, `icon.swift`.

## Conventions

- Session, keychain, file, network, and audio work runs on tokio through `Controller` (`Controller::spawn`, `spawn_blocking`). The main thread awaits the session only on Quit; native callbacks (tray, menu, shortcut) only send a `UiEvent`.
- A native alert (`platform::confirm`) runs a nested event loop, so ask it from a task outside any model update. Destructive choices (Reset context, Remove a device) ask first.
- Settings changes go through `AppModel::edit` (save and apply). App-only settings live in `Config::app`. Each provider keeps its own `[providers.<id>]` block and keychain key; switching provider changes only `Config::provider` (`app::switch_provider`).
- A Settings text field saves on Enter and on blur (`InputEvent::PressEnter`, `InputEvent::Blur`) through its page's `commit_*` method, and that method is also called from the window-close list in `settings/mod.rs`, or a closing window drops the typed text.
- The app shows what the session reports, never its own guess: Watch, mute, phase, and usage come from `SessionEvent`s folded into `AppState`. Watch is never saved; the app starts with it off.
- Layout never shifts as text arrives: the panel has a fixed width and steps between fixed heights; settings rows whose detail changes use `ui::status` (one fixed-height line) and fixed text uses `ui::help`. Numbers in the panel sit in fixed-width slots with tabular digits.
- Tray glyphs are black with coverage in alpha and set as templates. Add one as a `Glyph` variant with its strokes; the tests check every glyph is distinct and inside the margin.
- A pairing code shows only as a QR code; the token and URI are never shown as text.
- Pausing media posts the play/pause key through public APIs and needs the Accessibility permission; the private MediaRemote framework stays out. `MediaControl` is the seam the tests fake.

## Build and run

- `just app` builds `target/release/bundle/Noberro.app`, signed ad hoc with the hardened runtime. Set `NOBERRO_SIGNING_IDENTITY` to an Apple Development identity to keep the microphone permission across rebuilds.
- A native UI change is checked in the running bundle (`just run-app`), not only by builds and tests. `cargo run -p noberro-app` runs unbundled with logs in the terminal, but without the microphone usage text, so audio needs the bundle.
- `NOBERRO_KEY_FILE` supplies the provider key for one run without the keychain (`open --env NOBERRO_KEY_FILE=<path> target/release/bundle/Noberro.app`). Live checks use it.
- Debug builds play made-up session events with `NOBERRO_PANEL_DEMO=<scene>` (scenes listed in `demo.rs`), so every panel state can be seen without a microphone or a provider: `NOBERRO_PANEL_DEMO=cycle cargo run -p noberro-app`.
- A second launch exits at once while another Noberro runs (`app.lock`), an installed copy included: quit it before `just run-app` or `cargo run`.
- Outside a terminal, logs go to `~/Library/Logs/noberro/`, one file per launch with `app.log` linked to the current one.
- Unbundled with the endpoint on, Ctrl+C stops the MCP server instead of quitting the app; quit from the menu.

```sh
just task noberro-app
just run-app
```

## Rules (from actual mistakes)

1. The login shell's PATH is set in place (`shell_path::adopt`, through `platform::set_path`) as the first thing `main` does, before any other thread runs. Re-executing the app to carry it changed the process macOS tied the menu bar item to, and the item never appeared.
