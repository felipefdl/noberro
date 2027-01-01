import Foundation
import Security
import Testing

@testable import NoberroKit

/// Pairs and talks with the Rust side for real: `just apple-loopback` starts `noberro-remote`'s loopback listener
/// and runs these inside the app in the iOS simulator, whose keychain they need. Skipped without
/// `NOBERRO_LOOPBACK_URI`.
nonisolated private let loopbackOfferURI = ProcessInfo.processInfo.environment["NOBERRO_LOOPBACK_URI"]

@MainActor
@Suite(.enabled(if: loopbackOfferURI != nil))
struct LoopbackTests {

  @Test func `pairs, talks, hands out a companion offer, and unpairs`() async throws {
    let keychain = DeviceKeychain(service: "git.felipefdl.noberro.loopback-test")
    keychain.forgetAll()
    defer { keychain.forgetAll() }
    let pairing = PairingService(keychain: keychain)

    let offer = try PairingOffer(uri: try #require(loopbackOfferURI))
    let link = try await pairing.pair(with: offer, deviceName: "Jordan's iPhone", platform: .ios)
    #expect(link.computerName == "Studio")
    #expect(try keychain.links() == [link])
    #expect(try keychain.selectedLink() == link)

    let audio = SilentAudio()
    let conversation = Conversation(transport: URLSessionTalkTransport(keychain: keychain), audio: audio)
    conversation.start(.talk, with: link, surface: .iPhone)
    try await eventually { conversation.state == .active(.listening) || !conversation.state.isLive }
    #expect(conversation.state == .active(.listening))
    #expect(conversation.computerName == "Studio")

    // A second of microphone audio makes the loopback answer with a tool call, transcript, and a tone.
    await audio.speak(seconds: 1)
    try await eventually { conversation.transcript.contains { $0.role == .assistant && $0.isFinal } }
    try await eventually { audio.received >= 24_000 }
    try await eventually { conversation.state == .active(.listening) }
    #expect(conversation.transcript.contains { $0.role == .user })

    conversation.setMuted(true)
    try await eventually { conversation.isMuted }

    conversation.end()
    try await eventually { conversation.state == .ended(ConversationEnd(reason: .hangup)) }

    let uri = try await pairing.companionOfferURI(for: link.id)
    #expect(try PairingOffer(uri: uri).caFingerprint == offer.caFingerprint)

    try await pairing.unpair(link.id)
    #expect(try keychain.links().isEmpty)
    #expect(try keychain.selectedLink() == nil)
  }

  private func eventually(
    timeout: Duration = .seconds(15), _ condition: () -> Bool, sourceLocation: SourceLocation = #_sourceLocation
  ) async throws {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
      try #require(clock.now < deadline, "timed out", sourceLocation: sourceLocation)
      try await Task.sleep(for: .milliseconds(20))
    }
  }
}

/// Several computers in the real data protection keychain, without a listener.
@MainActor
struct KeychainPairingsTests {
  static let service = "git.felipefdl.noberro.keychain-test"
  let keychain = DeviceKeychain(service: Self.service)

  func record(_ name: String, id: String) -> StoredPairing {
    StoredPairing(
      link: PairedLink(id: id, computerName: name, hosts: ["\(id).local"], port: 3440, deviceID: "device-\(id)"),
      keyTag: "git.felipefdl.noberro.keychain-test.key.\(id)", certificate: Data(), caCertificate: Data())
  }

  @Test func `lists, selects, edits, and forgets each computer on its own`() throws {
    keychain.forgetAll()
    defer {
      keychain.forgetAll()
      try? keychain.forget("damaged")
    }
    #expect(try keychain.links().isEmpty)
    #expect(try keychain.selectedLink() == nil)

    let studio = record("Studio", id: "5a")
    let office = record("Office", id: "0f")
    try keychain.save(studio)
    try keychain.save(office)
    let damaged: [CFString: Any] = [
      kSecClass: kSecClassGenericPassword, kSecAttrService: Self.service, kSecAttrAccount: "damaged",
      kSecUseDataProtectionKeychain: true, kSecValueData: Data("{".utf8),
      kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
    ]
    #expect(SecItemAdd(damaged as CFDictionary, nil) == errSecSuccess)
    // A record that does not decode does not hide the others, and can still be forgotten.
    #expect(try keychain.links() == [office.link, studio.link])
    #expect(throws: PairingError.damagedPairing) { try keychain.link("damaged") }
    try keychain.forget("damaged")
    #expect(try keychain.links() == [office.link, studio.link])
    #expect(try keychain.link(studio.link.id) == studio.link)
    #expect(try keychain.selectedLink() == office.link)

    try keychain.select(studio.link.id)
    #expect(try keychain.selectedLink() == studio.link)
    #expect(throws: PairingError.notPaired) { try keychain.select("attic") }
    #expect(try keychain.selectedLink() == studio.link)

    try keychain.setHosts(["100.64.0.2", "office.local"], for: office.link.id)
    #expect(try keychain.link(office.link.id)?.hosts == ["100.64.0.2", "office.local"])
    #expect(try keychain.link(studio.link.id) == studio.link)

    try keychain.forget(studio.link.id)
    #expect(try keychain.link(studio.link.id) == nil)
    #expect(try keychain.links().map(\.id) == [office.link.id])
    #expect(try keychain.selectedLink()?.id == office.link.id)

    try keychain.forget(office.link.id)
    #expect(try keychain.links().isEmpty)
    #expect(try keychain.selectedLink() == nil)
  }
}

extension DeviceKeychain {
  /// Forgets every computer in this keychain, for a test's setup and cleanup.
  fileprivate func forgetAll() {
    for link in (try? links()) ?? [] {
      try? forget(link.id)
    }
    try? setSelectedID(nil)
  }
}

/// Audio that plays nothing aloud: it counts what it receives and plays it at once.
@MainActor
private final class SilentAudio: ConversationAudio {
  private var microphone: AsyncStream<Data>.Continuation?
  private(set) var received = 0
  private(set) var playedSamples: UInt64 = 0
  let isPlaybackDrained = true
  let levels = AudioLevels.silent

  func requestPermission() async -> Bool { true }

  func start() async throws -> AsyncStream<Data> {
    let (stream, continuation) = AsyncStream.makeStream(of: Data.self)
    microphone = continuation
    return stream
  }

  func stop() async { microphone?.finish() }

  func enqueue(_ pcm: Data) {
    received += pcm.count / 2
    playedSamples += UInt64(pcm.count / 2)
  }

  func skip(_ samples: Int) { playedSamples += UInt64(samples) }
  func flush() {}
  func resetPlayback() { playedSamples = 0 }

  /// Silence at the pace a microphone delivers it, so none of it waits past the uplink's bound.
  func speak(seconds: Int) async {
    let clock = ContinuousClock()
    let start = clock.now
    for frame in 0..<(seconds * 50) {
      try? await clock.sleep(until: start + .milliseconds(20 * frame))
      microphone?.yield(Data(count: 960))
    }
  }
}
