import Foundation
import Testing

@testable import NoberroKit

/// Explicit opt-in: the Tailcat peers contact public relays. No real microphone, keychain or provider.
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["NOBERRO_TEST_TAILCAT"] == "1", "Run just tailcat-test"))
struct TailcatLoopbackTests {
  @Test func `one scan without a direct route authorizes a phone that can later use the LAN`() async throws {
    let listener = try await LoopbackListener(arguments: ["--tailcat"])
    defer { withExtendedLifetime(listener) {} }
    let original = try PairingOffer(uri: listener.firstOffer)
    // The only listener is on 127.0.0.1. Make the address unreachable *before* scanning.
    let remote = try PairingOffer(uri: listener.firstOffer.replacing("&h=127.0.0.1&", with: "&h=127.0.0.2&"))
    let store = MemoryPairingStore()
    let phone = PairingService(store: store)
    let link = try await phone.pair(with: remote, deviceName: "Studio phone")
    #expect(link.connectionMode == .automatic)
    #expect(link.hosts == ["127.0.0.2"])
    #expect(link.port == original.port)
    #expect(link.lastHost == nil)
    let speed = SpeedService(store: store)
    #expect(try await speed.speed(of: link.id).speed == 1)

    // Redeeming the same code directly cannot issue a second certificate.
    let other = MemoryPairingStore()
    let failure = await #expect(throws: PairingError.self) {
      try await PairingService(store: other).pair(with: original, deviceName: "Another phone")
    }
    guard case .rejected(403, _) = failure else {
      Issue.record("The listener did not reject the spent code")
      return
    }
    #expect(other.keyTags.isEmpty)

    try await phone.setConnectionMode(.direct, for: link.id)
    await #expect(throws: SpeedError.self) { _ = try await speed.speed(of: link.id) }
    try store.replaceHosts(original.hosts, for: link.id)
    let direct = try await speed.speed(of: link.id)
    #expect(try await speed.setSpeed(1.25, scope: direct.scope, for: link.id).speed == 1.25)
    try await phone.setConnectionMode(.tailcat, for: link.id)
    #expect(try await speed.speed(of: link.id).speed == 1.25)
    try await phone.setConnectionMode(.automatic, for: link.id)
    let chat = Chat(transport: URLSessionTalkTransport(store: store))
    chat.connect(to: try #require(try store.sortedLinks().first), surface: .iPhone)
    defer { chat.disconnect() }
    try await eventually("Direct after returning to the LAN") { chat.isReady && chat.activeRoute == .direct }
    #expect(try store.sortedLinks().first?.deviceID == link.deviceID)
    chat.disconnect()
    try await phone.unpair(link.id)
  }

  @Test func `switching a direct pairing to Automatic enrolls the same phone without another scan`() async {
    var step = "starting the listener"
    do {
      let listener = try await LoopbackListener(arguments: ["--tailcat"])
      defer { withExtendedLifetime(listener) {} }

      // Simulate a code issued before Tailcat was enabled, so only the later PUT can authorize the phone.
      step = "pairing directly"
      var components = URLComponents(string: listener.firstOffer)
      components?.queryItems?.removeAll { $0.name == "tc" }
      guard let uri = components?.string else { throw PairingOfferError.notAPairingOffer }
      let store = MemoryPairingStore()
      let phone = PairingService(store: store)
      let link = try await phone.pair(with: PairingOffer(uri: uri), deviceName: "Studio phone")
      guard let direct = try store.pairing(link.id) else { throw PairingError.notPaired }
      #expect(direct.link.connectionMode == .direct)
      let startedWithoutAccess = direct.tailcat == nil
      #expect(startedWithoutAccess)

      step = "enrolling the existing pairing"
      try await phone.setConnectionMode(.automatic, for: link.id)
      try store.replaceHosts(["127.0.0.2"], for: link.id)
      guard let enrolled = try store.pairing(link.id) else { throw PairingError.notPaired }
      #expect(enrolled.link.connectionMode == .automatic)
      let hasAccess = enrolled.tailcat != nil
      #expect(hasAccess)
      let sameIdentity = enrolled.link.deviceID == link.deviceID && enrolled.certificate == direct.certificate
      #expect(sameIdentity)

      step = "opening chat without a direct route"
      let chat = Chat(transport: URLSessionTalkTransport(store: store))
      chat.connect(to: enrolled.link, surface: .iPhone)
      defer { chat.disconnect() }
      try await eventually("chat after enrollment", timeout: .seconds(30)) { chat.isReady }
      #expect(chat.activeRoute == .tailcat)
      chat.disconnect()

      step = "unpairing over Tailcat"
      try await phone.unpair(link.id)
      let removed = try store.pairing(link.id) == nil && store.keyTags.isEmpty
      #expect(removed)
    } catch {
      Issue.record("Failed while \(step) (\(type(of: error)))")
    }
  }

