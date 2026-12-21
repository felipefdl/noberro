import Foundation

/// What became of the microphone audio handed to a talk stream.
struct UplinkStatistics: Equatable, Sendable {
  /// Frames handed to the writer.
  var queued = 0
  /// Frames encoded and written to the stream.
  var sent = 0
  /// Frames dropped, oldest first, because more than the limit waited.
  var dropped = 0
  /// The most frames that waited at once.
  var mostWaiting = 0
}

/// Writes the request body on its own thread: messages in order, and the microphone encoded to Opus as each frame's
/// turn comes. A bound stream pair blocks its writer while URLSession has not read enough, which must not happen
/// on the audio thread or a Swift concurrency thread, so writes only queue.
///
/// On a link too slow for the microphone, unsent audio never waits for more than half a second: at most
/// `audioLimit` frames (0.32 s) wait here, the oldest dropped first, and the stream buffer of `bufferSize` bytes holds
/// about another 0.15 s at 24 kbit/s. Messages are never dropped.
final class BodyWriter: @unchecked Sendable {
  static let bufferSize = 512
  static let audioLimit = 16

  private enum Outgoing {
    /// A whole frame, ready to write.
    case frame(Data)
    /// 20 ms of microphone PCM, encoded when written.
    case audio(Data)
  }

  // Everything below is guarded by `condition`, except `output` and `encoder`, which only the writer thread uses.
  private let condition = NSCondition()
  private let output: OutputStream
  private let encoder: OpusEncoder?
  private let audioLimit: Int
  private var pending: [Outgoing] = []
  private var waitingAudio = 0
  private var finished = false
  private var stats = UplinkStatistics()

  init(output: OutputStream, encoder: OpusEncoder?, audioLimit: Int = BodyWriter.audioLimit) {
    self.output = output
    self.encoder = encoder
    self.audioLimit = audioLimit
    let thread = Thread { [self] in run() }
    thread.name = "noberro.talk-body"
    thread.qualityOfService = .userInitiated
    thread.start()
  }

  /// Queues a whole frame.
  func write(_ frame: Data) {
    enqueue(.frame(frame))
  }

  /// Queues 20 ms of microphone PCM (480 little-endian samples), dropping the oldest waiting audio past the limit.
  func writeAudio(_ pcm: Data) {
    enqueue(.audio(pcm))
  }

  var statistics: UplinkStatistics {
    condition.lock()
    defer { condition.unlock() }
    return stats
  }

  /// Stops writing; anything still queued is dropped and the body ends.
  func finish() {
    condition.lock()
    defer { condition.unlock() }
    finished = true
    pending.removeAll()
    waitingAudio = 0
    condition.signal()
  }

  private func enqueue(_ item: Outgoing) {
    condition.lock()
    defer { condition.unlock() }
    guard !finished else { return }
    pending.append(item)
    if case .audio = item {
      stats.queued += 1
      waitingAudio += 1
      if waitingAudio > audioLimit,
        let oldest = pending.firstIndex(where: { if case .audio = $0 { true } else { false } })
      {
        pending.remove(at: oldest)
        waitingAudio -= 1
        stats.dropped += 1
      }
      stats.mostWaiting = max(stats.mostWaiting, waitingAudio)
    }
    condition.signal()
  }

  private func run() {
    output.open()
    defer { output.close() }
    while let item = next() {
      let frame: Data
      switch item {
      case .frame(let data):
        frame = data
      case .audio(let pcm):
        guard let encoder, let packet = try? encoder.encode(pcm) else {
          count { $0.dropped += 1 }
          continue
        }
        frame = Frame.audio(packet).encoded
      }
      guard write(frame) else {
        finish()
        return
      }
      if case .audio = item { count { $0.sent += 1 } }
    }
  }

  /// Waits for the next item; nil once finished.
  private func next() -> Outgoing? {
    condition.lock()
    defer { condition.unlock() }
    while pending.isEmpty && !finished { condition.wait() }
    guard !finished else { return nil }
    let item = pending.removeFirst()
    if case .audio = item { waitingAudio -= 1 }
    return item
  }

  private func count(_ update: (inout UplinkStatistics) -> Void) {
    condition.lock()
    defer { condition.unlock() }
    update(&stats)
  }

  private func write(_ chunk: Data) -> Bool {
    chunk.withUnsafeBytes { raw in
      guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return true }
      var offset = 0
      while offset < raw.count {
        let written = output.write(base + offset, maxLength: raw.count - offset)
        guard written > 0 else { return false }
        offset += written
      }
      return true
    }
  }
}
