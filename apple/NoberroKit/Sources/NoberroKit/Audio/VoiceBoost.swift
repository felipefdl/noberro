import Foundation

/// How much louder than the system volume the assistant's voice plays: off, about twice as loud (+6 dB), or about
/// four times (+12 dB). For a quiet speaker, such as the watch's.
public enum VoiceBoost: String, CaseIterable, Codable, Sendable {
  case off
  case more
  case most

  /// The gain on the decoded voice.
  var gain: Float {
    switch self {
    case .off: 1
    case .more: 2
    case .most: 4
    }
  }
}

/// The boost's gain with a limiter, applied to the decoded voice after it is queued and metered, so the meters and
/// the `played` accounting do not see it.
///
/// A peak follower (instant rise, 100 ms fall) sets the gain that keeps the signal below `threshold`; the applied
/// gain eases toward that, quickly down (1 ms) and slowly up (100 ms), so engaging and releasing are ramps, not
/// steps. What still overshoots in the 1 ms the gain takes to come down goes through a soft knee that bends
/// smoothly toward full scale and never reaches it. Off, with the gain back at 1, it leaves the samples untouched.
/// It allocates nothing and does not block, so it runs on the render thread.
struct BoostLimiter: Sendable {
  /// Where the soft knee starts; the limiter aims to keep the boosted voice under it.
  static let threshold: Float = 0.8
  /// Computed here rather than as statics, whose first use would initialize them on the render thread.
  private let attack = coefficient(seconds: 0.001)
  private let release = coefficient(seconds: 0.1)

  /// The gain the boost asks for.
  var target: Float = 1
  /// The gain applied to the last sample.
  private(set) var gain: Float = 1
  private var peak: Float = 0

  /// Boosts `samples` in place.
  mutating func process(_ samples: UnsafeMutableBufferPointer<Float>) {
    // Off and settled: untouched, so off is bit-identical.
    guard target != 1 || gain != 1 else { return }
    let threshold = Self.threshold
    for index in samples.indices {
      let sample = samples[index]
      let magnitude = abs(sample)
      peak = max(magnitude, peak * release.decay)
      let wanted = peak * target > threshold ? threshold / peak : target
      let rate = wanted < gain ? attack.rate : release.rate
      gain += (wanted - gain) * rate
      if target == 1, abs(gain - 1) < 0.000_1 { gain = 1 }
      samples[index] = Self.knee(sample * gain)
    }
    if target == 1, gain == 1 { peak = 0 }
  }

  /// Identity up to `threshold`, then a smooth curve toward full scale that never reaches it and never steepens.
  static func knee(_ value: Float) -> Float {
    let magnitude = abs(value)
    guard magnitude > threshold else { return value }
    let room = 1 - threshold
    let bent = threshold + room * tanh((magnitude - threshold) / room)
    return value < 0 ? -bent : bent
  }

  /// A one-pole smoother for a time constant at the playback rate: the step toward the target, and the decay.
  private static func coefficient(seconds: Double) -> (rate: Float, decay: Float) {
    let decay = Float(exp(-1 / (seconds * Double(PlaybackQueue.sampleRate))))
    return (1 - decay, decay)
  }
}
