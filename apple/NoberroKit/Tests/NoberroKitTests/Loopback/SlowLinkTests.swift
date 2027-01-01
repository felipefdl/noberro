import Foundation
import Synchronization
import Testing

@testable import NoberroKit

/// The conversation over a link as slow as a watch's through its phone: both directions share 64 kbit/s. A 10 s
/// answer of synthetic speech must play without a gap once its first cushion filled, while the microphone keeps
/// flowing within its half-second bound.
@MainActor
@Suite(.enabled(if: LoopbackListener.executable != nil, LoopbackListener.skipReason))
struct SlowLinkTests {
  static let linkBitsPerSecond = 64_000.0
  static let answerSamples: UInt64 = 10 * 24_000

  @Test(.timeLimit(.minutes(1)))
  func `a 10 s answer plays without a gap over 64 kbit/s`() async throws {
    let listener = try await LoopbackListener(arguments: ["--answer-seconds", "10", "--answer-voice", "speech"])
    let offer = try PairingOffer(uri: listener.firstOffer)
    let store = MemoryPairingStore()
    let paired = try await PairingService(store: store).pair(
      with: offer, deviceName: "Jordan's Apple Watch", platform: .watchos)
    let link = try ThrottledLink(target: offer.port, bitsPerSecond: Self.linkBitsPerSecond)
    defer { link.stop() }
    var pairing = try #require(try store.pairing(paired.id))
    pairing.link.port = link.port
    try store.save(pairing)

    let audio = RealtimeAudio(answerSamples: Self.answerSamples)
    let transport = RecordingTransport(store: store)
    let conversation = Conversation(transport: transport, audio: audio)
    conversation.start(with: pairing.link, surface: .iPhone)
    defer { conversation.end() }
    try await eventually("listening", timeout: .seconds(15)) { conversation.state == .active(.listening) }
    // The microphone has been flowing since the audio started; after a second of it the script answers.
    try await eventually("the answer played", timeout: .seconds(40)) {
      audio.playback.position >= Self.answerSamples
    }

    let playout = audio.meter.report
    let uplink = try #require(transport.uplink)
    let carried = link.carried
    print(
      """
      slow link \(Int(Self.linkBitsPerSecond / 1_000)) kbit/s: first sample played after the first packet arrived \
      \(playout.firstAudio.map { "\($0)" } ?? "never"), \
      playout \(playout.playout.map { "\($0)" } ?? "unfinished") for 10 s of answer, \
      gaps \(playout.gaps) (\(playout.gapSamples) samples); \
      microphone queued \(uplink.queued), sent \(uplink.sent), dropped \(uplink.dropped), \
      most waiting \(uplink.mostWaiting) frames; carried up \(carried.up) B, down \(carried.down) B
      """)
    #expect(playout.gaps == 0)
    #expect(uplink.mostWaiting <= BodyWriter.audioLimit)
    // The microphone keeps flowing while the answer arrives: most of what it captured reached the link.
    #expect(Double(uplink.sent) >= 0.8 * Double(uplink.queued))
  }
}

/// Audio that runs in real time without hardware: playback renders 10 ms at a time on its own thread as an output
/// device would, and the microphone delivers a quiet tone every 20 ms.
@MainActor
final class RealtimeAudio: ConversationAudio {
  let playback = PlaybackBuffer()
  let meter: PlayoutMeter
  private let running = RunningFlag()
  private var microphone: Task<Void, Never>?

  init(answerSamples: UInt64) {
    meter = PlayoutMeter(answerSamples: answerSamples)
  }

  func requestPermission() async -> Bool { true }

  func start() async throws -> AsyncStream<Data> {
    let (stream, continuation) = AsyncStream.makeStream(of: Data.self)
    running.set(true)
    let frames = OpusTests.tone(frames: 50)
    microphone = Task {
      let clock = ContinuousClock()
      let start = clock.now
      var index = 0
      while !Task.isCancelled {
        index += 1
        try? await clock.sleep(until: start + .milliseconds(20 * index))
        continuation.yield(frames[index % frames.count])
      }
      continuation.finish()
    }
    let playback = playback
    let meter = meter
    let thread = Thread { [running] in
      let clock = ContinuousClock()
      let start = clock.now
      var output = [Float](repeating: 0, count: 240)
      var tick = 0
      while running.isSet {
        tick += 1
        let due = clock.now.duration(to: start + .milliseconds(10 * tick))
        if due > .zero { Thread.sleep(forTimeInterval: Double(due.components.attoseconds) / 1e18) }
        let before = playback.position
        output.withUnsafeMutableBufferPointer { playback.render(into: $0) }
        meter.record(frames: 240, played: Int(playback.position - before), position: playback.position, at: clock.now)
      }
    }
    thread.start()
    return stream
  }

  func stop() async {
    microphone?.cancel()
    running.set(false)
  }

  func enqueue(_ pcm: Data) {
    meter.audioArrived()
    playback.enqueue(pcm)
  }

  func skip(_ samples: Int) { playback.skip(samples) }
  func flush() { playback.flush() }
  func resetPlayback() { playback.reset() }
  var playedSamples: UInt64 { playback.position }
  var isPlaybackDrained: Bool { playback.isDrained }
  var levels: AudioLevels { .silent }
}

/// What the output heard: when the answer's first sample played, and every render that ran dry before the whole
/// answer had played.
final class PlayoutMeter: Sendable {
  struct Report {
    var firstAudio: Duration?
    var playout: Duration?
    var gaps = 0
    var gapSamples = 0
  }

  private let answerSamples: UInt64
  private let state = Mutex<(report: Report, arrived: ContinuousClock.Instant?, began: ContinuousClock.Instant?)>(
    (Report(), nil, nil))

  init(answerSamples: UInt64) {
    self.answerSamples = answerSamples
  }

  var report: Report { state.withLock { $0.report } }

  /// Notes when the answer's first audio arrived.
  func audioArrived() {
    state.withLock { state in
      if state.arrived == nil { state.arrived = ContinuousClock.now }
    }
  }

  func record(frames: Int, played: Int, position: UInt64, at now: ContinuousClock.Instant) {
    state.withLock { state in
      guard let arrived = state.arrived else { return }
      if played > 0, state.began == nil {
        state.began = now
        state.report.firstAudio = arrived.duration(to: now)
      }
      guard let began = state.began, state.report.playout == nil else { return }
      if position >= answerSamples {
        state.report.playout = began.duration(to: now)
      } else if played < frames {
        state.report.gaps += 1
        state.report.gapSamples += frames - played
      }
    }
  }
}

/// A flag the player thread checks.
final class RunningFlag: Sendable {
  private let value = Mutex(false)
  var isSet: Bool { value.withLock { $0 } }
  func set(_ running: Bool) { value.withLock { $0 = running } }
}
