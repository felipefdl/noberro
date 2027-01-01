import Foundation
import Testing

@testable import NoberroKit

@MainActor
struct ConversationTests {
  let clock = ManualClock()
  let transport = FakeTransport()
  let audio = FakeAudio()
  let started = Date(timeIntervalSince1970: 1_800_000_000)

  func makeConversation() -> Conversation {
    let started = started
    return Conversation(transport: transport, audio: audio, clock: clock, now: { started })
  }

  /// Starts a conversation whose first stream is ready and listening.
  func activeConversation(_ mode: ConversationStart = .talk) async -> (Conversation, FakeChannel) {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(mode, with: .studio, surface: .carPlay)
    await settle()
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    channel.emit(.phase(.listening))
    await settle()
    return (conversation, channel)
  }

  @Test func `a profile switch ends voice without an automatic resume`() async throws {
    let (conversation, channel) = await activeConversation()
    #expect(conversation.assistant == .coding)
    channel.emit(.ended(ConversationEnd(reason: .profileChanged)))
    try await eventually("voice ended") { conversation.state == .ended(ConversationEnd(reason: .profileChanged)) }
    #expect(transport.connects == 1)
  }

  @Test func `talk opens with hello and becomes active on ready`() async {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(channel.sent == [.hello(.talk, surface: .iPhone)])
    #expect(conversation.state == .connecting)
    #expect(conversation.startedAt == nil)

    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    #expect(conversation.state == .active(.connecting))
    #expect(conversation.startedAt == nil)
    channel.emit(.phase(.listening))
    await settle()
    #expect(conversation.state == .active(.listening))
    #expect(conversation.computerName == "Studio")
    #expect(conversation.startedAt == started)
    #expect(audio.isRunning)
  }

  @Test func `a button starts voice with its id`() async {
    let (_, channel) = await activeConversation(.button("summary"))
    #expect(channel.sent.first == .hello(.button("summary"), surface: .carPlay))
  }

  @Test func `start is ignored while a conversation is open`() async {
    let (conversation, _) = await activeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(transport.connects == 1)
  }

  @Test func `shows phases, streaming transcript, tools, and notices`() async {
    let (conversation, channel) = await activeConversation()
    channel.emit(.phase(.thinking))
    channel.emit(.transcript(TranscriptLine(id: 1, role: .user, text: "What are the agents doing?", isFinal: true)))
    channel.emit(.transcript(TranscriptLine(id: 2, role: .assistant, text: "Two are", isFinal: false)))
    channel.emit(.transcript(TranscriptLine(id: 2, role: .assistant, text: "Two are running tests.", isFinal: true)))
    channel.emit(.tool(name: "Checking agents", active: true))
    channel.emit(.notice("The voice provider reconnected."))
    await settle()
    #expect(conversation.state == .active(.thinking))
    #expect(conversation.transcript.map(\.text) == ["What are the agents doing?", "Two are running tests."])
    #expect(conversation.transcript.last?.isFinal == true)
    #expect(conversation.activeTool == "Checking agents")
    #expect(conversation.notice == "The voice provider reconnected.")

    channel.emit(.tool(name: "Something else", active: false))
    await settle()
    #expect(conversation.activeTool == "Checking agents")
    channel.emit(.tool(name: "Checking agents", active: false))
    await settle()
    #expect(conversation.activeTool == nil)
  }

  @Test func `sends the microphone only while ready and unmuted`() async {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    audio.speak()
    await settle()
    #expect(channel.audioFrames == 0)

    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    audio.speak()
    audio.speak()
    await settle()
    #expect(channel.audioFrames == 2)

    conversation.setMuted(true)
    #expect(conversation.isMuted)
    #expect(channel.sent.last == .mute(true))
    audio.speak()
    await settle()
    #expect(channel.audioFrames == 2)

    // The computer confirms the state sent when ready and the mute, then unmutes from its side.
    channel.emit(.muted(false))
    channel.emit(.muted(true))
    channel.emit(.muted(false))
    await settle()
    #expect(!conversation.isMuted)
    audio.speak()
    await settle()
    #expect(channel.audioFrames == 3)
  }

  @Test func `plays received audio and applies flush`() async {
    let (_, channel) = await activeConversation()
    channel.emit(audio: Data(count: 960))
    channel.emit(.flush)
    await settle()
    #expect(audio.enqueued == [Data(count: 960)])
    #expect(audio.flushes == 1)
  }

  private static let longAnswer = TranscriptLine(
    id: 1, role: .assistant,
    text: """
      The train from São Paulo arrives at noon. You have time to stop for coffee at the station before you take \
      the bus to the museum. The last tour starts at three.
      """, isFinal: true)

