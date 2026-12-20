# Apple apps

The iPhone app (with its CarPlay scene and Live Activity) and the Apple Watch app: thin clients that capture and play audio and show what the session on the computer reports. The wire contract is `docs/remote-protocol.md`; `NoberroKit` implements the device side of it. Never change the contract from here: the computer side (`crates/noberro-remote`) implements the same file.

## Layout

- `NoberroKit/`: the Swift package every target links. Platforms iOS 27, watchOS 27, and macOS 27 (so `swift test` runs on the host; audio and WatchConnectivity code is behind `#if os(iOS) || os(watchOS)` / `canImport`).
  - `Protocol/`: frame codec (`Frame`, `FrameDecoder`), JSON messages (`DeviceMessage`, `ServerMessage`), the Opus codec (`OpusEncoder`, `OpusDecoder`), base64url.
  - `Pairing/`: `PairingOffer` (the `noberro://pair` URI), `PairedLink` (one paired computer, its id the CA's SHA-256 as hex), `ComputerList` (the paired computers and the selected one as both apps show them, with the switcher's entries; a plain value), `PairingStore` (internal: where each computer's pairing and key and the selection live, and the rules they share: ordering, selection fallback, forgetting), `DeviceKeychain` (its keychain implementation: one generic password per computer keyed by its id, the selection in a sibling service), `PairingService` (`/v1/pair`, `/v1/pairings`, `/v1/device`).
  - `Network/`: TLS trust (`Trust.swift`), `TalkTransport` and `TalkChannel`, `URLSessionTalkTransport`, `TalkStream` (the bidirectional HTTP/2 stream, which decodes the computer's audio with a decoder of its own), `BodyWriter` (the request body: encodes the microphone with an encoder of its own and bounds what waits).
  - `Sources/COpus/`: libopus, vendored (see Dependencies). `Sources/COpusControl/`: the variadic `opus_*_ctl` calls as plain C functions, which Swift cannot call otherwise.
  - `Audio/`: `PlaybackQueue` (jitter cushion, 2 ms fades where an underrun stops and restarts playback, played accounting with undecodable packets counted in place; pure and tested), `BoostLimiter` (the boost's gain with a limiter after the queue: a peak follower sets the gain that keeps the voice under 0.8, the gain eases down in 1 ms and up in 100 ms, and a soft knee bends what still overshoots toward full scale; off and settled it leaves the samples untouched; pure and tested), `ConversationAudio`, `VoiceAudio` and `MicrophoneCapture` (AVAudioEngine with voice processing), `AudioSetup` (route, rates, and input mode, reported to the computer as `audio_setup`).
  - `Conversation/`: the `Conversation` model and its state types.
  - `Settings/`: `SpeedService` and `SpeakingSpeed`, a paired computer's speaking speed (`GET`/`PUT /v1/speed`), with `SpeedError` telling an older computer (404) and a voice that cannot change speed (409) apart from a failed request. `SpeedSetting` is the Speaking speed row both apps show, through a `SpeedClient` (`SpeedService` is one): loading the selected computer's speed and dropping an answer for one no longer selected, saving a pick, and the row's wording in every state (`Row`), why it is unavailable, and why a save failed.
  - `Companion/`: `CompanionLink`, WatchConnectivity pairing for the watch; `CompanionMessage` (the requests and replies, and the iPhone's answer as a plain function, tested on the Mac); `CompanionComputer` (a computer as the iPhone names it to the watch).
  - `LiveActivity/`: `ConversationActivityAttributes` (iOS), shared by the app and the extension.
- `App/`: the iOS app target (`git.felipefdl.noberro`, display name Noberro).
  - `Model/`: `AppModel.shared`, the one instance the SwiftUI scene, the CarPlay scene, and the intents share: the paired computers and the selected one (`ComputerList`, read again from the keychain after every change; selecting is ignored while a conversation is live), the one `Conversation`, the selected computer's speaking speed (the kit's `SpeedSetting`), pairing in progress (pairing adds a computer and selects it, also while already paired), and the `CompanionLink` activated at launch. Settings act on the selected computer; once one is removed the next is selected, or pairing shows when none is left. It refreshes the App Shortcuts' computers (`updateAppShortcutParameters()`) at launch and whenever the list changes. It follows the conversation with `Observations` to keep the Live Activity (`ConversationActivities`) in step and to forget the conversation's computer on `.removed`. `ConversationActivities` ends every activity at launch (an orphan of a killed run), on any end, and on `willTerminate`, and gives each content a stale date three minutes out that the live app keeps pushing; `ActivityStep` is its decision (end, request, update, nothing) as a plain value. The End and Mute intents await the activity's change before they return, because the system redraws the activity as they return. `ConversationWording`, `PairingMessage`, `Meter`, `HostList`, and `ActivityStep` hold the logic, unit tested in `AppTests/`.
  - `Views/`: `RootView` shows `PairingView` (VisionKit scanner, camera permission, pairing progress and errors; pairing another computer adds a way back to the selected one) until paired or while pairing another, then `TalkView` (`ComputerSwitcher` as the header: the selected computer's name and a menu of the paired computers and Pair another computer, which does not open while a conversation is live; the mark's tile as the talk control and voice meter, phase, caption, Mute and End or Catch me up in one reserved row) and `SettingsSheet` (the selected computer's name and Speaking speed, read each time Settings opens and saved as soon as one is picked from its menu, with the footer showing why a save failed in two reserved lines; its addresses; Unpair). Layout never shifts between states: the header keeps one line for the name, the caption reserves three lines, and the control row keeps its size.
  - `CarPlay/`: the `CPTemplateApplicationScene` delegate. Voice first: connecting starts a conversation when a computer is paired and the microphone is allowed; a modal `CPVoiceControlTemplate` (states connecting, listening, muted, thinking, speaking; Mute or Unmute and End action buttons) is up while a conversation is open, over a `CPListTemplate` root (Talk, Catch me up, and why the last conversation ended; with two or more computers, a second section lists them with the selected one marked, and choosing one selects it) to start again. It shows status only, never what was said, and never asks for the iPhone. `CarPlayPlan` is that mapping as plain values (unit tested); `CarPlayScreen` only draws it.
  - `Intents/`: the App Shortcuts (Siri, Spotlight, Action button): Talk and Catch me up with the computer last used, the same two once per paired computer (phrases and a parameter presentation over the Computer parameter), and End. `Shared/` is compiled into the app and the extension: the intents (`StartConversationIntent` and `CatchUpIntent` are `AudioRecordingIntent` and `LiveActivityIntent`, so they start the microphone and the Live Activity from the background, and take an optional `ComputerEntity`: none means the one last used, a named one is selected, and one no longer paired or another than the live conversation's fails with an error that names it; `EndConversationIntent` and `SetMutedIntent` back the activity's buttons), all pinned to the app with `allowedExecutionTargets: .main` and reaching the model through `IntentHost`; the palette and the waveform mark.
  - `AppIcon.icon`: the Icon Composer icon, the Mac icon's bars (`crates/noberro-app/bundle/icon.swift`) on the iOS grid over the same green gradient.
  - Debug builds read `-NoberroPairingURI <offer>` (pairs at launch when unpaired) and `-NoberroStart talk|brief`, because simulators here have no Simulator app to confirm a `noberro://` link or tap.
- `Activity/`: the widget extension (`git.felipefdl.noberro.activity`): the conversation's Live Activity and `TalkControl`, the Control Center and Lock Screen control. The activity is laid out like the system's call activity: the waveform mark without its tile, the computer and the phase leading, the time, and round 44-point Mute and End controls trailing, drawn by the activity so they render the same on the Lock Screen and in the Dynamic Island. Mute is a `Toggle(isOn:intent:)` with `SetMutedIntent` as a `SetValueIntent`, so the system flips it at the tap; it fills when on. They run `Shared/` intents in the app. A stale activity (the app was killed) shows Ended with only a Dismiss button. The small family (a watch's Smart Stack, CarPlay's Dashboard) shows status only, since CarPlay turns buttons off.
- `AppTests/` (`NoberroTests`): unit tests hosted in the app. `AppUITests/` (`NoberroUITests`): `NoberroUITests` unpairs every computer a run left, pairs through a `noberro://pair` link, finds the computer in the header (`computer`), catches up, mutes, unmutes and ends from the Live Activity, unpairs, and shows the used-code error; `LiveActivityUITests` ends from the Lock Screen and from the island while still listening, mutes from the activity (printing how long it takes to show), ends an orphan of a killed app, sees a launch remove one, and, with `TEST_RUNNER_NOBERRO_UI_STALE=1` (it waits over three minutes), sees an orphan turn stale and Dismiss remove it; `ControlUITests` adds the Talk control in Control Center and starts a conversation with the app in the background; `MultiComputerUITests` pairs Studio, pairs Office from the switcher, switches back, talks with Studio (ended by Studio's listener when `TEST_RUNNER_NOBERRO_UI_STUDIO_CONTROL` names its stdin FIFO), checks the header stays put and shut while live, keeps the selection across a relaunch, finds each computer's shortcut in Spotlight, and unpairs both, given unused offers from two listeners (`loopback --name Studio` and `--name Office`, each with its own `--dir`) in `TEST_RUNNER_NOBERRO_UI_STUDIO_URI` and `TEST_RUNNER_NOBERRO_UI_OFFICE_URI` (skipped otherwise). `SpeedUITests` finds the computer's speaking speed in Settings with the rows around it in place, saves another and finds it again after reopening Settings and after a relaunch, checks that the row follows the selected computer, and puts Studio back to 1x, given unused offers from a Studio and an Office listener in `TEST_RUNNER_NOBERRO_UI_SPEED_STUDIO_URI` and `TEST_RUNNER_NOBERRO_UI_SPEED_OFFICE_URI` (skipped otherwise). The others need the loopback listener: pass a fresh offer as `TEST_RUNNER_NOBERRO_UI_LOOPBACK_URI` (offers are single use, so not the one `LoopbackTests` consume; `NoberroUITests` needs one of its own because it unpairs) and optionally `TEST_RUNNER_NOBERRO_UI_SCREENSHOTS=<folder>`; without the URI they are skipped.
- CarPlay entitlement: `App/Noberro.entitlements` holds `com.apple.developer.carplay-voice-based-conversation` (iOS 26.4 and later). Apple manages it: request the voice-based conversation category at developer.apple.com/contact/carplay, then enable the granted capability on the App ID and regenerate the provisioning profiles before device builds sign. Simulator builds run without the grant. The category's rules: the audio session is active only while a conversation is open (the kit's `VoiceAudio` deactivates it on stop), no text or imagery in answer to what was said, and recording only with the voice control template up.
- Simulators: this Xcode ships `DeviceHub.app` (in `Xcode.app/Contents/Applications`) instead of Simulator.app; it hosts the CarPlay display (DeviceKit's `CarPlaySimulator` plugin), which has no command-line route. To see Noberro in CarPlay: open DeviceHub, select the iPhone simulator, attach the CarPlay external display from its window, and open Noberro on the CarPlay home screen. Paired with the microphone allowed, it opens straight into the voice control template (Connecting, then Listening; Speaking with a catch-up) with Mute and End; End returns to the list with Talk and Catch me up; unpaired, the empty list says "Not paired".
- `Watch/`: the watchOS app (`git.felipefdl.noberro.watch`), companion of the iOS app that also runs on its own.
  - `App/`: the app target. `WatchModel` owns the paired computers and the selected one (the kit's `ComputerList`, read again from the keychain after every change; selecting is ignored while a conversation is live), pairing through the iPhone, and the one `Conversation`; it refreshes the App Shortcuts' computers (`updateAppShortcutParameters()`) at launch and whenever the list changes. `PairingClient` wraps the kit's pairing steps so the model is testable. Pairing asks the iPhone which computers it has and offers the ones the watch lacks (`PairingChoice`, a plain value: one is paired at once, several are listed in `ComputerChoiceView`, none says so). `RootView` shows `PairView` until a computer is paired, then `TalkView`; `SettingsView` lists the computers with the selected one marked (picking one returns to the talk screen), Pair another computer (`PairView` again), and Unpair for the selected one. Settings also has the selected computer's Speaking speed, the computer's own setting for every device (read when Settings opens through the kit's `SpeedSetting`, which the iPhone app shares, shown in a slot of fixed size; `SpeedChoiceView` saves a pick and says why a save failed), and this watch's Boost (Off, Louder, Loudest; `BoostSetting` keeps it in the watch's defaults, the same for every computer, and the model sets it on the `VoiceAudio` its `Conversation` plays through). A `.removed` end forgets that conversation's computer; with others left the talk screen stays with the next one selected. `Messages` and `TalkStatus` hold what the screens say; `Intents/` has the intents (Talk and Catch up, with an optional Computer) and the App Shortcuts (each also once per paired computer), which run in the app in front (`supportedModes: .foreground(.immediate)`) because the microphone only starts there. While a conversation is open, `TalkView` shows the system volume control (`VolumeControl`, a `WKInterfaceVolumeControl` focused so the Digital Crown sets the volume of the route in use) beside the orb, in room the orb row always keeps so nothing moves. `TestLaunch` (debug builds only) reads `-NoberroForget YES` (forgets every computer), `-NoberroPairingURI "<offer> <offer>"` (pairs each, the last one selected, only when the watch has no computer), `-NoberroStart talk|brief`, and `-NoberroLuminanceReduced YES` so simulators reach every screen without a phone.
  - `Widget/`: the `NoberroWatchWidget` extension (`git.felipefdl.noberro.watch.widget`), a complication and Smart Stack widget that opens `noberro://talk`; the app starts a conversation on that link.
  - `Tests/`: `NoberroWatchTests`, unit tests hosted in the watch app. `UITests/`: `NoberroWatchUITests`. `TalkFlowUITests` pairs, talks, mutes, catches up, and unpairs against the loopback listener (skipped unless `NOBERRO_LOOPBACK_URI` holds a fresh offer; pass `TEST_RUNNER_NOBERRO_LOOPBACK_URI`). `MultiComputerUITests` pairs two listeners started with `--name Studio` and `--name Office`, switches in Settings, talks with the one picked, finds the rows disabled while live, keeps the selection across a relaunch, and unpairs one then the other (skipped unless `TEST_RUNNER_NOBERRO_UI_STUDIO_URI` and `TEST_RUNNER_NOBERRO_UI_OFFICE_URI` hold unused offers; `TEST_RUNNER_NOBERRO_UI_SCREENSHOTS` names a folder for its screenshots). `SettingsUITests` reads the loopback listener's speaking speed, saves another and finds it again after reopening Settings and after a relaunch, and keeps the boost across a relaunch (skipped unless `TEST_RUNNER_NOBERRO_UI_SETTINGS_URI` holds an unused offer; it launches with `-NoberroBoost off` to start from off). `CompanionPairingUITests` pairs through the paired iPhone simulator, picking the first computer when the iPhone has several (skipped unless `TEST_RUNNER_NOBERRO_COMPANION=1`; the iPhone runs the Noberro app, paired with a listening computer, for example with its own debug `-NoberroPairingURI`). WatchConnectivity works between a paired watch and iPhone simulator. The watch simulator needs the microphone allowed for the talk tests (`xcrun simctl privacy <watch> grant microphone git.felipefdl.noberro.watch`), or a conversation waits on the permission alert.
  - Staying alive with the wrist down: the `audio` background mode plus the kit's active play-and-record session, started while the app is in front. watchOS keeps such a session, and the app, running in the background and shows the app again on wrist raise; it cannot start or resume recording from the background, so an interruption that ends while the app is in the background needs the person to come back to it. Do not use the long-form audio route sharing policy: it is for playback only and needs a Bluetooth route.
- `NoberroKit/Tests/NoberroKitTests/Loopback/`: integration tests that start `noberro-remote`'s loopback listener (`target/debug/examples/loopback`, or `NOBERRO_LOOPBACK`) as a child process per test (each its own computer with its own CA; a test may start two) and drive the production pairing, transport, codec, and conversation code against it, with software keys in memory (`MemoryPairingStore`) because `swift test` cannot reach the data protection keychain. `SlowLinkTests` puts `ThrottledLink` (a TCP relay with one 64 kbit/s budget for both directions) between the device and the listener and plays a 10 s answer in real time while the microphone runs. When the listener is not built they are skipped with a message saying how to build it; `just apple-test` builds it first.
- `LoopbackTests/`: tests hosted in the iOS app, which need its keychain and audio session and so cannot live in the package. `KeychainPairingsTests` stores two computers in the real data protection keychain under a test service and checks listing, selection, hosts, and forgetting (always runs). `LoopbackTests` pairs and talks with `noberro-remote`'s loopback listener through the real keychain and Secure Enclave key (`just apple-loopback`; skipped unless `NOBERRO_LOOPBACK_URI` is set). `AudioSmokeTests` starts `VoiceAudio` and plays a tone (skipped unless `NOBERRO_AUDIO_SMOKE` is set; pass it as `TEST_RUNNER_NOBERRO_AUDIO_SMOKE=1` to `xcodebuild test -scheme Noberro`).
- `project.yml`: the XcodeGen spec. The `.xcodeproj` and the targets' `Info.plist` files are generated and gitignored; Info.plist keys, entitlements, and build settings change in `project.yml`.
- `SharedIntents/`: compiled into the iPhone app, its Live Activity extension, and the watch app: `ComputerEntity` and `ComputerQuery` (the paired computers, read from the app's own keychain), `IntentStart` (which computer a start intent talks with, as a plain value) and `ConversationIntentError` (worded for each device).
- `Config.xcconfig` includes the gitignored `Local.xcconfig`, which holds `DEVELOPMENT_TEAM` for device builds. Simulator builds need no signing.

## Conventions

- Deployment targets iOS 27.0 and watchOS 27.0 only: no availability checks, no deprecated APIs. Check version-sensitive APIs in the Xcode SDK headers and `.swiftinterface` files, not from memory. Examples: interruptions are `AVAudioSession.didBecomeInactive` and `.resumptionRecommendation` messages (the interruption notification is deprecated in 27), taps use `installAudioTap(onBus:bufferSize:format:tapProvider:)`, connections use `connectNode(_:to:format:)`.
- Swift 6 language mode, complete strict concurrency, warnings as errors in the package (`treatAllWarnings(as: .error)`) and the project. App targets use main actor default isolation; the package does not, and marks UI-facing types `@MainActor` explicitly.
- One dependency: libopus, the reference Opus codec (BSD-3-Clause, `Sources/COpus/COPYING`, which `project.yml` copies into the iPhone and Apple Watch app bundles as a resource), vendored as C sources of the `COpus` target by `apple/scripts/vendor-opus.sh <version>`, which checks the release against Xiph's published SHA-256 (version in `Sources/COpus/VERSION`). It is libopus itself, built the same way on iOS, watchOS, and macOS, so `swift test` proves what a watch runs. Not a Swift wrapper package: none is maintained that ships a current libopus (1.5 or later) and builds for watchOS (`alta/swift-opus` pins a 2023 snapshot). Not AudioToolbox's Opus converter: its availability on a watch cannot be proven. The build is floating point with configure's defaults (hardening on), without the DNN features (deep PLC, DRED, OSCE) and without SIMD sources; the defines are in `Package.swift`. No other third-party code.
- No force unwraps, force `try`, or implicitly unwrapped optionals. `swift format lint --strict` with `.swift-format` (2 spaces, 120 columns) is part of `apple-check`; `swift format -i -r <paths>` fixes most findings.
- Audio on the wire is Opus (protocol 2): one packet per 20 ms of 24 kHz mono each way, a new encoder and decoder per talk stream (a resume included). The microphone is voice at 24 kbit/s. `BodyWriter` keeps at most 16 frames (0.32 s) of microphone audio waiting, dropping the oldest, behind a 512-byte stream buffer (about 0.15 s more), so unsent microphone audio stays under half a second on a slow link; messages are never dropped, and nothing blocks the audio thread. A downlink packet that does not decode is skipped and still counted (`TalkEvent.skippedAudio`), so `played` reaches what the computer sent.
- Transport is URLSession only, the same code on iOS and watchOS (watchOS guarantees only URLSession-level networking, TN3135). No Network.framework transport, no WebSocket. The one Network.framework use is `NWPathMonitor` in `LocalNetworkAccess` (iOS), which tells a request local network privacy held back from a device with no network. Sessions keep `waitsForConnectivity` off so an address that does not answer fails over to the next within the request timeout; pairing instead retries the addresses the privilege held back while the person answers the system's alert (up to 30 s, 5 s after the app is active again), and a talk stream ends with `.localNetworkDenied` at once. watchOS has no local network privacy (TN3179), and a VPN address is never held back.
- Trust uses the standard evaluator: `SecPolicyCreateSSL(true, "noberro")` with one anchor (`SecTrustSetAnchorCertificatesOnly`). The only hand-written check is the fingerprint comparisons the contract names.
- Keychain items are `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` in the data protection keychain. The private key is in the Secure Enclave when `SecureEnclave.isAvailable`, else a keychain key.
- The kit's `CompanionLink` is the app's only `WCSessionDelegate`. If an app needs more WatchConnectivity traffic, extend `CompanionLink` instead of adding a second delegate.
- Tests use Swift Testing with raw-identifier names. Time-dependent logic takes a `Clock<Duration>`; tests drive it with `ManualClock` and the fakes in `Tests/NoberroKitTests/Support/`.
- Names in code, tests, and examples are made up (Jordan Park, Jordan's iPhone, Studio, studio.local).

## Commands

```sh
just apple-gen         # generate Noberro.xcodeproj (XcodeGen)
just apple-test        # build the loopback listener, then NoberroKit's unit and integration tests on this Mac
just apple-build       # every scheme for the simulators
just apple-check       # format lint, tests, builds
just apple-loopback    # pair and talk with the Rust loopback listener from an iOS simulator ("iPhone 17"; pass another name)
```

None of these is part of the root `just check`, which also runs on Linux and Windows.

## NoberroKit API

### Pairing

```swift
struct PairingOffer: Equatable, Sendable {
  let computerName: String; let port: UInt16; let hosts: [String]; let caFingerprint: Data; let token: String
  init(uri: String) throws(PairingOfferError)
  init(url: URL) throws(PairingOfferError)          // from onOpenURL with the noberro scheme
}
enum PairingOfferError: LocalizedError { notAPairingOffer, unsupportedVersion, missingField, invalidPort, invalidFingerprint, invalidToken }

struct PairedLink: Codable, Equatable, Sendable, Identifiable {
  let id: String                                    // the computer: its CA's SHA-256 as lowercase hex; pairing again keeps it
  var computerName: String; var hosts: [String]; var port: UInt16; let deviceID: String; var lastHost: String? { get }
  var orderedHosts: [String] { get }                // last host that worked first
}

struct DeviceKeychain: Sendable {
  init()
  func links() throws(PairingError) -> [PairedLink]   // every paired computer by name, then id; readable without the identity
  func link(_ id: PairedLink.ID) throws(PairingError) -> PairedLink?
  func selectedLink() throws(PairingError) -> PairedLink?   // the stored selection while paired, else the first of links(); nil when none
  func select(_ id: PairedLink.ID) throws(PairingError)    // .notPaired when it is not paired
  func setHosts(_ hosts: [String], for id: PairedLink.ID) throws(PairingError)   // edit hosts, e.g. add a VPN address
  func forget(_ id: PairedLink.ID) throws(PairingError)    // remove one pairing (record and key) here only
  func computers() throws(PairingError) -> ComputerList   // links() and the selection together
}

struct ComputerList: Equatable, Sendable {
  var links: [PairedLink]; var selectedID: PairedLink.ID?
  var selected: PairedLink? { get }                 // the selection while still listed, else the first
  func link(_ id: PairedLink.ID?) -> PairedLink?
  var choices: [Choice] { get }                     // switcher entries: id, name, address (only to tell two of a name apart), isSelected, title
}

struct PairingService: Sendable {
  init(keychain: DeviceKeychain = DeviceKeychain())
  func pair(with: PairingOffer, deviceName: String, platform: DevicePlatform = .current,
            waitingForLocalNetwork: @escaping @Sendable () async -> Void = {}) async throws(PairingError) -> PairedLink
  func companionOfferURI(for id: PairedLink.ID) async throws(PairingError) -> String   // POST /v1/pairings at that computer
  func unpair(_ id: PairedLink.ID) async throws(PairingError)    // DELETE /v1/device there, then forget it; a 401 counts as unpaired
}
enum DevicePlatform { ios, watchos; static var current }
enum PairingError: LocalizedError { notPaired, damagedPairing, noHosts, untrustedComputer, rejected(status:message:), invalidResponse, unreachable(String), localNetworkDenied, cancelled, keyCreation(String), keychain(OSStatus) }
```

iOS: scan the QR code (or receive the URL), `try PairingOffer(uri:)`, then `try await PairingService().pair(with: offer, deviceName: "Jordan's iPhone")`. Pairing adds the computer and selects it; pairing again with the same computer replaces only its pairing and deletes its old key, and other computers are untouched. Show `errorDescription` of thrown errors. On a first run the system's local network alert comes up at the first request, which fails before the person answers; `pair` calls `waitingForLocalNetwork` (show that it waits for access) and sends the request again as soon as access is allowed, so the offer is not spent. `.localNetworkDenied` means access is off (point the person to Settings, Privacy & Security, Local Network).

### Conversation

```swift
@MainActor @Observable final class Conversation {
  private(set) var state: ConversationState         // idle, connecting, active(SessionPhase), reconnecting, ended(ConversationEnd)
  private(set) var isMuted: Bool
  private(set) var levels: AudioLevels               // input, output: Float 0...1, for meters
  private(set) var activeTool: String?               // label of the tool call in progress
  private(set) var notice: String?
  private(set) var transcript: [TranscriptLine]      // Identifiable: id, role (.user/.assistant), text, isFinal; updates in place
  private(set) var computerName: String?            // the link's name until the computer's `ready` names it
  private(set) var computerID: PairedLink.ID?        // the computer of the current or last conversation
  private(set) var startedAt: Date?                  // the session's first phase past connecting; nil before it
  convenience init(keychain: DeviceKeychain = DeviceKeychain())   // iOS and watchOS: real transport and audio
  init(transport: any TalkTransport, audio: any ConversationAudio, clock: some Clock<Duration> = ContinuousClock(),
       now: @escaping @Sendable () -> Date = { .now })   // previews and tests
  func start(_ mode: ConversationStart = .talk, with computer: PairedLink)   // .talk or .brief; ignored while state.isLive
  func end()                                        // hang up
  func setMuted(_ muted: Bool)
}
enum ConversationState: Equatable { idle, connecting, active(SessionPhase), reconnecting, ended(ConversationEnd); var isLive: Bool }
enum SessionPhase { connecting, reconnecting, listening, thinking, speaking }   // the session's provider state
struct ConversationEnd: Equatable { let reason: EndReason; let message: String? }
enum EndReason { ended, hangup, replaced, removed, gone, error,               // from the computer
                 unreachable, connectionLost, microphoneDenied, localNetworkDenied, audioFailed, notPaired }   // this device's own
```

- Hold one `Conversation` per app in `@State` at the app root and pass it through the environment. It requests microphone permission on `start`; a refusal ends with `.microphoneDenied` (point the person to Settings).
- `.active(.connecting)` and `.active(.reconnecting)` are the computer's voice provider; `.connecting` and `.reconnecting` are this device's stream. A dropped stream resumes on its own for up to 20 s, then ends with `.connectionLost`.
- A conversation is with the computer it was started with for its whole life: every stream, resumes included, goes there (`TalkTransport.connect(_:to:)`). `start` does not change the selection; the caller selects.
- `.removed` means the computer unpaired this device: call `DeviceKeychain().forget(computerID)` and show pairing when none is left.
- Audio needs no wiring: `VoiceAudio` sets up the play-and-record voice chat session (speaker, Bluetooth, CarPlay), handles routes, interruptions, and media services resets, and runs without voice processing in simulators. Its `setup` (route, hardware and output rates, input mode) goes to the computer as `audio_setup` after audio starts and on every change.
- Boost: `VoiceAudio.boost` (`VoiceBoost`: `off`, `more` about +6 dB, `most` about +12 dB) plays the voice louder than the system volume, through a limiter so nothing clips. Off by default and then the voice is untouched; a change applies at once, mid-conversation too. The meters and `played` do not see it. To set it, make the `VoiceAudio` and hand it to `Conversation(transport: URLSessionTalkTransport(), audio:)`. The watch sets it; the iPhone app does not.

### Speaking speed

```swift
struct SpeakingSpeed: Equatable, Sendable {
  let speed: Double; let presets: [Double]; let adjustable: Bool   // as GET /v1/speed answers
  var choices: [Double] { get }                     // the presets, and the speed when it is not one of them, ascending
  static func label(_ speed: Double) -> String      // as the Mac app labels them: 0.75x, 1x, 1.25x, 1.5x
  static func same(_ first: Double, _ second: Double) -> Bool   // the same speed in the computer's hundredths
}
struct SpeedService: Sendable {
  init(keychain: DeviceKeychain = DeviceKeychain())
  func speed(of computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed
  func setSpeed(_ speed: Double, for computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed   // the speed now in effect
}
enum SpeedError: LocalizedError { olderComputer, notAdjustable, failed(PairingError) }   // 404, 409, everything else
@MainActor protocol SpeedClient { /* speed(of:) and setSpeed(_:for:), as SpeedService */ }
@MainActor @Observable final class SpeedSetting {   // the Speaking speed row both apps show
  init(client: any SpeedClient)
  static let footer: String                         // "Set on the computer, for every device."
  var state: State { get }                          // loading, loaded(SpeakingSpeed), unavailable(Unavailable)
  var saving: Double? { get }; var saveFailure: String? { get }
  var row: Row { get }                              // detail ("Loading", "1.25x", or why unavailable) and canChoose
  var choices: [Double] { get }; var currentChoice: Double? { get }
  func load(_ computer: PairedLink?) async          // drops an answer for a computer no longer shown
  func save(_ speed: Double) async -> Bool          // false leaves the computer's speed and says why in saveFailure
}
```

The speed is the computer's own setting for its voice provider, the same for every device; a change applies to the computer and every device. Requests use the same trust, host order, and local network handling as pairing.

### Companion pairing (watch)

```swift
final class CompanionLink: NSObject, WCSessionDelegate, Sendable {
  init(pairing: PairingService = PairingService())
  func activate()                                   // both apps, once at launch
  func requestComputers() async throws(CompanionPairingError) -> [CompanionComputer]   // watchOS: the iPhone's computers, by name
  func requestOfferURI(for computer: PairedLink.ID) async throws(CompanionPairingError) -> String  // watchOS
}
struct CompanionComputer: Equatable, Hashable, Sendable, Identifiable { let id: PairedLink.ID; let name: String }
enum CompanionPairingError: LocalizedError { phoneUnreachable, phoneNotPaired, computerUnreachable(String), phoneLocalNetworkDenied, phone(String), invalidReply }
```

Messages: `{"request":"computers"}` answered with `{"computers":[{"id","name"}]}`, and `{"request":"pairing-offer","computer":"<id>"}` answered with `{"uri"}` from that computer, or `not-paired` when the iPhone does not have it. A failure reply carries a code (`not-paired`, `unreachable`, `local-network-denied`) next to its text, so the watch words it from its own point of view. The id is `PairedLink.id`, the same on both devices for the same computer. The iOS app makes one `CompanionLink` and calls `activate()` at launch; it then answers the watch. The watch app does the same, asks for the iPhone's computers, then for an offer from the one it pairs with, and pairs with its own key.

### Live Activity (iOS)

```swift
struct ConversationActivityAttributes: ActivityAttributes {
  var computerName: String
  struct ContentState: Codable, Hashable { var status: Status; var isMuted: Bool; var activeTool: String?
    var startedAt: Date?                              // nil until the session is up: no timer before it
    @MainActor init(_ conversation: Conversation) }
  enum Status { connecting, listening, thinking, speaking, reconnecting, ended }
}
```

The app requests the activity when a conversation becomes active and updates it with `ContentState(conversation)`; the extension in `Activity/` draws it.
