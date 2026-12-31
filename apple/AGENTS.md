# apple

Noberro runs on iPhone (including iPhone Duo), iPad, and Apple Watch. The apps are thin clients that capture and play audio and show what the session on the computer reports. `NoberroKit` implements the device side of `docs/remote-protocol.md`; `crates/noberro-remote` implements the computer side.

## Layout

- `NoberroKit/`: the Swift package for the apps and widgets. It targets iOS 27 and watchOS 27, plus macOS 27 so `swift test` runs on the Mac. Audio and WatchConnectivity code sits behind `#if os(iOS) || os(watchOS)` or `canImport`. Sources by folder: `Protocol/` (frames, messages, Opus), `Pairing/`, `Network/`, `Audio/`, `Conversation/`, `Settings/` (speaking speed), `Companion/` (watch pairing through the iPhone), `LiveActivity/`. `Sources/COpus/` is vendored libopus; `Sources/COpusControl/` wraps its variadic `opus_*_ctl` calls, which Swift cannot call.
- `App/`: the iOS 27.1 app for iPhone and iPad in all orientations. `Model/AppModel.swift` (`AppModel.shared`, the one instance all windows, the CarPlay scene, and the intents share), `Views/`, `CarPlay/` (`CarPlayPlan` decides as plain values, `CarPlayScreen` only draws), `Intents/`, and `Shared/` (compiled into the app and the `Activity/` extension).
- `Activity/`: the widget extension: the Live Activity and `TalkControl`.
- `CallerProvider/`: the optional read-only contact for iPhone calls. The app and extension share `CallerIdentity/` so iOS matches the call to the card. Only the Settings button requests approval. Never request access to the person's address book.
- `Watch/`: `App/` (`WatchModel`, `TestLaunch`, `Views/`), `Widget/`, `Tests/`, `UITests/`.
- `SharedIntents/`: compiled into the iOS app, its widget extension, and the watch app.
- `AppTests/`, `AppUITests/`, `LoopbackTests/`: hosted in the iOS app; `LoopbackTests/` holds what needs the real keychain and audio session.
- `project.yml`: the XcodeGen spec. Set Info.plist keys, entitlements and build settings here. The Xcode project and target Info.plists are generated and gitignored.
- `Config.xcconfig` includes the gitignored `Local.xcconfig` (`DEVELOPMENT_TEAM` for device builds); simulator builds need no signing. `ci_scripts/ci_post_clone.sh` generates the project and `Local.xcconfig` in Xcode Cloud.

## Conventions