  private func queueAnswer(_ line: TranscriptLine, seconds: Int, on channel: FakeChannel) async {
    audio.isPlaybackDrained = false
    channel.emit(.phase(.speaking))
    channel.emit(audio: Data(count: seconds * 24_000 * 2))
    channel.emit(.transcript(line))
    channel.emit(.phase(.listening))
    await settle()
  }

  @Test func `the caption and speaker follow playback after the computer finishes answering`() async throws {
    let (conversation, channel) = await activeConversation()
    let answer = Self.longAnswer
    await queueAnswer(answer, seconds: 16, on: channel)
    #expect(conversation.transcript.last == answer)
    #expect(conversation.caption?.text.isEmpty ?? true)
    #expect(conversation.state == .active(.speaking))

    audio.playedSamples = 4 * 24_000
    audio.levels.output = 0.25
    await advance(clock, by: .milliseconds(100))
    let first = try #require(conversation.caption?.text)
    #expect(!first.isEmpty && answer.text.hasPrefix(first))
    #expect(conversation.levels.output == 0.25)

    await advance(clock, by: .seconds(1))
    #expect(conversation.caption?.text == first)

    audio.playedSamples = 12 * 24_000
    audio.levels.output = 0.75
    await advance(clock, by: .milliseconds(100))
    let later = try #require(conversation.caption?.text)
    #expect(later.hasPrefix(first) && later != first)
    #expect(answer.text.hasPrefix(later) && later != answer.text)
    #expect(conversation.levels.output == 0.75)
    #expect(conversation.state == .active(.speaking))

    audio.playedSamples = 16 * 24_000
    audio.isPlaybackDrained = true
    await advance(clock, by: .milliseconds(100))
    #expect(conversation.caption == answer)
    #expect(conversation.state == .active(.listening))
  }

  @Test func `cutting in discards unheard words without losing the next answer`() async throws {
    let (conversation, channel) = await activeConversation()
    await queueAnswer(Self.longAnswer, seconds: 16, on: channel)
    audio.playedSamples = 4 * 24_000
    await advance(clock, by: .milliseconds(100))
    let heard = try #require(conversation.caption?.text)
    #expect(!heard.isEmpty && heard != Self.longAnswer.text)

    channel.emit(.flush)
    await settle()
    // The playback queue counts flushed samples as played.
    audio.playedSamples = 16 * 24_000
    audio.isPlaybackDrained = true
    await advance(clock, by: .milliseconds(100))
    #expect(heard.hasPrefix(conversation.caption?.text ?? ""))
    #expect(conversation.state == .active(.listening))

    let question = TranscriptLine(id: 2, role: .user, text: "Which bus?", isFinal: true)
    channel.emit(.transcript(question))
    await settle()
    #expect(conversation.caption == question)

    let reply = TranscriptLine(id: 3, role: .assistant, text: "Take the number seven.", isFinal: true)
    await queueAnswer(reply, seconds: 2, on: channel)
    #expect(conversation.caption?.text != reply.text)
    audio.playedSamples += 2 * 24_000
    audio.isPlaybackDrained = true
    await advance(clock, by: .milliseconds(100))
    #expect(conversation.caption == reply)
  }

  @Test func `late words take their place in the transcript without touching the spoken caption`() async throws {
    let (conversation, channel) = await activeConversation()
    let text = Self.longAnswer.text
    await queueAnswer(TranscriptLine(id: 2, role: .assistant, text: text, isFinal: false), seconds: 16, on: channel)
    audio.playedSamples = 4 * 24_000
    await advance(clock, by: .milliseconds(100))
    let heard = try #require(conversation.caption)
    #expect(!heard.text.isEmpty && heard.text != text)

    let question = TranscriptLine(id: 1, role: .user, text: "When is the train?", isFinal: true)
    let answer = TranscriptLine(id: 2, role: .assistant, text: text, isFinal: true)
    channel.emit(.transcript(question))
    channel.emit(.transcript(answer))
    await settle()
    #expect(conversation.transcript == [question, answer])
    #expect(conversation.caption == heard)
    #expect(conversation.state == .active(.speaking))

    audio.playedSamples = 12 * 24_000
    await advance(clock, by: .milliseconds(100))
    let later = try #require(conversation.caption?.text)
    #expect(later.hasPrefix(heard.text) && later != heard.text && later != text)

    audio.playedSamples = 16 * 24_000
    audio.isPlaybackDrained = true
    await advance(clock, by: .milliseconds(100))
    #expect(conversation.caption == answer)

    let corrected = TranscriptLine(id: 1, role: .user, text: "When does the train arrive?", isFinal: true)
    channel.emit(.transcript(corrected))
    await settle()
    #expect(conversation.transcript == [corrected, answer])
    #expect(conversation.caption == answer)

    let next = TranscriptLine(id: 3, role: .user, text: "Which bus?", isFinal: true)
    channel.emit(.transcript(next))
    await settle()
    #expect(conversation.caption == next)
  }

