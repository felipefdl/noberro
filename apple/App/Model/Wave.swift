import Foundation
import NoberroKit

/// The talk screen's background: a 3 by 3 mesh of pasture greens laid lightly over the system background. It drifts
/// slowly while a conversation is open, takes a hue for each phase, and moves a little more with the voice. It holds
/// still when no conversation is open and under Reduce Motion.
enum Wave {
  /// A mesh color: sRGB components and the opacity it is laid over the system background with.
  struct Tint: Equatable {
    var red: Double
    var green: Double
    var blue: Double
    var opacity: Double
  }

  struct Frame: Equatable {
    /// Nine points, row by row from the top leading corner, each 0...1 of the screen.
    var points: [SIMD2<Float>]
    /// The color at each point.
    var colors: [Tint]
  }

  /// What the background shows: no conversation, or a conversation's phase.
  enum Mood: Equatable {
    case resting, connecting, listening, thinking, speaking, muted
  }

  /// The last change of mood, for the cross-fade to the new one.
  struct Change: Equatable {
    var from: Mood
    var to: Mood
    /// When it changed, in seconds on the clock `frame` gets its time from.
    var start: TimeInterval
  }

  /// How long a change of mood fades, in seconds.
  static let fade = 1.2
  /// The most opacity a tint gets in light mode; dark mode allows twice as much. Either keeps the system's labels at
  /// 90% or more of their contrast on the plain background.
  static let lightOpacity = 0.12

  static func mood(_ state: ConversationState, isMuted: Bool) -> Mood {
    switch state {
    case .idle, .ended: .resting
    case .connecting, .reconnecting, .active(.connecting), .active(.reconnecting): .connecting
    case .active(.listening): isMuted ? .muted : .listening
    case .active(.thinking): .thinking
    case .active(.speaking): .speaking
    }
  }

  /// Whether the background moves on its own: while a conversation is open, unless motion is reduced.
  static func isMoving(_ mood: Mood, reduceMotion: Bool) -> Bool {
    mood != .resting && !reduceMotion
  }

  /// - Parameters:
  ///   - change: The last change of mood; it fades in over `fade` seconds unless motion is reduced. One that has not
  ///     reached `mood` yet starts now. A change back to resting shows at once: the background stops moving there, so
  ///     the view animates it.
  ///   - levels: The voice moves it a little: the microphone while listening, the speaker while speaking.
  ///   - time: Seconds on any steady clock.
  ///   - increaseContrast: The person asked for more contrast: the tints are half as strong.
  static func frame(
    mood: Mood, change: Change, levels: AudioLevels, time: TimeInterval, isDark: Bool, increaseContrast: Bool,
    reduceMotion: Bool
  ) -> Frame {
    let change = change.to == mood ? change : Change(from: change.to, to: mood, start: time)
    let progress: Double
    if mood == .resting || reduceMotion {
      progress = 1
    } else {
      let linear = min(max((time - change.start) / fade, 0), 1)
      progress = linear * linear * (3 - 2 * linear)
    }
    let previous = mood == .resting ? mood : change.from
    let strength = lightOpacity * (isDark ? 2 : 1) * (increaseContrast ? 0.5 : 1)
    let colors = zip(tints(previous, strength: strength), tints(mood, strength: strength)).map {
      blend($0, $1, progress)
    }
    let motion = reduceMotion ? 0 : motion(previous) + (motion(mood) - motion(previous)) * progress
    return Frame(points: points(motion: motion, level: level(mood, levels), time: time), colors: colors)
  }

  /// The level that moves the background, 0...1.
  private static func level(_ mood: Mood, _ levels: AudioLevels) -> Double {
    let level =
      switch mood {
      case .listening: levels.input
      case .speaking: levels.output
      case .resting, .connecting, .thinking, .muted: Float(0)
      }
    return Double(min(max(level, 0), 1))
  }

  // MARK: Colors

  /// Each mood's light and deep green, the pasture greens with a small turn of hue.
  private static func hues(_ mood: Mood) -> (light: Tint, deep: Tint) {
    switch mood {
    case .resting: (rgb(0x3a, 0x9a, 0x6c), rgb(0x1d, 0x5a, 0x40))
    case .connecting: (rgb(0x3a, 0x94, 0x8c), rgb(0x1d, 0x55, 0x5a))
    case .listening: (rgb(0x48, 0xa8, 0x6e), rgb(0x22, 0x64, 0x44))
    case .thinking: (rgb(0x3a, 0x86, 0x9a), rgb(0x1d, 0x4c, 0x5e))
    case .speaking: (rgb(0x6c, 0xa8, 0x4c), rgb(0x3a, 0x62, 0x2a))
    case .muted: (rgb(0x7a, 0x8c, 0x80), rgb(0x45, 0x52, 0x4a))
    }
  }

  /// Light above, deep below, strongest at the bottom corners.
  private static let layout: [(deep: Bool, weight: Double)] = [
    (false, 0.5), (false, 0.25), (false, 0.6),
    (true, 0.35), (false, 0.7), (true, 0.4),
    (true, 0.9), (true, 0.6), (true, 1),
  ]

  private static func tints(_ mood: Mood, strength: Double) -> [Tint] {
    let (light, deep) = hues(mood)
    return layout.map { cell in
      var tint = cell.deep ? deep : light
      tint.opacity = strength * cell.weight
      return tint
    }
  }

  private static func rgb(_ red: Int, _ green: Int, _ blue: Int) -> Tint {
    Tint(red: Double(red) / 255, green: Double(green) / 255, blue: Double(blue) / 255, opacity: 1)
  }

  private static func blend(_ from: Tint, _ to: Tint, _ progress: Double) -> Tint {
    func mix(_ start: Double, _ end: Double) -> Double { start + (end - start) * progress }
    return Tint(
      red: mix(from.red, to.red), green: mix(from.green, to.green), blue: mix(from.blue, to.blue),
      opacity: mix(from.opacity, to.opacity))
  }

  // MARK: Motion

  /// How far each mood moves, 0...1: still at rest, calmer while muted.
  private static func motion(_ mood: Mood) -> Double {
    switch mood {
    case .resting: 0
    case .muted: 0.5
    case .connecting, .listening, .thinking, .speaking: 1
    }
  }

  /// One slow turn about every 18 s.
  private static let speed = 0.35

  /// The corners stay put, the edge points slide along their edges, and the middle wanders; the voice adds a little.
  private static func points(motion: Double, level: Double, time: TimeInterval) -> [SIMD2<Float>] {
    let reach = 0.06 * motion
    let angle = time * speed
    func wave(_ offset: Double) -> Double { reach * sin(angle + offset) }
    let nudge = 0.012 * motion * level * sin(angle * 3)
    let center = SIMD2(0.5 + 1.5 * wave(0.5) + nudge, 0.5 + 1.5 * reach * cos(angle * 0.9) + nudge)
    let grid: [SIMD2<Double>] = [
      SIMD2(0, 0), SIMD2(0.5 + wave(0), 0), SIMD2(1, 0),
      SIMD2(0, 0.5 + wave(1)), center, SIMD2(1, 0.5 + wave(3)),
      SIMD2(0, 1), SIMD2(0.5 + wave(2), 1), SIMD2(1, 1),
    ]
    return grid.map { SIMD2<Float>(Float($0.x), Float($0.y)) }
  }
}