  @Test func `voice chat and paired requests work without a direct route`() async throws {
    let listener = try await LoopbackListener(arguments: ["--tailcat"])
    defer { withExtendedLifetime(listener) {} }
    let store = MemoryPairingStore()
    let phone = PairingService(store: store)
    let speed = SpeedService(store: store)
    let direct = try await phone.pair(with: PairingOffer(uri: listener.firstOffer), deviceName: "Studio phone")
    #expect(direct.connectionMode == .automatic)
    #expect(direct.lastHost == "127.0.0.1")
    // The listener binds 127.0.0.1 only. Prove the saved tunnel works even when no listed address can answer.
    try store.replaceHosts(["127.0.0.2"], for: direct.id)
    try await phone.setConnectionMode(.direct, for: direct.id)
    await #expect(throws: SpeedError.self) { _ = try await speed.speed(of: direct.id) }
    try await phone.setConnectionMode(.automatic, for: direct.id)
    let link = try #require(try store.sortedLinks().first)
    #expect(link.connectionMode == .automatic)
    // A burst of standalone requests must not consume the peer's stream slots before chat or voice opens.
    for _ in 0..<12 {
      let current = try await speed.speed(of: link.id)
      #expect(current.adjustable && current.speed == 1)
    }
    let chat = Chat(transport: URLSessionTalkTransport(store: store))
    chat.connect(to: link, surface: .iPhone)
    defer { chat.disconnect() }
    try await eventually("chat over Tailcat", timeout: .seconds(30)) { chat.isReady }
    try await chat.send("Check my agents")
    #expect(chat.activeRoute == .tailcat)
    try await eventually("the typed reply") { chat.lines.last?.isFinal == true && chat.lines.count == 2 }
    #expect(chat.lines.last?.text == "Two agents are working.")

    let transport = RecordingTransport(store: store)
    let audio = ScriptedAudio()
    let voice = Conversation(transport: transport, audio: audio)
    voice.start(with: link, surface: .iPhone)
    defer { voice.end() }
    try await eventually("voice alongside chat") { voice.state == .active(.listening) }
    let current = try await speed.speed(of: link.id)
    let saved = try await speed.setSpeed(1.25, scope: current.scope, for: link.id)
    #expect(voice.activeRoute == .tailcat)
    #expect(saved.speed == 1.25)
    await audio.speak(seconds: 1)
    try await eventually("the spoken reply on both streams") {
      chat.lines.count == 4 && chat.lines.last?.isFinal == true && transport.audioSamples == 24_000
    }
    #expect(chat.lines.suffix(2).map(\.role) == [.user, .assistant])
    let watchOffer = try await PairingOffer(uri: phone.companionOfferURI(for: link.id))
    #expect(watchOffer.hosts == direct.hosts)
    #expect(watchOffer.port == direct.port)
    let directOnly = watchOffer.tailcatInvitation == nil
    #expect(directOnly)
    let watch = try await PairingService(store: MemoryPairingStore()).pair(
      with: watchOffer, deviceName: "Studio watch", platform: .watchos)
    #expect(watch.connectionMode == .direct)
    voice.end()
    try await eventually("hangup") { !voice.state.isLive }
    try await chat.send("Check again")
    try await eventually("chat after voice closes") { chat.lines.count == 6 && chat.lines.last?.isFinal == true }
    #expect(try await speed.speed(of: link.id).speed == 1.25)
    chat.disconnect()
    let stale = store.copy()
    try await phone.unpair(link.id)
    #expect(try store.sortedLinks().isEmpty)
    try stale.replaceHosts(direct.hosts, for: link.id)
    try await PairingService(store: stale).setConnectionMode(.direct, for: link.id)
    await #expect(throws: SpeedError.self) { _ = try await SpeedService(store: stale).speed(of: link.id) }
  }
}
