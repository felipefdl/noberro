import Foundation
import Testing

@testable import NoberroKit

@MainActor
struct ChatTests {
  let clock = ManualClock()
  let transport = FakeTransport()

  private func beginSnapshot(_ channel: FakeChannel) {
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    channel.emit(.clear(.coding))
  }

  private func connected() async throws -> (Chat, FakeChannel) {
    let channel = transport.willOpen(route: .direct)
    let chat = Chat(transport: transport, clock: clock)
    chat.connect(to: .studio, surface: .iPad)
    beginSnapshot(channel)
    channel.emit(.chatState(busy: false, error: nil))
    try await eventually("the snapshot") { chat.isReady }
    return (chat, channel)
  }

  @Test func `only complete snapshots replace history and streamed revisions stay in place`() async throws {
    let channel = transport.willOpen()
    let chat = Chat(transport: transport, clock: clock)
    chat.connect(to: .studio, surface: .iPad)
    defer { chat.disconnect() }
    beginSnapshot(channel)
    for id in 1...200 {
      channel.emit(.transcript(TranscriptLine(id: UInt64(id), role: .user, text: "Message \(id)", isFinal: true)))
    }
    await settle()
    #expect(!chat.isReady && chat.lines.isEmpty)
    channel.emit(.chatState(busy: true, error: nil))
    try await eventually("the initial history") { chat.isReady && chat.isBusy }
    #expect(chat.lines.first?.id == 1)
    channel.emit(.transcript(TranscriptLine(id: 201, role: .assistant, text: "Two", isFinal: false)))
    try await eventually("the partial answer") { chat.lines.last?.isFinal == false }
    let final = TranscriptLine(id: 201, role: .assistant, text: "Two agents.", isFinal: true)
    channel.emit(.transcript(final))
    channel.emit(.chatState(busy: false, error: "The provider disconnected."))
    try await eventually("the final answer") { !chat.isBusy && chat.lines.last == final }
    #expect(chat.lines.map(\.id) == Array(UInt64(2)...201))
    #expect(chat.error == "The provider disconnected.")

    chat.reset()
    #expect(channel.sent.last == .reset)
    channel.emit(.chatState(busy: true, error: nil))
    await settle()
    #expect(!chat.isReady && chat.lines.last == final)
    channel.emit(.clear(.coding))
    channel.emit(.chatState(busy: false, error: nil))
    try await eventually("the reset snapshot") { chat.isReady && chat.lines.isEmpty }
    #expect(chat.error == nil)
  }

  @Test func `validates UTF8 limits and allows only one message awaiting admission`() async throws {
    let (chat, channel) = try await connected()
    defer { chat.disconnect() }
    let limit = String(repeating: "é", count: 4096)
    await #expect(throws: (any Error).self) { try await chat.send(" \n\t\u{3000}") }
    await #expect(throws: (any Error).self) { try await chat.send(limit + "a") }
    let first = Task { try await chat.send(limit) }
    try await eventually("the first message") { channel.sent.last == .text(limit) }
    await #expect(throws: (any Error).self) { try await chat.send("Another message") }
    channel.emit(.rejected("A reply is in progress."))
    let rejection = await #expect(throws: (any Error).self) { try await first.value }
    #expect(rejection?.localizedDescription == "A reply is in progress.")
    let second = Task { try await chat.send("Try again") }
    try await eventually("the next message") { channel.sent.last == .text("Try again") }
    channel.emit(.accepted)
    try await second.value
    #expect(channel.sent == [.hello(.chat, surface: .iPad), .text(limit), .text("Try again")])
    #expect(channel.audioFrames == 0)
    #expect(chat.lines.isEmpty)
  }

  @Test func `a lost acknowledgement fails the send despite pings and reconnect never replays it`() async throws {
    let (chat, channel) = try await connected()
    #expect(chat.activeRoute == .direct)
    let next = transport.willOpen(route: .tailcat)
    let send = Task { try await chat.send("Start a build") }
    try await eventually("the unacknowledged request") { channel.sent.last == .text("Start a build") }
    clock.advance(by: .seconds(10))
    channel.emit(.ping)
    await settle()
    clock.advance(by: .seconds(5))
    try await eventually("the timeout") { channel.isClosed && !chat.isReady }
    #expect(chat.activeRoute == nil)
    await #expect(throws: (any Error).self) { try await send.value }
    clock.advance(by: Conversation.retryDelay)
    beginSnapshot(next)
    let accepted = TranscriptLine(id: 9, role: .user, text: "Start a build", isFinal: true)
    next.emit(.transcript(accepted))
    next.emit(.chatState(busy: true, error: nil))
    try await eventually("the recovered turn") { chat.isReady && chat.lines == [accepted] }
    #expect(chat.error == nil)
    #expect(next.sent == [.hello(.chat, surface: .iPad)])
    #expect(chat.activeRoute == .tailcat)
    chat.disconnect()
    #expect(next.isClosed && chat.activeRoute == nil)
  }

