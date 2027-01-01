import Foundation
import Synchronization

@testable import NoberroKit

extension AssistantProfile {
  static let coding = Self(id: "coding", name: "Coding")
}

extension AssistantRoute {
  static let coding = Self.available(.coding, buttons: [AssistantButton(id: "summary", name: "Summary")])
}

extension SpeedScope {
  static let coding = Self(profile: "coding", provider: "xai")
}

/// A talk stream the test drives: it emits the computer's events and records what the device sent.
final class FakeChannel: TalkChannel {
  let route: ConnectionRoute?
  let events: AsyncThrowingStream<TalkEvent, any Error>
  private let continuation: AsyncThrowingStream<TalkEvent, any Error>.Continuation
  private let record = Mutex(Record())

  private struct Record {
    var messages: [DeviceMessage] = []
    var audioFrames = 0
    var isClosed = false
  }

  init(route: ConnectionRoute? = nil) {
    self.route = route
    (events, continuation) = AsyncThrowingStream.makeStream(of: TalkEvent.self, throwing: (any Error).self)
  }

  var sent: [DeviceMessage] { record.withLock { $0.messages } }
  var audioFrames: Int { record.withLock { $0.audioFrames } }
  var isClosed: Bool { record.withLock { $0.isClosed } }

  func emit(_ message: ServerMessage) { continuation.yield(.message(message)) }
  func emit(audio: Data) { continuation.yield(.audio(audio)) }
  func emit(skipped samples: Int) { continuation.yield(.skippedAudio(samples: samples)) }
  /// The stream drops without an `ended`.
  func drop() { continuation.finish(throwing: TalkError.unreachable("dropped")) }

  func send(_ message: DeviceMessage) { record.withLock { $0.messages.append(message) } }
  func sendAudio(_ pcm: Data) { record.withLock { $0.audioFrames += 1 } }

  func close() {
    record.withLock { $0.isClosed = true }
    continuation.finish()
  }
}

/// Hands out queued channels or errors, one per connect, and records which computer each connect was to.
final class FakeTransport: TalkTransport {
  private let queue = Mutex<[Result<FakeChannel, any Error>]>([])
  private let targets = Mutex<[PairedLink.ID]>([])

  /// Queues a channel for the next connect and returns it.
  @discardableResult
  func willOpen(route: ConnectionRoute? = nil) -> FakeChannel {
    let channel = FakeChannel(route: route)
    queue.withLock { $0.append(.success(channel)) }
    return channel
  }

  func willFail(_ error: any Error) {
    queue.withLock { $0.append(.failure(error)) }
  }

  var connects: Int { targets.withLock { $0.count } }
  /// The computer of every connect, in order.
  var computers: [PairedLink.ID] { targets.withLock { $0 } }

  func connect(_ start: HelloStart, surface: StreamSurface, to computer: PairedLink.ID) async throws -> any TalkChannel
  {
    targets.withLock { $0.append(computer) }
    let next = queue.withLock { $0.isEmpty ? nil : $0.removeFirst() }
    guard let next else { throw TalkError.unreachable("nothing queued") }
    let channel = try next.get()
    channel.send(.hello(start, surface: surface))
    return channel
  }
}

extension PairedLink {
  static let studio = PairedLink(
    id: String(repeating: "ab", count: 32), computerName: "Studio", hosts: ["studio.local"], port: 3440,
    deviceID: "device-1")
  static let office = PairedLink(
    id: String(repeating: "cd", count: 32), computerName: "Office", hosts: ["office.local"], port: 3440,
    deviceID: "device-2")
}

/// Audio without hardware: the test pushes microphone frames and sets the playback position.
@MainActor
final class FakeAudio: ConversationAudio {
  var permission = true
  var startError: (any Error)?
  var playedSamples: UInt64 = 0
  var isPlaybackDrained = false
  var levels = AudioLevels.silent
  var setup: AudioSetup?
  var outputs: [AudioOutput] = []
  var currentOutput: AudioOutput?
  /// The outputs chosen, in order; choosing one makes it the current one.
  private(set) var selections: [AudioOutput] = []
  private(set) var enqueued: [Data] = []
  private(set) var flushes = 0
  private(set) var resets = 0
  private(set) var isRunning = false
  private(set) var stops = 0
  private var microphone: AsyncStream<Data>.Continuation?

  func requestPermission() async -> Bool { permission }

  func start() async throws -> AsyncStream<Data> {
    if let startError { throw startError }
    let (stream, continuation) = AsyncStream.makeStream(of: Data.self)
    microphone = continuation
    isRunning = true
    return stream
  }

  func stop() async {
    microphone?.finish()
    isRunning = false
    stops += 1
  }

  func enqueue(_ pcm: Data) { enqueued.append(pcm) }
  private(set) var skipped = 0
  func skip(_ samples: Int) { skipped += samples }
  func flush() { flushes += 1 }

  func resetPlayback() {
    resets += 1
    playedSamples = 0
  }

  func select(_ output: AudioOutput) {
    selections.append(output)
    currentOutput = output
  }

  func speak() { microphone?.yield(Data(count: 960)) }
}

/// Lets main-actor tasks and the fakes' hops run.
@MainActor
func settle() async {
  for _ in 0..<5 {
    for _ in 0..<20 { await Task.yield() }
    try? await Task.sleep(for: .milliseconds(2))
  }
}

/// Advances the clock in steps, settling after each so every sleeper re-arms.
@MainActor
func advance(_ clock: ManualClock, by total: Duration, step: Duration = .milliseconds(500)) async {
  var elapsed = Duration.zero
  while elapsed < total {
    let next = min(step, total - elapsed)
    clock.advance(by: next)
    elapsed += next
    await settle()
  }
}