- Deployment targets are iOS 27.1 (the first release with `ArrangementView`) and watchOS 27.0 only: no availability checks, no deprecated APIs. Check version-sensitive APIs in the Xcode SDK headers and `.swiftinterface` files (interruptions are `AVAudioSession.didBecomeInactive` and `.resumptionRecommendation`, the older notification is deprecated in 27).
- A change to a `/v1/talk` message or frame follows the steps in `crates/noberro-remote/AGENTS.md`: the contract and both sides move together, and the protocol version too when an older peer cannot read the change.
- Swift 6 language mode with complete strict concurrency and warnings as errors. App targets default to main actor isolation; the package does not and marks UI-facing types `@MainActor`.
- libopus is vendored by `apple/scripts/vendor-opus.sh <version>` against Xiph's published SHA-256 (version in `Sources/COpus/VERSION`, defines in `Package.swift`, `COPYING` copied into both app bundles). It builds the same on iOS, watchOS, and macOS, so `swift test` proves what a watch runs.
- Keep the `tailcat-rust` Swift package on the same release as the Mac helper. `PairedRoute` retains the tunnel and, on iOS, the shared path monitor for the entire request or stream.
- When updating a package, run `swift package --package-path apple/NoberroKit resolve` and include `apple/NoberroKit/Package.resolved`. Xcode 27 uses that lock for the local package's dependencies. `just apple-check` requires the pin for both SwiftPM and the generated project.
- `.swift-format` (2 spaces, 120 columns) with `swift format lint --strict` is part of `just apple-check`; `swift format -i -r <paths>` fixes most findings. No force unwraps, force `try`, or implicitly unwrapped optionals.
- Keep HTTP on URLSession, including over Tailcat's loopback port. Watch stays direct (TN3135). Direct sessions keep `waitsForConnectivity` off so an address that does not answer fails over to the next. In Automatic, race only pinned `HEAD /v1/pair` probes, never pairing tokens, writes or stream starts. Never replay a request on another route or save the forward's loopback address.
- Trust is the standard evaluator, `SecPolicyCreateSSL(true, "noberro")` with the pairing CA as the only anchor; the only hand-written checks are the fingerprint comparisons the contract names.
- Keychain items are `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` in the data protection keychain; the device key lives in the Secure Enclave when `SecureEnclave.isAvailable`.
- Microphone audio never blocks the audio thread: `BodyWriter` drops the oldest of at most 16 waiting frames behind a 512-byte stream buffer, keeping unsent audio under half a second on a slow link, and never drops a message. A downlink packet that does not decode is skipped and still counted (`skippedAudio`), so `played` reaches what the computer sent.
- One `Conversation` per app owns voice. It talks to the computer it started with for its whole life, resumes included; `start` never changes the selection, and selecting is ignored while voice is live. An end with `.removed` forgets that computer.
- Lay out iPhone, iPhone Duo, and iPad views from size classes and available space, never device idiom, orientation, screen size, or fixed widths.
- Keep the voice stage home on iOS. Put the wave and status in the overlay `ArrangementView`'s secondary region and the talk button, assistant buttons, and live controls in its primary region.
- Show Chat on request as a sheet where the window is compact or a flat window is narrower than 700 points, and as a panel beside the stage in a wider flat window. A half-open display always shows Chat on its leading half and hides the Chat button. Folding, rotating, or resizing never turns the microphone on or off.
- Put the assistant and computer pickers in the iOS title menu. Reserve the title even while the assistant name loads.
- `Chat` follows the selected computer's history independently of voice, without microphone permission. Keep drafts scoped to computer and profile id. A profile change ends voice and resyncs chat from a new snapshot. Never resend an unacknowledged request automatically. Reset confirmation names the profile and belongs to one chat stream.
- Offer the assistant picker only when the computer lists more than one assistant and voice is idle on that device. On Apple Watch, tap the assistant name on Talk; on CarPlay, use the idle screen's **Assistants** list. A choice switches the computer's active assistant. Reload the list on `unknown_profile` without retrying the choice.
- Reserve space for three assistant buttons in profile order on the iOS stage and the watch's Buttons page, even when there are none.
- Keep the watch's vertical pages in order: Talk, Buttons, Conversation. Conversation previews the last answer and opens history.
- Keep the computer and assistant names close together on Talk. Leave at least twice their line gap between the title block and the orb, never less than 8 points. Shrink the orb before reducing that gap.
- Replace the watch pages with a non-scrolling screen during live voice. The Digital Crown controls volume only. Return to Talk when voice ends.
- Show the watch's end notice in a system alert on every watch size.
- Voice-only clients read `GET /v1/route` before offering assistant buttons. `noberro://button/<id>` runs a button on the selected computer. A speed write echoes the profile and provider from its read. On `stale_route`, reload without repeating the write.
- `CompanionLink` is each app's only `WCSessionDelegate`; more WatchConnectivity traffic extends it.
- Refresh App Shortcuts with `updateAppShortcutParameters()` when the paired computers, selection or assistant buttons change. Resolve saved button ids against the selected computer’s current route.
- iOS intents run in the app (`allowedExecutionTargets` `.main`), which owns the conversation. Wait for voice startup before returning from Talk and Run assistant button: iOS can suspend the app when the intent returns. The End and Mute intents return after the Live Activity changed, because the system redraws the activity as they return. Watch intents run in the foreground (`.foreground(.immediate)`), because a watch starts the microphone only there.
- CarPlay's voice-based conversation category: the audio session is active only while a conversation is open, nothing on screen answers what was said, and recording happens only with the voice control template up. The entitlement (`App/Noberro.entitlements`, `com.apple.developer.carplay-voice-based-conversation`) is granted by Apple: request the category at developer.apple.com/contact/carplay, enable the granted capability on the App ID, and regenerate the provisioning profiles before a device build signs. Simulator builds run without the grant.
- The watch stays alive with the wrist down through the `audio` background mode and an active play-and-record session started in the foreground. It cannot start or resume recording from the background. The long-form route sharing policy is playback-only and needs Bluetooth.
- What a screen says or decides is a plain value with unit tests, and views only draw it: `ConversationWording`, `ActivityStep`, `Meter` and the rest of `App/Model/` (tested in `AppTests/`), `CarPlayPlan`, and the watch's `TalkStatus`, `TalkLook`, `Messages`, and `PairingChoice` (tested in `Watch/Tests/`).

