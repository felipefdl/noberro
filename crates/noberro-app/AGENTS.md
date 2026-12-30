# crates/noberro-app

The `noberro-app` binary: the macOS menu bar app over `noberro-session`. GPUI Kit (`gpui-kit`) with `gpui-fast`, the tray from `tray-icon` (menus are `muda`), shortcuts from `global-hotkey`. No Dock icon. Chat expands the floating panel. Settings and Context have one window each. Only macOS is wired and checked: on Linux the tray needs GTK's main loop, which GPUI does not run.

## Modules

- `main.rs`: adopt the login shell's PATH (`shell_path.rs`), take the single-instance lock (`instance.rs`, `app.lock` beside `config.toml`), start logging and tokio, then load config and secrets before GPUI. Move the released token into the Coding profile's Keychain slot with `ConfigLoad::migrate_token` before saving a migration. Persist a clean install or migration before starting sessions. On load, migration or initial save failure show the reason and quit without fallback defaults.
- `controller/profiles.rs` owns a `Session` and `AudioSwitch` per live profile. `controller/voice.rs` serializes switches, writer handoffs and capture commands. Native callbacks and session events reach the main thread as `controller::UiEvent`s.
- `controller/endpoint.rs` owns the External apps listener and live grants. `app/sharing.rs` owns token actions, the setup command and Settings status.
- `app.rs` owns the main-thread `AppModel`, folds events into `state::AppState`, and keeps the tray, shortcuts and panel in sync. `app/preferences.rs` owns Settings targets, role proposals and their revisions.
- `state.rs`, `icons.rs`, `hud/wave.rs` and the key parser in `settings/shortcut.rs`: keep these pure and unit tested.
- `chat.rs`: use the session's chat snapshots for the transcript and busy state. Keep each profile's draft until its host accepts it, even across collapse or a profile switch. Closing Chat never ends voice and ending voice never closes Chat. Show context and confirmed New conversation belong in Chat options.
- `tray.rs`, `hotkey.rs`, `hud.rs` (the floating panel), `context.rs` (the Context window), `media.rs` (`[app] pause_media`), `platform.rs` (every AppKit, ServiceManagement, and Core Audio call), `demo.rs` (debug builds only).
- `settings/`: `navigation.rs` selects an editor, `fields.rs` tracks text and external edits, and `ui.rs` supplies shared rows. Use `app::preferences::open_settings` with a `SettingsTarget`; use `settings::last_target` for ordinary opens.
- `updater/` (macOS only): self-update from the latest GitHub release, active only in builds made with `NOBERRO_UPDATES=1`. See `docs/release.md` before changing it.
- `bundle/`: `bundle.sh` (what `just app` runs), `release.sh`, `licenses.sh`, `Info.plist`, `Noberro.entitlements`, `icon.swift`.

## Conventions

