import Foundation

/// The assistant's voice waiting to play, with a small fixed cushion against network jitter and exact accounting
/// of what has played.
///
/// After the queue runs dry, playback holds until `cushion` samples are queued, or until it has waited as long as
/// the cushion lasts, so the tail of an utterance never waits for audio that is not coming. Where playback stops
/// because the queue ran dry, the last 2 ms fade out, and where it starts again they fade in, so an underrun on a slow
/// link is a short gap rather than a click. `position` counts every sample of this stream that played, was dropped
/// by a flush, or was skipped because its packet did not decode, which is what `played` reports.
struct PlaybackQueue: Sendable {
  /// 24,000 samples a second.
  static let sampleRate = 24_000
  /// 60 ms.
  static let defaultCushion = 1_440
  /// 2 ms.
  static let fadeSamples = 48

  let cushion: Int
  /// Samples played, flushed, or skipped since the stream started.
  private(set) var position: UInt64 = 0
  /// The output level of the last render, 0...1.
  private(set) var level: Float = 0

  private var samples: [Int16] = []
  private var head = 0
  private var isPlaying = false
  private var waited = 0
  /// Samples taken from the queue and samples put in it since the stream started.
  private var consumed: UInt64 = 0
  private var enqueued: UInt64 = 0
  /// Skipped samples, counted when playback reaches the point in the stream where their packet was.
  private var skips: [(at: UInt64, count: Int)] = []

  init(cushion: Int = defaultCushion) {
    self.cushion = cushion
  }

  /// Samples waiting to play.
  var queued: Int { samples.count - head }

  /// Everything received has played.
  var isDrained: Bool { queued == 0 }

  /// Queues little-endian PCM16. A trailing odd byte is ignored.
  mutating func enqueue(_ pcm: Data) {
    compact()
    let count = pcm.count / 2
    samples.reserveCapacity(samples.count + count)
    pcm.withUnsafeBytes { raw in
      for index in 0..<count {
        samples.append(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: index * 2, as: Int16.self)))
      }
    }
    enqueued += UInt64(count)
  }

  /// Accounts for a packet that did not decode, in its place in the stream.
  mutating func skip(_ count: Int) {
    guard count > 0 else { return }
    if enqueued == consumed {
      position += UInt64(count)
    } else {
      skips.append((enqueued, count))
    }
  }

  /// Fills `output` with the next samples as floats in -1...1, silence where there is nothing to play. Returns how
  /// many queued samples it played. Allocates nothing, so it is safe on the render thread.
  mutating func render(into output: UnsafeMutableBufferPointer<Float>) -> Int {
    let frames = output.count
    let resuming = !isPlaying
    if resuming {
      guard queued > 0 && (queued >= cushion || waited >= cushion) else {
        waited = queued > 0 ? waited + frames : 0
        output.update(repeating: 0)
        level = 0
        return 0
      }
      isPlaying = true
    }
    let played = min(frames, queued)
    for index in 0..<played {
      output[index] = Float(samples[head + index]) / 32_768
    }
    if played < frames {
      output.extracting(played..<frames).update(repeating: 0)
    }
    if resuming {
      let length = min(Self.fadeSamples, played)
      for index in 0..<length { output[index] *= Float(index) / Float(length) }
    }
    head += played
    consumed += UInt64(played)
    position += UInt64(played)
    while let first = skips.first, first.at <= consumed {
      position += UInt64(first.count)
      skips.removeFirst()
    }
    if queued == 0 {
      let length = min(Self.fadeSamples, played)
      for step in 0..<length { output[played - length + step] *= Float(length - 1 - step) / Float(length) }
      isPlaying = false
      waited = 0
    }
    var sum: Float = 0
    for index in 0..<frames { sum += output[index] * output[index] }
    level = AudioLevels.normalized(rms: frames > 0 ? (sum / Float(frames)).squareRoot() : 0)
    return played
  }

  /// Drops every queued sample now; they, and any skipped samples not yet reached, count as played.
  mutating func flush() {
    position += UInt64(queued) + skips.reduce(0) { $0 + UInt64($1.count) }
    consumed = enqueued
    clear()
  }

  /// Starts a new stream's accounting: the queue empties and the position returns to zero.
  mutating func reset() {
    position = 0
    consumed = 0
    enqueued = 0
    clear()
  }

  private mutating func clear() {
    samples.removeAll(keepingCapacity: true)
    head = 0
    skips.removeAll(keepingCapacity: true)
    isPlaying = false
    waited = 0
    level = 0
  }

  /// Drops played samples from the front; only on the enqueue side, never while rendering.
  private mutating func compact() {
    if head == samples.count {
      samples.removeAll(keepingCapacity: true)
      head = 0
    } else if head >= 4_096 {
      samples.removeFirst(head)
      head = 0
    }
  }
}

/// Microphone and speaker levels for meters, each 0...1.
public struct AudioLevels: Equatable, Sendable {
  public var input: Float
  public var output: Float

  public init(input: Float = 0, output: Float = 0) {
    self.input = input
    self.output = output
  }

  public static let silent = AudioLevels()

  /// Maps an RMS amplitude to 0...1 over the -60...0 dBFS range.
  static func normalized(rms: Float) -> Float {
    guard rms > 0 else { return 0 }
    let decibels = 20 * log10(rms)
    return min(max((decibels + 60) / 60, 0), 1)
  }
}
