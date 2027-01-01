import Foundation
import Security
import Synchronization
import Testing

@testable import NoberroKit

/// The `noberro-remote` loopback listener (`cargo build -p noberro-remote --example loopback`): the production
/// listener over a scripted conversation, started as a child process for one test.
@MainActor
final class LoopbackListener {
  /// The built example, or nil when it has not been built. `NOBERRO_LOOPBACK` overrides the path.
  nonisolated static let executable: URL? = {
    if let path = ProcessInfo.processInfo.environment["NOBERRO_LOOPBACK"] { return URL(filePath: path) }
    var directory = URL(filePath: #filePath).deletingLastPathComponent()
    while directory.path != "/" {
      if FileManager.default.fileExists(atPath: directory.appending(path: "Cargo.toml").path) {
        let binary = directory.appending(path: "target/debug/examples/loopback")
        return FileManager.default.isExecutableFile(atPath: binary.path) ? binary : nil
      }
      directory.deleteLastPathComponent()
    }
    return nil
  }()

  nonisolated static let skipReason: Comment =
    "The loopback listener is not built: run `cargo build -p noberro-remote --example loopback` (`just apple-test` does)"

  /// The offer printed at start.
  let firstOffer: String
  private let process: Process
  private let input: FileHandle
  private var lines: AsyncStream<String>.Iterator

  init(arguments: [String] = []) async throws {
    let executable = try #require(Self.executable, Self.skipReason)
    let process = Process()
    process.executableURL = executable
    process.arguments = arguments
    let stdin = Pipe()
    let stdout = Pipe()
    process.standardInput = stdin
    process.standardOutput = stdout
    process.standardError = FileHandle.nullDevice
    try process.run()

    let (stream, continuation) = AsyncStream.makeStream(of: String.self)
    // A readability handler, not `bytes.lines`: blocking reads must stay off the cooperative thread pool, which
    // URLSession's async delegate calls need.
    let buffer = Mutex(Data())
    stdout.fileHandleForReading.readabilityHandler = { handle in
      let chunk = handle.availableData
      guard !chunk.isEmpty else {
        handle.readabilityHandler = nil
        continuation.finish()
        return
      }
      let lines = buffer.withLock { buffer in
        buffer.append(chunk)
        var lines: [String] = []
        while let newline = buffer.firstIndex(of: 0x0A) {
          lines.append(String(decoding: buffer[buffer.startIndex..<newline], as: UTF8.self))
          buffer.removeSubrange(buffer.startIndex...newline)
        }
        return lines
      }
      for line in lines { continuation.yield(line) }
    }
    var iterator = stream.makeAsyncIterator()
    let line = await iterator.next(isolation: #isolation)
    self.process = process
    self.input = stdin.fileHandleForWriting
    self.lines = iterator
    self.firstOffer = try Self.offer(in: try #require(line, "the loopback listener exited before its offer"))
  }

  isolated deinit {
    process.terminate()
  }

  /// A fresh pairing offer.
  func newOffer() async throws -> String {
    try send("pair")
    var iterator = lines
    let line = await iterator.next(isolation: #isolation)
    lines = iterator
    return try Self.offer(in: try #require(line, "the loopback listener exited"))
  }

  /// Ends the open conversation as a spoken farewell would.
  func endConversation() throws {
    try send("end")
  }

  private func send(_ command: String) throws {
    try input.write(contentsOf: Data("\(command)\n".utf8))
  }

  private static func offer(in line: String) throws -> String {
    let object = try #require(try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any])
    return try #require(object["uri"] as? String)
  }
}

/// The real transport, recording every event the computer sends and every message the device sends.
final class RecordingTransport: TalkTransport {
  private let inner: URLSessionTalkTransport
  private let record = Mutex(Record())

  private struct Record {
    var received: [TalkEvent] = []
    var sent: [DeviceMessage] = []
    var opened: [PairedLink.ID] = []
    var channel: RecordingChannel?
  }

  init(store: any PairingStore) {
    inner = URLSessionTalkTransport(store: store)
  }

  /// Messages from the computer, without pings.
  var messages: [ServerMessage] {
    record.withLock {
      $0.received.compactMap {
        if case .message(let message) = $0, message != .ping { message } else { nil }
      }
    }
  }

  /// Samples of audio from the computer.
  var audioSamples: Int {
    record.withLock {
      $0.received.reduce(0) { total, event in
        if case .audio(let pcm) = event { total + pcm.count / 2 } else { total }
      }
    }
  }

  var sent: [DeviceMessage] { record.withLock { $0.sent } }
  /// The computer of every stream that opened, in order.
  var opened: [PairedLink.ID] { record.withLock { $0.opened } }

  /// The open stream's microphone statistics.
  var uplink: UplinkStatistics? { record.withLock { $0.channel }?.uplink }

  /// Drops the open stream without `end`, as a lost network would.
  func dropStream() {
    record.withLock { $0.channel }?.close()
  }

  func connect(_ start: HelloStart, surface: StreamSurface, to computer: PairedLink.ID) async throws -> any TalkChannel
  {
    record.withLock { $0.sent.append(.hello(start, surface: surface)) }
    let channel = RecordingChannel(try await inner.connect(start, surface: surface, to: computer), transport: self)
    record.withLock {
      $0.opened.append(computer)
      $0.channel = channel
    }
    return channel
  }

  fileprivate func received(_ event: TalkEvent) { record.withLock { $0.received.append(event) } }
  fileprivate func sent(_ message: DeviceMessage) { record.withLock { $0.sent.append(message) } }
}

final class RecordingChannel: TalkChannel {
  let events: AsyncThrowingStream<TalkEvent, any Error>
  var route: ConnectionRoute? { inner.route }
  private let inner: any TalkChannel
  private let transport: RecordingTransport

  fileprivate init(_ inner: any TalkChannel, transport: RecordingTransport) {
    self.inner = inner
    self.transport = transport
    let (events, continuation) = AsyncThrowingStream.makeStream(of: TalkEvent.self, throwing: (any Error).self)
    self.events = events
    Task {
      do {
        for try await event in inner.events {
          transport.received(event)
          continuation.yield(event)
        }
        continuation.finish()
      } catch {
        continuation.finish(throwing: error)
      }
    }
  }

  func send(_ message: DeviceMessage) {
    transport.sent(message)
    inner.send(message)
  }

  func sendAudio(_ pcm: Data) { inner.sendAudio(pcm) }
  var uplink: UplinkStatistics? { (inner as? TalkStream)?.uplink }
  func close() { inner.close() }
}

/// Audio without hardware: the test speaks PCM into the microphone; received audio plays at once.
@MainActor
final class ScriptedAudio: ConversationAudio {
  private var microphone: AsyncStream<Data>.Continuation?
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
  func enqueue(_ pcm: Data) { playedSamples += UInt64(pcm.count / 2) }
  func skip(_ samples: Int) { playedSamples += UInt64(samples) }
  func flush() {}
  func resetPlayback() { playedSamples = 0 }

  /// Sends `seconds` of a quiet tone as 20 ms frames, at the pace a microphone delivers them.
  func speak(seconds: Int) async {
    let clock = ContinuousClock()
    let start = clock.now
    for frame in 0..<(seconds * 50) {
      try? await clock.sleep(until: start + .milliseconds(20 * frame))
      var pcm = Data(capacity: 960)
      for index in 0..<480 {
        let sample = Int16(sin(Double(frame * 480 + index) * 2 * .pi * 220 / 24_000) * 2_000)
        withUnsafeBytes(of: sample.littleEndian) { pcm.append(contentsOf: $0) }
      }
      microphone?.yield(pcm)
    }
  }
}

/// Waits for a condition on the main actor, failing the test after `timeout`.
@MainActor
func eventually(
  _ what: Comment, timeout: Duration = .seconds(10), sourceLocation: SourceLocation = #_sourceLocation,
  _ condition: () -> Bool
) async throws {
  let clock = ContinuousClock()
  let deadline = clock.now + timeout
  while !condition() {
    try #require(clock.now < deadline, "timed out waiting for \(what)", sourceLocation: sourceLocation)
    try await Task.sleep(for: .milliseconds(10))
  }
}