## Tests

Install Xcode and XcodeGen. The loopback tests also need CMake and Rust 1.101.0 or newer, and `just apple-loopback` uses `jq`. `just tailcat-test` opts into the live relay smoke test.

- Unit and integration tests use Swift Testing with raw-identifier names; UI tests are XCTest (`XCUIApplication`). Time-dependent code takes a `Clock<Duration>`; tests drive it with `ManualClock` and the fakes in `NoberroKit/Tests/NoberroKitTests/Support/`.
- `NoberroKit/Tests/NoberroKitTests/Loopback/` starts `noberro-remote`'s loopback listener (`target/debug/examples/loopback`, or `NOBERRO_LOOPBACK`) per test and drives the production pairing, transport, codec, and conversation code against it, with keys in `MemoryPairingStore` because `swift test` cannot reach the data protection keychain. Without the built listener they skip; `just apple-test` builds it first.
- App-hosted tests and UI tests that talk to a computer read an offer URI from the environment, passed to `xcodebuild` as `TEST_RUNNER_<name>` (the test reads `<name>`), and skip without it. Offers are single use: every test class that pairs needs its own fresh offer from `loopback` (`pair` on its stdin prints another). Each test file's doc names its variables.
- Debug builds take launch arguments because this Xcode ships DeviceHub instead of Simulator.app, so nothing confirms a `noberro://` link or taps: `-NoberroPairingURI <offer>` and `-NoberroStart talk|button:<id>` on both apps; the watch's `TestLaunch` also reads `-NoberroForget YES` and `-NoberroLuminanceReduced YES`.
- Check iPhone Duo open and folded in Device Hub. `simctl` cannot set those poses.
- The watch simulator needs the microphone allowed for talk tests, or a conversation waits on the permission alert: `xcrun simctl privacy <watch> grant microphone git.felipefdl.noberro.watch`.
- On a watch simulator without input, pass `-NoberroPlaybackOnly YES` for voice UI tests that need playback. Leave it off to exercise microphone startup and recovery.
- CarPlay runs only on a real iPhone connected to the Mac: since iOS 27 the iOS simulators have no CarPlay display. Install a signed build, open DeviceHub (in `Xcode.app/Contents/Applications`), select the iPhone, choose Device > CarPlay Simulator, and open Noberro in that window. Paired with the microphone allowed, it opens straight into the voice control template. The Mac plays the car's audio. The car microphone read pure silence there when tried (iOS 27.3), so check speech input in a car.
- One test class, from `apple/` after `just apple-gen` with a loopback listener running (`cargo run -p noberro-remote --example loopback`); schemes `Noberro` (`NoberroTests`, `NoberroUITests`, `NoberroLoopbackTests`) and `NoberroWatch` (`NoberroWatchTests`, `NoberroWatchUITests`):
  `TEST_RUNNER_NOBERRO_LOOPBACK_URI=<offer> xcodebuild test -project Noberro.xcodeproj -scheme NoberroWatch -destination 'platform=watchOS Simulator,name=<watch>' -derivedDataPath .derived -only-testing:NoberroWatchUITests/TalkFlowUITests`

```sh
just apple-gen                    # generate Noberro.xcodeproj
just apple-test                   # NoberroKit's tests on this Mac, loopback integration included
just apple-build                  # every scheme for the simulators
just apple-check                  # format lint, tests, builds
just apple-loopback "iPhone 17"   # pair and talk with the loopback listener from an iOS simulator
```

## Rules (from actual mistakes)

1. App Transport Security stays off (`NSAllowsArbitraryLoads` in both apps' `project.yml` entries); trust is the pinned pairing CA. An exemption for local addresses only failed system trust on a VPN address before the app's own check ran.
2. A request local network privacy held back is waited for, never reported as an unreachable computer: on a first run iOS fails the first request at once, before the person answers the alert. Pairing retries the held-back addresses while the alert is up, so the offer is not spent.
3. The Live Activity's timer counts from `Conversation.startedAt` (the session's first phase past connecting), never from the activity request, and is drawn over a hidden template of its digits: a timer `Text` takes all the width it is offered and vanished from a narrow island.
