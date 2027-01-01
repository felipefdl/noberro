import Foundation
import Testing

@testable import NoberroKit

/// The kit against the real listener: `noberro-remote`'s loopback example, started per test, over TLS 1.3 and
/// HTTP/2 on 127.0.0.1. Keys are software keys in memory, since `swift test` cannot reach the data protection
/// keychain; everything else is the production code path.
@MainActor
@Suite(.enabled(if: LoopbackListener.executable != nil, LoopbackListener.skipReason))
struct LoopbackTests {
  /// A fresh listener for each test, alive as long as the test.
  let listener: LoopbackListener

  init() async throws {
    listener = try await LoopbackListener()
  }

  /// Pairs a device with a listener, the test's own by default; a fresh device unless `store` is given.
  func paired(
    with listener: LoopbackListener? = nil, store: MemoryPairingStore = MemoryPairingStore()
  ) async throws -> (MemoryPairingStore, PairedLink) {
    let offer = try PairingOffer(uri: (listener ?? self.listener).firstOffer)
    let link = try await PairingService(store: store)
      .pair(with: offer, deviceName: "Jordan's iPhone", platform: .ios)
    return (store, link)
  }

  /// Opens a conversation with a computer and waits until it is listening.
  func listening(
    _ store: MemoryPairingStore, with link: PairedLink, _ mode: ConversationStart = .talk
  ) async throws -> (Conversation, RecordingTransport, ScriptedAudio) {
    let transport = RecordingTransport(store: store)
    let audio = ScriptedAudio()
    let conversation = Conversation(transport: transport, audio: audio)
    conversation.start(mode, with: link, surface: .iPhone)
    try await eventually("listening") { conversation.state == .active(.listening) }
    return (conversation, transport, audio)
  }

  @Test func `pairs from the offer`() async throws {
    let (store, link) = try await paired()
    let offer = try PairingOffer(uri: listener.firstOffer)
    #expect(link.computerName == "Studio")
    #expect(offer.hosts == ["127.0.0.1"])
    #expect(link.hosts == offer.hosts)
    #expect(link.port == offer.port)
    #expect(link.lastHost == "127.0.0.1")
    #expect(UUID(uuidString: link.deviceID) != nil)
    #expect(link.id == PairedLink.id(caFingerprint: offer.caFingerprint))
    let pairing = try #require(try store.pairing(link.id))
    #expect(sha256(pairing.caCertificate) == offer.caFingerprint)
    _ = try store.credentials(for: pairing)
  }