  @Test func `a profile change retires the draft submission before opening a new snapshot`() async throws {
    let (chat, first) = try await connected()
    defer { chat.disconnect() }
    let id = chat.streamID
    let next = transport.willOpen()
    let send = Task { try await chat.send("Start a build") }
    try await eventually("the pending request") { first.sent.last == .text("Start a build") }
    first.emit(.ended(ConversationEnd(reason: .profileChanged)))
    await #expect(throws: (any Error).self) { try await send.value }
    try await eventually("a fresh chat without backoff") { next.sent == [.hello(.chat, surface: .iPad)] }
    #expect(chat.lines.isEmpty && !chat.isReady && chat.assistant == nil)
    let home = AssistantProfile(id: "home", name: "Home")
    next.emit(
      .ready(
        protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .available(home, buttons: [])))
    next.emit(.clear(home))
    next.emit(.chatState(busy: false, error: nil))
    try await eventually("Home") { chat.isReady && chat.assistant?.profile == home }
    #expect(chat.streamID != id && chat.assistant?.buttons == [])
    #expect(next.sent == [.hello(.chat, surface: .iPad)])
    let renamed = AssistantProfile(id: "home", name: "House")
    let buttons = [
      AssistantButton(id: "lights", name: "Lights"), AssistantButton(id: "music", name: "Music"),
      AssistantButton(id: "news", name: "News"),
    ]
    let stream = chat.streamID
    next.emit(.route(.available(renamed, buttons: buttons)))
    try await eventually("renamed assistant") { chat.assistant == .available(renamed, buttons: buttons) }
    next.emit(.route(.available(renamed, buttons: [buttons[2], buttons[0]])))
    try await eventually("removed and reordered buttons") { chat.assistant?.buttons == [buttons[2], buttons[0]] }
    #expect(chat.streamID == stream)
  }

  @Test func `a computer without a profile keeps its pairing and reconnects when a profile appears`() async throws {
    let first = transport.willOpen()
    let chat = Chat(transport: transport, clock: clock)
    defer { chat.disconnect() }
    chat.connect(to: .studio, surface: .iPad)
    first.emit(.ended(ConversationEnd(reason: .noAssistant)))
    try await eventually("no assistant") { chat.assistant == .noAssistant }
    #expect(!chat.isReady && chat.lines.isEmpty && chat.removedComputerID == nil)
    let next = transport.willOpen()
    clock.advance(by: Conversation.retryDelay)
    beginSnapshot(next)
    next.emit(.chatState(busy: false, error: nil))
    try await eventually("assistant added") { chat.isReady && chat.assistant == .coding }
  }

  @Test func `switching computers cancels a pending send and ignores old events`() async throws {
    let (chat, studio) = try await connected()
    defer { chat.disconnect() }
    let old = TranscriptLine(id: 1, role: .user, text: "Studio", isFinal: true)
    studio.emit(.transcript(old))
    try await eventually("Studio history") { chat.lines == [old] }
    let send = Task { try await chat.send("Check Studio") }
    try await eventually("the pending message") { studio.sent.last == .text("Check Studio") }
    let office = transport.willOpen()
    studio.emit(.accepted)
    studio.emit(.ended(ConversationEnd(reason: .removed)))
    chat.connect(to: .office, surface: .iPad)
    #expect(!chat.isReady && chat.lines.isEmpty)
    await #expect(throws: (any Error).self) { try await send.value }
    beginSnapshot(office)
    let new = TranscriptLine(id: 1, role: .user, text: "Office", isFinal: true)
    office.emit(.transcript(new))
    office.emit(.chatState(busy: false, error: nil))
    try await eventually("Office history") { chat.isReady && chat.lines == [new] }
    #expect(chat.removedComputerID == nil)
    #expect(office.sent == [.hello(.chat, surface: .iPad)])
    office.emit(.ended(ConversationEnd(reason: .removed)))
    try await eventually("the revocation") { chat.removedComputerID == PairedLink.office.id }
    #expect(!chat.isReady && chat.lines.isEmpty)
  }

  @Test func `a revoked certificate on reconnect erases the last snapshot and stops retries`() async throws {
    let (chat, channel) = try await connected()
    defer { chat.disconnect() }
    let line = TranscriptLine(id: 4, role: .assistant, text: "Ready.", isFinal: true)
    channel.emit(.transcript(line))
    transport.willFail(TalkError.rejected(status: 401, message: nil))
    channel.drop()
    try await eventually("the drop") { !chat.isReady && chat.error != nil }
    #expect(chat.lines == [line])
    clock.advance(by: Conversation.retryDelay)
    try await eventually("the refusal") { chat.removedComputerID == PairedLink.studio.id }
    #expect(chat.lines.isEmpty)
    clock.advance(by: .seconds(60))
    await settle()
    #expect(transport.connects == 2)
  }

  @Test func `an incompatible computer cannot enable sending or trigger a retry loop`() async throws {
    let channel = transport.willOpen()
    let chat = Chat(transport: transport, clock: clock)
    chat.connect(to: .studio, surface: .iPad)
    defer { chat.disconnect() }
    channel.emit(.ready(protocolVersion: remoteProtocolVersion - 1, server: "Studio", assistant: .coding))
    channel.emit(.clear(.coding))
    channel.emit(.chatState(busy: false, error: nil))
    try await eventually("the version error") { chat.error != nil && channel.isClosed }
    await #expect(throws: (any Error).self) { try await chat.send("Check my agents") }
    clock.advance(by: .seconds(60))
    await settle()
    #expect(!chat.isReady && transport.connects == 1)
    #expect(channel.sent == [.hello(.chat, surface: .iPad)])
  }
}
