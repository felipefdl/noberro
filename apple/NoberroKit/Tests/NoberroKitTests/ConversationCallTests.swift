import Foundation
import Testing

@testable import NoberroKit

@MainActor
struct ConversationCallTests {
  private final class Call: ConversationCall {
    var starts: [Bool] = []
    var connections = 0
    var mutes: [Bool] = []
    var ends: [EndReason] = []
    var refused = false

    func start(muted: Bool) async throws {
      starts.append(muted)
      if refused { throw CocoaError(.featureUnsupported) }
    }

    func connected() { connections += 1 }
    func setMuted(_ muted: Bool) { mutes.append(muted) }
    func end(_ reason: EndReason) { ends.append(reason) }
  }

  private let call = Call()
  private let audio = FakeAudio()
  private let transport = FakeTransport()

  private struct EngineError: LocalizedError {
    var errorDescription: String? { "The speaker is busy." }
  }

  private static let engineFailure = ConversationEnd(reason: .audioFailed, message: "The speaker is busy.")

  /// Records what `waitForStartup` did, so a test reads it instead of waiting for it.
  @MainActor
  private final class Startup {
    enum Outcome: Equatable {
      case waiting
      case started
      case ended(ConversationEnd)
      case cancelled
    }

    var outcome = Outcome.waiting
    var task: Task<Void, Never>?
  }

  private func waitForStartup(of conversation: Conversation) -> Startup {
    let startup = Startup()
    startup.task = Task {
      do {
        if let end = try await conversation.waitForStartup() {
          startup.outcome = .ended(end)
        } else {
          startup.outcome = .started
        }
      } catch {
        startup.outcome = .cancelled
      }
    }
    return startup
  }

  private func start() -> Conversation {
    let conversation = Conversation(transport: transport, audio: audio, call: call, clock: ManualClock())
    conversation.start(with: .studio, surface: .iPhone)
    return conversation
  }