  @Test func `refuses a spent token`() async throws {
    _ = try await paired()
    let offer = try PairingOffer(uri: listener.firstOffer)
    let other = MemoryPairingStore()
    let error = await #expect(throws: PairingError.self) {
      try await PairingService(store: other).pair(with: offer, deviceName: "Jordan's iPad", platform: .ios)
    }
    guard case .rejected(status: 403, _) = error else {
      Issue.record("expected a 403, got \(String(describing: error))")
      return
    }
    #expect(try other.pairings().isEmpty)
  }

  @Test func `refuses a listener whose CA is not the offer's`() async throws {
    let offer = try PairingOffer(uri: listener.firstOffer)
    let forged = try PairingOffer(
      uri: listener.firstOffer.replacing(
        offer.caFingerprint.base64URLUnpadded, with: Data(repeating: 7, count: 32).base64URLUnpadded))
    await #expect(throws: PairingError.untrustedComputer) {
      try await PairingService(store: MemoryPairingStore()).pair(
        with: forged, deviceName: "Jordan's iPhone", platform: .ios)
    }
  }

  @Test func `talks through one turn of the script`() async throws {
    let (store, link) = try await paired()
    let (conversation, transport, audio) = try await listening(store, with: link)
    #expect(
      transport.messages.prefix(3) == [
        .ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding), .muted(false),
        .phase(.listening),
      ])
    #expect(conversation.computerName == "Studio")
    #expect(conversation.startedAt != nil)

    await audio.speak(seconds: 1)
    try await eventually("the tone") { transport.audioSamples == 24_000 }
    try await eventually("listening after the tone played") {
      transport.messages.last == .phase(.listening) && transport.messages.count > 3
    }
    // The computer's confirmation of the mute state the device sends once ready lands anywhere in the turn.
    let turn = transport.messages.dropFirst(3).filter { if case .muted = $0 { false } else { true } }
    #expect(turn.first == .phase(.thinking))
    #expect(
      turn.filter { if case .tool = $0 { true } else { false } } == [
        .tool(name: "Checking agents", active: true), .tool(name: "Checking agents", active: false),
      ])
    #expect(turn.contains(.phase(.speaking)))
    #expect(transport.audioSamples == 24_000)
    #expect(transport.sent.contains(.played(24_000)))

    let lines = conversation.transcript
    #expect(lines.count == 2)
    #expect(lines.first?.role == .user && lines.first?.isFinal == true)
    #expect(lines.last?.role == .assistant && lines.last?.isFinal == true)
    let assistant = turn.compactMap {
      if case .transcript(let line) = $0, line.role == .assistant { line } else { nil }
    }
    #expect(assistant.count == 3 && Set(assistant.map(\.id)).count == 1)
    #expect(assistant.map(\.isFinal) == [false, false, true])
    #expect(conversation.state == .active(.listening))
    #expect(conversation.activeTool == nil)
  }

  @Test func `choosing an assistant retires chat and changes the computer route`() async throws {
    let (store, link) = try await paired()
    let service = PairingService(store: store)
    let coding = AssistantProfile(id: "coding", name: "Coding")
    let home = AssistantProfile(id: "home", name: "Home")
    let list = try await service.profiles(on: link.id)
    #expect(list == AssistantProfiles(active: coding.id, profiles: [coding, home]))

    let transport = RecordingTransport(store: store)
    let chat = Chat(transport: transport)
    chat.connect(to: link, surface: .iPhone)
    defer { chat.disconnect() }
    try await eventually("Coding snapshot") { chat.isReady && chat.assistant?.profile == coding }
    let selected = try await service.selectProfile(home.id, on: link.id)
    #expect(selected == AssistantProfiles(active: home.id, profiles: [coding, home]))
    #expect(try await service.assistant(on: link.id).profile == home)
    try await eventually("Home snapshot") { chat.isReady && chat.assistant?.profile == home }
    #expect(transport.messages.contains(.ended(ConversationEnd(reason: .profileChanged))))

    do {
      _ = try await service.selectProfile("missing", on: link.id)
      Issue.record("The computer accepted an unknown assistant.")
    } catch {
      guard case .routeConflict("unknown_profile", _) = error else { throw error }
    }
  }

  @Test func `two observers share typed and spoken turns across voice hangup and chat reconnect`() async throws {
    let (store, link) = try await paired()
    let other = MemoryPairingStore()
    let offer = try await listener.newOffer()
    let second = try await PairingService(store: other).pair(
      with: PairingOffer(uri: offer), deviceName: "Jordan's iPad", platform: .ios)
    let transport = RecordingTransport(store: store)
    let phone = Chat(transport: transport)
    let tablet = Chat(transport: URLSessionTalkTransport(store: other))
    phone.connect(to: link, surface: .iPhone)
    tablet.connect(to: second, surface: .iPad)
    defer {
      phone.disconnect()
      tablet.disconnect()
    }
    try await eventually("both observers") { phone.isReady && tablet.isReady }
    try await phone.send("Check my agents")
    try await eventually("the typed answer on both devices") {
      phone.lines.count == 2 && phone.lines.last?.isFinal == true && tablet.lines == phone.lines
    }
    #expect(phone.lines.map(\.text) == ["Check my agents", "Two agents are working."])
    #expect(transport.sent == [.hello(.chat, surface: .iPhone), .text("Check my agents")])

    let (voice, _, audio) = try await listening(store, with: link)
    await audio.speak(seconds: 1)
    try await eventually("the spoken turn on both devices") {
      phone.lines.count == 4 && phone.lines.last?.isFinal == true && tablet.lines == phone.lines
        && audio.playedSamples == 24_000
    }
    #expect(phone.lines.suffix(2).map(\.role) == [.user, .assistant])
    #expect(transport.audioSamples == 0)
    voice.end()
    try await eventually("voice hangup") { !voice.state.isLive }
    transport.dropStream()
    try await eventually("a fresh snapshot after reconnect") {
      transport.opened.count == 2 && phone.isReady && phone.lines == tablet.lines && phone.lines.count == 4
    }
    #expect(
      transport.sent == [.hello(.chat, surface: .iPhone), .text("Check my agents"), .hello(.chat, surface: .iPhone)])
    try await tablet.send("Check again")
    try await eventually("the next typed answer") {
      tablet.lines.count == 6 && tablet.lines.last?.isFinal == true && phone.lines == tablet.lines
    }
    tablet.reset()
    try await eventually("both devices clear the conversation") {
      phone.isReady && tablet.isReady && phone.lines.isEmpty && tablet.lines.isEmpty
    }
  }

  @Test func `a button starts with the spoken part`() async throws {
    let (store, link) = try await paired()
    let transport = RecordingTransport(store: store)
    let conversation = Conversation(transport: transport, audio: ScriptedAudio())
    conversation.start(.button("summary"), with: link, surface: .iPhone)
    try await eventually("the tone") { transport.audioSamples == 24_000 }
    // Audio and messages travel separately, in either order.
    try await eventually("the speaking phase") { transport.messages.contains(.phase(.speaking)) }
    try await eventually("listening") { conversation.state == .active(.listening) }
  }

  @Test func `mutes and unmutes`() async throws {
    let (store, link) = try await paired()
    let (conversation, transport, _) = try await listening(store, with: link)
    conversation.setMuted(true)
    try await eventually("muted echo") { transport.messages.last == .muted(true) }
    #expect(conversation.isMuted)
    conversation.setMuted(false)
    try await eventually("unmuted echo") { transport.messages.last == .muted(false) }
    #expect(!conversation.isMuted)
  }

  @Test func `hangs up`() async throws {
    let (store, link) = try await paired()
    let (conversation, transport, _) = try await listening(store, with: link)
    conversation.end()
    try await eventually("ended") { !conversation.state.isLive }
    #expect(conversation.state == .ended(ConversationEnd(reason: .hangup)))
    #expect(transport.messages.last == .ended(ConversationEnd(reason: .hangup)))
  }

  @Test func `ends when the computer ends it`() async throws {
    let (store, link) = try await paired()
    let (conversation, transport, _) = try await listening(store, with: link)
    try listener.endConversation()
    try await eventually("ended") { !conversation.state.isLive }
    #expect(conversation.state == .ended(ConversationEnd(reason: .ended)))
    #expect(transport.messages.last == .ended(ConversationEnd(reason: .ended)))
  }

  @Test func `resumes after the stream drops`() async throws {
    let (store, link) = try await paired()
    let (conversation, transport, _) = try await listening(store, with: link)
    let started = conversation.startedAt
    transport.dropStream()
    try await eventually("listening again") {
      transport.sent.filter { $0 == .hello(.resume, surface: .iPhone) }.count == 1
        && conversation.state == .active(.listening)
    }
    #expect(conversation.startedAt == started)
    #expect(transport.messages.filter { if case .ready = $0 { true } else { false } }.count == 2)
  }

  @Test func `answers the watch's messages with its computers and an offer from the one named`() async throws {
    let (store, studio) = try await paired()
    let phone = PairingService(store: store)
    let computers = try CompanionMessage.parseComputers(
      await CompanionMessage.answer(CompanionMessage.encode(.computers), with: phone))
    #expect(computers == [CompanionComputer(id: studio.id, name: "Studio")])

    let uri = try CompanionMessage.parseOffer(
      await CompanionMessage.answer(CompanionMessage.encode(.offer(studio.id)), with: phone))
    let offer = try PairingOffer(uri: uri)
    #expect(offer.caFingerprint == (try PairingOffer(uri: listener.firstOffer)).caFingerprint)
    let watch = MemoryPairingStore()
    let link = try await PairingService(store: watch).pair(
      with: offer, deviceName: "Jordan's Apple Watch", platform: .watchos)
    #expect(link.computerName == "Studio")
    #expect(link.id == studio.id, "the watch knows the computer by the iPhone's id")
  }

  @Test func `unpairs, after which talk is refused`() async throws {
    let (store, link) = try await paired()
    let before = store.copy()
    try await PairingService(store: store).unpair(link.id)
    #expect(try store.pairing(link.id) == nil)
    #expect(try store.selected() == nil)

    let conversation = Conversation(transport: URLSessionTalkTransport(store: store), audio: ScriptedAudio())
    conversation.start(with: link, surface: .iPhone)
    try await eventually("ended") { !conversation.state.isLive }
    #expect(conversation.state == .ended(ConversationEnd(reason: .notPaired)))

    // The same certificate, still on another copy of this device, is no longer recognized.
    let stale = Conversation(transport: URLSessionTalkTransport(store: before), audio: ScriptedAudio())
    stale.start(with: link, surface: .iPhone)
    try await eventually("ended") { !stale.state.isLive }
    #expect(stale.state == .ended(ConversationEnd(reason: .removed)))
  }

  @Test func `talks with the computer it starts with while another is selected, resumes included`() async throws {
    let (store, studio) = try await paired()
    let second = try await LoopbackListener()
    let (_, office) = try await paired(with: second, store: store)
    #expect(office.id != studio.id)
    #expect(Set(try store.sortedLinks().map(\.id)) == [studio.id, office.id])
    #expect(try store.selected()?.link.id == office.id)
    #expect(store.keyTags.count == 2)

    let (conversation, transport, _) = try await listening(store, with: studio)
    transport.dropStream()
    try await eventually("listening again") {
      transport.sent.filter { $0 == .hello(.resume, surface: .iPhone) }.count == 1
        && conversation.state == .active(.listening)
    }
    #expect(transport.opened == [studio.id, studio.id])
    // Only the first listener has the conversation to end.
    try listener.endConversation()
    try await eventually("ended") { !conversation.state.isLive }
    #expect(conversation.state == .ended(ConversationEnd(reason: .ended)))

    // Unpairing one computer leaves the other paired, selected, and talking.
    try await PairingService(store: store).unpair(studio.id)
    #expect(try store.sortedLinks().map(\.id) == [office.id])
    #expect(store.keyTags.count == 1)
    let (other, otherTransport, _) = try await listening(store, with: office)
    #expect(otherTransport.opened == [office.id])
    try second.endConversation()
    try await eventually("ended") { !other.state.isLive }
    #expect(other.state == .ended(ConversationEnd(reason: .ended)))
  }
}