  @Test func `late words before the answer's first words keep its caption on the playback clock`() async throws {
    let (conversation, channel) = await activeConversation()
    audio.isPlaybackDrained = false
    channel.emit(.phase(.speaking))
    channel.emit(audio: Data(count: 16 * 24_000 * 2))
    await settle()
    audio.playedSamples = 4 * 24_000
    let question = TranscriptLine(id: 1, role: .user, text: "When is the train?", isFinal: true)
    channel.emit(.transcript(question))
    await settle()
    #expect(conversation.caption == question)
    #expect(conversation.state == .active(.speaking))

    let answer = TranscriptLine(id: 2, role: .assistant, text: Self.longAnswer.text, isFinal: true)
    channel.emit(.transcript(answer))
    await settle()
    await advance(clock, by: .milliseconds(100))
    let heard = try #require(conversation.caption?.text)
    #expect(!heard.isEmpty && answer.text.hasPrefix(heard) && heard != answer.text)
  }

  @Test func `reports the audio setup once ready, on every change, and on every stream`() async {
    let speaker = AudioSetup(route: .speaker, hardwareRate: 48_000, outputRate: 48_000, input: .voiceProcessing)
    let airPods = AudioSetup(route: .bluetoothHFP, hardwareRate: 16_000, outputRate: 16_000, input: .voiceProcessing)
    audio.setup = speaker
    let (_, first) = await activeConversation()
    func setups(_ channel: FakeChannel) -> [AudioSetup] {
      channel.sent.compactMap {
        if case .audioSetup(let setup) = $0 { setup } else { nil }
      }
    }
    #expect(setups(first) == [speaker])
    await advance(clock, by: .milliseconds(200), step: .milliseconds(50))
    #expect(setups(first) == [speaker])

    audio.setup = airPods
    await advance(clock, by: .milliseconds(50), step: .milliseconds(50))
    #expect(setups(first) == [speaker, airPods])

    let second = transport.willOpen()
    first.drop()
    await settle()
    second.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    #expect(setups(second) == [airPods])
  }

  @Test func `the outputs follow the audio and clear when the conversation ends`() async {
    let (conversation, channel) = await activeConversation()
    #expect(conversation.outputs.isEmpty)
    #expect(conversation.output == nil)
    let headset = AudioOutput(id: "headset-1", kind: .bluetoothHFP, name: "Jordan's Headset")
    audio.outputs = [.speaker, .receiver, headset]
    audio.currentOutput = .speaker
    await advance(clock, by: .milliseconds(50), step: .milliseconds(50))
    #expect(conversation.outputs == [.speaker, .receiver, headset])
    #expect(conversation.output == .speaker)
    audio.currentOutput = headset
    await advance(clock, by: .milliseconds(50), step: .milliseconds(50))
    #expect(conversation.output == headset)

    channel.emit(.ended(ConversationEnd(reason: .hangup)))
    await settle()
    #expect(conversation.outputs.isEmpty)
    #expect(conversation.output == nil)
  }

  @Test func `choosing an output reaches the audio at once, in any phase and muted`() async {
    let (conversation, channel) = await activeConversation()
    audio.outputs = [.speaker, .receiver]
    audio.currentOutput = .speaker
    conversation.select(.receiver)
    #expect(audio.selections == [.receiver])
    #expect(conversation.output == .receiver)

    conversation.setMuted(true)
    channel.emit(.phase(.speaking))
    await settle()
    conversation.select(.speaker)
    #expect(audio.selections == [.receiver, .speaker])
    #expect(conversation.output == .speaker)
  }

  @Test func `choosing an output is ignored without a conversation`() async {
    let conversation = makeConversation()
    conversation.select(.receiver)
    #expect(audio.selections.isEmpty)
  }

  @Test func `a conversation starts unmuted although the computer reports muted after ready`() async {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    channel.emit(.muted(true))
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    channel.emit(.muted(true))
    await settle()
    #expect(channel.sent == [.hello(.talk, surface: .iPhone), .mute(false)])
    #expect(!conversation.isMuted)
    channel.emit(.muted(false))
    await settle()
    #expect(!conversation.isMuted)
  }

