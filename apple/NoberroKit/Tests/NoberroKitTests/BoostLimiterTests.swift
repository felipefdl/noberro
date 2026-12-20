import Foundation
import Testing

@testable import NoberroKit

/// The boost's gain and limiter on the decoded voice.
struct BoostLimiterTests {
  /// A sine at 24 kHz.
  static func sine(_ frequency: Double, amplitude: Float, count: Int, phase: Int = 0) -> [Float] {
    (0..<count).map { amplitude * Float(sin(2 * .pi * frequency * Double($0 + phase) / 24_000)) }
  }

  static func process(_ limiter: inout BoostLimiter, _ samples: [Float]) -> [Float] {
    var samples = samples
    samples.withUnsafeMutableBufferPointer { limiter.process($0) }
    return samples
  }

  /// The largest step between neighboring samples.
  static func largestStep(_ samples: [Float]) -> Float {
    zip(samples, samples.dropFirst()).map { abs($1 - $0) }.max() ?? 0
  }

  @Test func `off leaves the voice bit for bit as it was`() {
    var limiter = BoostLimiter()
    let input = Self.sine(440, amplitude: 1, count: 4_800) + [1, -1, 0.999_9, -0.000_01]
    #expect(Self.process(&limiter, input).map(\.bitPattern) == input.map(\.bitPattern))
  }

  @Test(arguments: [VoiceBoost.more, .most])
  func `a quiet voice is scaled by the boost's gain`(boost: VoiceBoost) {
    var limiter = BoostLimiter()
    limiter.target = boost.gain
    let input = Self.sine(440, amplitude: 0.05, count: 24_000)
    let output = Self.process(&limiter, input)
    // After the gain has eased up (100 ms is one time constant; 750 ms is seven and a half).
    for index in 18_000..<24_000 {
      #expect(abs(output[index] - input[index] * boost.gain) < 0.000_5)
    }
  }

  @Test func `full scale boosted never leaves the range`() {
    var limiter = BoostLimiter()
    limiter.target = VoiceBoost.most.gain
    let square = (0..<24_000).map { $0 / 60 % 2 == 0 ? Float(1) : -1 }
    let loud = Self.sine(220, amplitude: 1, count: 24_000)
    for output in [Self.process(&limiter, square), Self.process(&limiter, loud)] {
      #expect(output.allSatisfy { abs($0) <= 1 })
    }
  }

  @Test func `engaging and releasing are ramps, not steps`() {
    var limiter = BoostLimiter()
    limiter.target = VoiceBoost.most.gain
    // Quiet, then a loud burst the limiter must catch, then quiet again while it lets go.
    let input =
      Self.sine(440, amplitude: 0.05, count: 12_000)
      + Self.sine(440, amplitude: 0.9, count: 4_800, phase: 12_000)
      + Self.sine(440, amplitude: 0.05, count: 12_000, phase: 16_800)
    let output = Self.process(&limiter, input)
    // No neighboring samples further apart than the boosted input's own largest step.
    #expect(Self.largestStep(output) <= Self.largestStep(input) * limiter.target)
    #expect(output.allSatisfy { abs($0) <= 1 })
  }

  @Test func `changing the boost mid-stream does not click`() {
    var limiter = BoostLimiter()
    let input = Self.sine(440, amplitude: 0.2, count: 4_800)
    var output: [Float] = []
    for (block, boost) in [VoiceBoost.off, .most, .more, .off, .most].enumerated() {
      limiter.target = boost.gain
      let start = block * 960
      output += Self.process(&limiter, Array(input[start..<start + 960]))
    }
    #expect(Self.largestStep(output) <= Self.largestStep(input) * VoiceBoost.most.gain)
  }

  @Test func `turning the boost off returns to the untouched voice`() {
    var limiter = BoostLimiter()
    limiter.target = VoiceBoost.more.gain
    _ = Self.process(&limiter, Self.sine(440, amplitude: 0.2, count: 4_800))
    limiter.target = VoiceBoost.off.gain
    _ = Self.process(&limiter, Self.sine(440, amplitude: 0.2, count: 48_000))
    #expect(limiter.gain == 1)
    let input = Self.sine(440, amplitude: 1, count: 960)
    #expect(Self.process(&limiter, input).map(\.bitPattern) == input.map(\.bitPattern))
  }

  @Test func `the knee leaves the threshold continuous and stays inside full scale`() {
    let threshold = BoostLimiter.threshold
    #expect(BoostLimiter.knee(threshold) == threshold)
    #expect(abs(BoostLimiter.knee(threshold + 0.000_1) - (threshold + 0.000_1)) < 0.000_01)
    #expect(BoostLimiter.knee(10) <= 1)
    #expect(BoostLimiter.knee(-10) >= -1)
    #expect(BoostLimiter.knee(-0.5) == -0.5)
  }
}

/// The boost sits after the meters and the accounting.
struct PlaybackBoostTests {
  @Test func `the boost does not change the level or the played position`() {
    let pcm = Data(
      (0..<4_800).flatMap { index -> [UInt8] in
        let sample = Int16(sin(Double(index) * 2 * .pi * 440 / 24_000) * 3_000)
        return withUnsafeBytes(of: sample.littleEndian, Array.init)
      })
    let plain = PlaybackBuffer(cushion: 0)
    let boosted = PlaybackBuffer(cushion: 0)
    boosted.setBoost(.most)
    var plainOut = [Float](repeating: 0, count: 960)
    var boostedOut = [Float](repeating: 0, count: 960)
    for buffer in [plain, boosted] { buffer.enqueue(pcm) }
    for _ in 0..<5 {
      plainOut.withUnsafeMutableBufferPointer { plain.render(into: $0) }
      boostedOut.withUnsafeMutableBufferPointer { boosted.render(into: $0) }
      #expect(plain.level == boosted.level)
      #expect(plain.position == boosted.position)
    }
    #expect(Self.peak(boostedOut) > Self.peak(plainOut) * 3)
  }

  static func peak(_ samples: [Float]) -> Float { samples.map(abs).max() ?? 0 }
}