- Run session, keychain, network, audio and blocking background work on tokio through `Controller` (`spawn`, `spawn_blocking`). `AppModel` owns synchronous settings transactions. The main thread awaits session shutdown only on Quit; native callbacks only send a `UiEvent`.
- A native alert (`platform::confirm`) runs a nested event loop, so ask it from a task outside any model update. Destructive choices (Reset context, Remove a device) ask first.
- Apply ordinary settings through `AppModel::edit` and surface errors beside unsaved input. Merge outside edits by stable id, validate, reserve any new shortcut and save before changing the running app.
- Use `AppModel::edit_credentials` for connector sheets, connector deletion and profile duplication or deletion. Commit the definition, grants and staged header changes together. Keep credentials across renames by connector id. Refresh live tools and invalidate role proposals even for a credential-only change.
- Duplicate a profile with new connector ids and copied header credentials, never a copied bearer token. Delete its credentials and revoke its token in the save transaction. Remove its chat and agent memory files only after a successful save and actor shutdown.
- Selecting an editor never activates a profile. Profile and writer providers are independent. Provider API keys are machine-wide.
- Build the New writer menu from `WRITER_TEMPLATES`. Create an independent writer with no shortcuts, even for Better Prompt. Only initial setup and migration assign its default shortcuts.
- Resolve each session by profile id. Its MCP definitions, Screen toggle and Herdr settings (including `hc`, `herdr-app` and app home) all come from that profile. `SettingsTarget::Herdr(id)` opens the Herdr sheet over Connectors when enabled. Controls save immediately. Done and Escape commit focused text. Match program discovery results to both the edited profile and its `hc` command.
- Save ordinary controls on change. Commit text on Enter (single line), blur, navigation, close and quit. Call `settings::commit_before_quit` outside the model update before shutdown or restart; a conflict can veto it.
- Bind role proposals to the profile id, saved role/tool revision, reference picks and local editor state. Keep picks by profile in Settings only. Drop unavailable picks on discovery. Generate reads the picked tools before writing the role. Keep failures and shortening notices in the reserved status line, never the results. Only Use saves the proposal and connector labels together.
- Each change of active profile advances the route generation. Retire old device streams and reject speed writes for a different profile or provider. With no assistant, keep pairings, Writers and Settings and disable assistant actions.
- Manage up to three buttons on the profile's Buttons tab. Stage name, instruction and shortcut together in the sheet. Only Add button or Save commits them. Cancel and Escape discard them. Dispatch by profile and button id, rechecking both on the voice queue before taking audio. Publish button changes without advancing the route generation. Only Watch agents depends on Herdr. Keep each profile's Watch choice in memory until quit. Demote with `set_foreground(false)` so accepted work and scheduled checks survive. The session prefixes inactive notifications; never speak them or prefix twice.
- Run one External apps listener while any profile enables it. Only `endpoint.bind` is machine-wide (App › General). Resolve the token afresh on every request to an enabled profile, never to the active profile by default. Serialize token provisioning with rotation and deletion. Keep tokens out of Settings state and previews. Copy, Rotate and Add to an app use the edited profile.
- Use `ProfileConfig::external_tools`, `offers_direct` and `offers_ask` for grants and their explanation. Direct tools require that profile's Herdr connector and inherit its launch settings. Either applicable read-only setting excludes Ask.
- Recheck sharing on the voice queue before returning or creating a session for Ask. Run `Session::ask` outside the queue as a silent text turn. An inactive profile stays in the background without changing capture, Watch or the selected conversation.
- Read Watch, mute, phase and usage from session events. Route mute to the current capture owner. Writers use local audio only, refuse a paired microphone and make agent updates notification-only while open.
- Keep a single writer run, draft, editor and undo history across One shot and Discuss. Send the displayed revision on edits. Ignore stale runs and generations. Keep drafts, transcripts and last-used modes out of config.
- Copy once per explicit phase intent, never during handoff or in demos. One shot copies after writing and again on Copy and close or either writer shortcut, even for an unchanged draft. A silent take closes or returns to Written without a copy request. Clear the Copied hint on edits. Escape never copies.
- Both shortcuts of an open writer invoke its current primary action. Only the panel's mode control switches modes.
- Route Start over and Cmd+R through the voice queue with the displayed take number. Recheck paired microphone ownership and ignore pending results from the discarded take.
- Key shortcuts by `ShortcutTarget` (stable id plus mode for Writers). Register buttons and Watch only for the active profile, Watch only with Herdr enabled. Allow a shared key only across different scoped profiles. Check every scope against all global, writer and profile-switch keys. A refused binding or failed save must leave the previous binding registered.
- Build tray sections only when they have rows. The active name opens the profile list. Writer rows use the last mode and its shortcut. Primary click toggles voice only with a profile and no writer open; otherwise show the menu. Keep orb minimization on the panel.
- Layout never shifts as text arrives: the panel has a fixed width and steps between fixed heights; settings rows whose detail changes use `ui::status` (one fixed-height line) and fixed text uses `ui::help`. Numbers in the panel sit in fixed-width slots with tabular digits.
- Tray glyphs are black with coverage in alpha and set as templates. Add one as a `Glyph` variant with its strokes; the tests check every glyph is distinct and inside the margin.
- A pairing code shows only as a QR code; the token and URI are never shown as text.
- Pausing media posts the play/pause key through public APIs and needs the Accessibility permission; the private MediaRemote framework stays out. `MediaControl` is the seam the tests fake.

## Build and run

- `just app` builds `target/release/bundle/Noberro.app`, signed ad hoc with the hardened runtime. Set `NOBERRO_SIGNING_IDENTITY` to an Apple Development identity to keep the microphone permission across rebuilds.
- A native UI change is checked in the running bundle (`just run-app`), not only by builds and tests. `cargo run -p noberro-app` runs unbundled with logs in the terminal, but without the microphone usage text, so audio needs the bundle.
- `NOBERRO_KEY_FILE` supplies the provider key for one run without the keychain (`open --env NOBERRO_KEY_FILE=<path> target/release/bundle/Noberro.app`). Live checks use it.
- Debug builds accept `--demo <scene>` or `NOBERRO_PANEL_DEMO=<scene>` (see `demo.rs`), including `profiles`, `writer-handoff`, `zero-profiles` and `zero-writers`. Use synthetic settings and memory secrets. Keep the sample connectors and program list in `profiles` out of live discovery. Check persistence, microphone handoffs and copy in a normal bundle with disposable data.
- For offline tests use `controller/profiles.rs`'s `Offline`, `Mic` and `Handoff` with `MemorySecrets` and temporary history and agent memory, and `hotkey.rs`'s `Keyboard` for registration failures. Exercise tray gates without native menus. Test External apps with a loopback port assigned by the OS and fake providers. Check that token routing never switches the foreground or opens audio and that the last disabled endpoint closes the socket.
- A second launch exits at once while another Noberro runs (`app.lock`), an installed copy included: quit it before `just run-app` or `cargo run`.
- Outside a terminal, logs go to `~/Library/Logs/noberro/`, one file per launch with `app.log` linked to the current one.
- Unbundled with the endpoint on, Ctrl+C stops the MCP server instead of quitting the app; quit from the menu.

```sh
just task noberro-app
just run-app
```

## Rules (from actual mistakes)

1. The login shell's PATH is set in place (`shell_path::adopt`, through `platform::set_path`) as the first thing `main` does, before any other thread runs. Re-executing the app to carry it changed the process macOS tied the menu bar item to, and the item never appeared.