  @Test func `quick mutes and unmutes end where the last tap left them, with the echoes late and in order`() async {
    let (conversation, channel) = await activeConversation()
    var shown: [Bool] = []
    for muted in [true, false, true, false] {
      conversation.setMuted(muted)
      shown.append(conversation.isMuted)
    }
    #expect(shown == [true, false, true, false])
    for echo in [false, true, false, true, false] {
      channel.emit(.muted(echo))
      await settle()
      #expect(!conversation.isMuted, "after the echo \(echo)")
    }
  }

  @Test func `a mute from the computer with nothing pending applies`() async {
    let (conversation, channel) = await activeConversation()
    channel.emit(.muted(false))
    await settle()
    channel.emit(.muted(true))
    await settle()
    #expect(conversation.isMuted)
  }

  @Test func `a resume keeps the device's mute`() async {
    let (conversation, first) = await activeConversation()
    conversation.setMuted(true)
    let second = transport.willOpen()
    first.drop()
    await settle()
    #expect(conversation.isMuted)
    second.emit(.muted(false))
    second.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    second.emit(.muted(false))
    await settle()
    #expect(second.sent == [.hello(.resume, surface: .carPlay), .mute(true)])
    #expect(conversation.isMuted)
  }

  @Test func `reports played every 100 ms while it changes and once drained`() async {
    let (_, channel) = await activeConversation()
    func played() -> [UInt64] {
      channel.sent.compactMap {
        if case .played(let position) = $0 { position } else { nil }
      }
    }
    audio.playedSamples = 1_200
    await advance(clock, by: .milliseconds(100), step: .milliseconds(50))
    #expect(played() == [1_200])

    await advance(clock, by: .milliseconds(200), step: .milliseconds(50))
    #expect(played() == [1_200])

    audio.playedSamples = 1_440
    audio.isPlaybackDrained = true
    await advance(clock, by: .milliseconds(50), step: .milliseconds(50))
    #expect(played() == [1_200, 1_440])
  }

  @Test func `an audio packet that did not decode is accounted for`() async {
    let (_, channel) = await activeConversation()
    channel.emit(skipped: 480)
    await settle()
    #expect(audio.skipped == 480)
  }

  @Test func `a hello the computer refuses shows its message`() async {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    let refusal = ConversationEnd(
      reason: .error, message: "The Noberro app on this device is out of date. Update it to talk through this computer."
    )
    channel.emit(.ended(refusal))
    await settle()
    #expect(conversation.state == .ended(refusal))
  }