  @Test func `denying microphone access never places a call`() async {
    audio.permission = false
    let conversation = start()
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .microphoneDenied)))
    #expect(call.starts.isEmpty)
    #expect(transport.connects == 0)
  }

  @Test func `a rejected system call stops prepared audio without starting a stream`() async {
    call.refused = true
    let conversation = start()
    let startup = waitForStartup(of: conversation)
    await settle()
    #expect(call.starts == [false])
    #expect(audio.stops == 1)
    #expect(transport.connects == 0)
    guard case .ended(let end) = conversation.state else {
      Issue.record("Voice stayed open after iOS refused the call")
      return
    }
    #expect(end.reason == .audioFailed)
    #expect(startup.outcome == .ended(end))
  }

  @Test func `one call spans a reconnect and follows a mute from the computer`() async {
    let first = transport.willOpen()
    let conversation = start()
    await settle()
    first.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    first.emit(.muted(false))
    first.emit(.muted(true))
    await settle()
    #expect(conversation.isMuted)
    #expect(call.mutes == [true])
    let second = transport.willOpen()
    first.drop()
    await settle()
    second.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    second.emit(.muted(true))
    await settle()
    #expect(call.starts == [false])
    #expect(call.connections == 1)
    #expect(call.ends.isEmpty)
    #expect(second.sent == [.hello(.resume, surface: .iPhone), .mute(true)])
    second.emit(.ended(ConversationEnd(reason: .replaced)))
    await settle()
    #expect(call.ends == [.replaced])
  }

  @Test func `hangup releases the call before the computer answers and ignores late controls`() async {
    let channel = transport.willOpen()
    let conversation = start()
    conversation.setMuted(true)
    await settle()
    #expect(call.starts == [true])
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    conversation.setMuted(true)
    conversation.setMuted(false)
    conversation.end()
    conversation.end()
    conversation.setMuted(true)
    #expect(call.ends == [.hangup])
    #expect(channel.sent == [.hello(.talk, surface: .iPhone), .mute(true), .mute(false), .end])
    channel.emit(.ended(ConversationEnd(reason: .hangup)))
    await settle()
    #expect(call.ends == [.hangup])
    #expect(audio.stops == 1)
  }

  @Test(arguments: [true, false])
  func `startup waits for both the stream and the call's audio, in either order`(audioFirst: Bool) async {
    let channel = transport.willOpen()
    let conversation = start()
    let startup = waitForStartup(of: conversation)
    await settle()
    // Dialing does not wait for the audio.
    #expect(transport.connects == 1)
    #expect(startup.outcome == .waiting)

    let becomeReady = {
      channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    }
    if audioFirst { conversation.callAudioActivated() } else { becomeReady() }
    await settle()
    #expect(startup.outcome == .waiting)
    // Neither does telling the system that the call connected.
    #expect(call.connections == (audioFirst ? 0 : 1))

    if audioFirst { becomeReady() } else { conversation.callAudioActivated() }
    await settle()
    #expect(startup.outcome == .started)
    #expect(call.connections == 1)
    #expect(call.ends.isEmpty)
  }

  @Test func `startup without a system call needs only the stream`() async {
    let channel = transport.willOpen()
    let conversation = Conversation(transport: transport, audio: audio, clock: ManualClock())
    conversation.start(with: .studio, surface: .iPhone)
    let startup = waitForStartup(of: conversation)
    await settle()
    #expect(startup.outcome == .waiting)
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    #expect(startup.outcome == .started)
  }

  @Test func `cancelling the wait for startup leaves the conversation open`() async {
    transport.willOpen()
    let conversation = start()
    let startup = waitForStartup(of: conversation)
    await settle()
    startup.task?.cancel()
    await settle()
    #expect(startup.outcome == .cancelled)
    #expect(conversation.state == .connecting)
    #expect(call.ends.isEmpty)
  }

  @Test func `hanging up while starting ends the wait as a hangup`() async {
    transport.willOpen()
    let conversation = start()
    let startup = waitForStartup(of: conversation)
    await settle()
    conversation.end()
    // The hangup releases the call's audio; what fails after it is not news.
    conversation.callAudioFailed(EngineError())
    await settle()
    #expect(startup.outcome == .ended(ConversationEnd(reason: .hangup)))
    #expect(call.ends == [.hangup])
    #expect(audio.stops == 1)
  }

  @Test func `an audio failure before the stream is ready ends with its message`() async {
    let channel = transport.willOpen()
    let conversation = start()
    let startup = waitForStartup(of: conversation)
    await settle()
    // The computer accepts the stream at the same moment.
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    conversation.callAudioFailed(EngineError())
    await settle()
    #expect(conversation.state == .ended(Self.engineFailure))
    #expect(startup.outcome == .ended(Self.engineFailure))
    #expect(call.connections == 0)
    #expect(call.ends == [.audioFailed])
    #expect(audio.stops == 1)
    #expect(channel.isClosed)
  }

  @Test(arguments: [true, false])
  func `an audio failure on a ready stream outlives the computer's answer`(isAnswered: Bool) async {
    let channel = transport.willOpen()
    let conversation = start()
    let startup = waitForStartup(of: conversation)
    await settle()
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    conversation.callAudioFailed(EngineError())
    conversation.callAudioFailed(CocoaError(.featureUnsupported))
    conversation.end()
    // A late activation cannot turn the failure into a start.
    conversation.callAudioActivated()
    await settle()
    #expect(channel.sent == [.hello(.talk, surface: .iPhone), .mute(false), .end])
    #expect(startup.outcome == .waiting)
    if isAnswered { channel.emit(.ended(ConversationEnd(reason: .hangup))) } else { channel.drop() }
    await settle()
    #expect(conversation.state == .ended(Self.engineFailure))
    #expect(startup.outcome == .ended(Self.engineFailure))
    #expect(call.ends == [.audioFailed])
    #expect(audio.stops == 1)
    #expect(transport.connects == 1)

    // The next call starts clean: neither the failure nor the activation carries over.
    let next = transport.willOpen()
    conversation.start(with: .studio, surface: .iPhone)
    let restart = waitForStartup(of: conversation)
    await settle()
    next.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    #expect(restart.outcome == .waiting)
    conversation.callAudioActivated()
    await settle()
    #expect(restart.outcome == .started)
    conversation.end()
    next.emit(.ended(ConversationEnd(reason: .hangup)))
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .hangup)))
    #expect(call.ends == [.audioFailed, .hangup])
  }

  @Test(arguments: [true, false])
  func `an unpairing that answers a local end is kept`(audioFailed: Bool) async {
    let channel = transport.willOpen()
    let conversation = start()
    await settle()
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    if audioFailed { conversation.callAudioFailed(EngineError()) } else { conversation.end() }
    channel.emit(.ended(ConversationEnd(reason: .removed)))
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .removed)))
    #expect(call.ends == [audioFailed ? .audioFailed : .hangup])
  }
}