  @Test func `the computer ending the conversation ends it here`() async {
    let (conversation, channel) = await activeConversation()
    channel.emit(.ended(ConversationEnd(reason: .replaced)))
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .replaced)))
    #expect(channel.isClosed)
    #expect(audio.stops == 1)
  }

  @Test func `hanging up sends end and waits for the answer`() async {
    let (conversation, channel) = await activeConversation()
    await queueAnswer(Self.longAnswer, seconds: 16, on: channel)
    #expect(conversation.state == .active(.speaking))
    conversation.end()
    #expect(channel.sent.last == .end)
    await settle()
    #expect(conversation.state.isLive)
    channel.emit(.ended(ConversationEnd(reason: .hangup)))
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .hangup)))
  }

  @Test func `hanging up closes a stream that never answers`() async {
    let (conversation, channel) = await activeConversation()
    conversation.end()
    await advance(clock, by: .seconds(3))
    #expect(channel.isClosed)
    #expect(conversation.state == .ended(ConversationEnd(reason: .hangup)))
    #expect(transport.connects == 1)
  }

  @Test func `hanging up while connecting stops at once`() async {
    let conversation = makeConversation()
    transport.willFail(TalkError.unreachable("down"))
    conversation.start(with: .studio, surface: .iPhone)
    conversation.end()
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .hangup)))
  }

  @Test func `a denied microphone is a state, without connecting`() async {
    audio.permission = false
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .microphoneDenied)))
    #expect(transport.connects == 0)
  }

  @Test func `audio that cannot start ends the conversation`() async {
    audio.startError = AudioFailure()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(
      conversation.state == .ended(ConversationEnd(reason: .audioFailed, message: AudioFailure().localizedDescription)))
  }

  @Test(arguments: [
    (TalkError.unreachable("No route to host"), ConversationEnd(reason: .unreachable, message: "No route to host")),
    (TalkError.localNetworkDenied, ConversationEnd(reason: .localNetworkDenied)),
    (TalkError.rejected(status: 401, message: nil), ConversationEnd(reason: .removed)),
    (TalkError.rejected(status: 400, message: "bad hello"), ConversationEnd(reason: .error, message: "bad hello")),
  ])
  func `a stream that cannot open ends the conversation`(error: TalkError, end: ConversationEnd) async {
    transport.willFail(error)
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(conversation.state == .ended(end))
    #expect(audio.stops == 1)
  }

  @Test func `an unpaired device says so`() async {
    transport.willFail(PairingError.notPaired)
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .notPaired)))
  }

  @Test func `a drop resumes the same conversation`() async {
    let (conversation, first) = await activeConversation()
    let second = transport.willOpen()
    first.drop()
    await settle()
    #expect(conversation.state == .reconnecting)
    #expect(audio.resets == 1)
    #expect(second.sent == [.hello(.resume, surface: .carPlay)])

    second.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    #expect(conversation.state == .active(.listening))
    #expect(conversation.startedAt == started)
  }

  @Test func `a conversation stays with its computer through resumes, and the next one goes where it is started`()
    async
  {
    let first = transport.willOpen(route: .direct)
    let conversation = makeConversation()
    conversation.start(with: .office, surface: .watch)
    #expect(conversation.computerID == PairedLink.office.id)
    #expect(conversation.computerName == "Office")
    await settle()
    #expect(conversation.activeRoute == nil)
    first.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Office", assistant: .coding))
    await settle()

    #expect(conversation.activeRoute == .direct)
    let resumed = transport.willOpen(route: .tailcat)
    first.drop()
    await settle()
    #expect(conversation.activeRoute == nil)
    resumed.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Office", assistant: .coding))
    await settle()
    #expect(conversation.activeRoute == .tailcat)
    #expect(resumed.sent == [.hello(.resume, surface: .watch), .mute(false)])
    #expect(transport.computers == [PairedLink.office.id, PairedLink.office.id])

    // Another start is ignored while this one is live, whichever computer it names.
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(conversation.computerID == PairedLink.office.id)
    #expect(transport.connects == 2)

    conversation.end()
    resumed.emit(.ended(ConversationEnd(reason: .hangup)))
    await settle()
    #expect(conversation.activeRoute == nil)
    transport.willOpen()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    #expect(conversation.computerID == PairedLink.studio.id)
    #expect(conversation.computerName == "Studio")
    #expect(transport.computers.last == PairedLink.studio.id)
  }

  @Test func `a resume keeps trying for 20 s, then gives up`() async {
    let (conversation, first) = await activeConversation()
    first.drop()
    await settle()
    #expect(conversation.state == .reconnecting)
    await advance(clock, by: .seconds(19))
    #expect(conversation.state == .reconnecting)
    #expect(transport.connects > 10)
    await advance(clock, by: .seconds(2))
    #expect(conversation.state == .ended(ConversationEnd(reason: .connectionLost)))
  }

  @Test func `a resume that finds nothing ends as gone`() async {
    let (conversation, first) = await activeConversation()
    let second = transport.willOpen()
    first.drop()
    await settle()
    second.emit(.ended(ConversationEnd(reason: .gone)))
    await settle()
    #expect(conversation.state == .ended(ConversationEnd(reason: .gone)))
  }

  @Test func `a silent stream is dropped after 15 s and resumed`() async {
    let (conversation, first) = await activeConversation()
    transport.willOpen()
    await advance(clock, by: .seconds(10))
    first.emit(.ping)
    await settle()
    await advance(clock, by: .seconds(10))
    #expect(conversation.state == .active(.listening))
    #expect(!first.isClosed)

    await advance(clock, by: .seconds(6))
    #expect(first.isClosed)
    #expect(conversation.state == .reconnecting)
    #expect(transport.connects == 2)
  }

  @Test func `muting before ready is sent once ready`() async {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    conversation.setMuted(true)
    await settle()
    channel.emit(.ready(protocolVersion: remoteProtocolVersion, server: "Studio", assistant: .coding))
    await settle()
    #expect(channel.sent == [.hello(.talk, surface: .iPhone), .mute(true)])
  }

  @Test func `a protocol mismatch ends with an error`() async {
    let channel = transport.willOpen()
    let conversation = makeConversation()
    conversation.start(with: .studio, surface: .iPhone)
    await settle()
    channel.emit(.ready(protocolVersion: remoteProtocolVersion + 1, server: "Studio", assistant: .coding))
    await settle()
    guard case .ended(let end) = conversation.state else {
      Issue.record("expected the conversation to end, got \(conversation.state)")
      return
    }
    #expect(end.reason == .error)
  }
}

private struct AudioFailure: LocalizedError {
  var errorDescription: String? { "The microphone is busy." }
}
