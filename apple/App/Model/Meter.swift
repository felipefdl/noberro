import Foundation
import NoberroKit

/// How the waveform mark shows the conversation: bar heights and their opacity for a moment.
enum Meter {
  struct Display: Equatable {
    var heights: BarHeights
    var opacity: Double
  }

  /// - Parameters:
  ///   - time: Seconds on any steady clock, for the waiting and thinking motion.
  ///   - reduceMotion: Keep the bars still and show the level through opacity instead.
  static func display(
    state: ConversationState, isMuted: Bool, levels: AudioLevels, time: TimeInterval, reduceMotion: Bool
  ) -> Display {
    switch state {
    case .idle, .ended:
      return Display(heights: .resting, opacity: 1)
    case .connecting, .reconnecting, .active(.connecting), .active(.reconnecting):
      if reduceMotion { return Display(heights: .scaled(0.4), opacity: 0.7) }
      return Display(heights: .scaled(0.35 + 0.15 * sin(time * 3)), opacity: 0.8)
    case .active(.listening):
      if isMuted { return Display(heights: .flat, opacity: 0.5) }
      return level(Double(levels.input), reduceMotion: reduceMotion)
    case .active(.speaking):
      return level(Double(levels.output), reduceMotion: reduceMotion)
    case .active(.thinking):
      if reduceMotion { return Display(heights: .flat, opacity: 0.8) }
      let wave = (0..<5).map { index in 0.1 + 0.2 * (0.5 + 0.5 * sin(time * 4 - Double(index) * 0.8)) }
      return Display(
        heights: BarHeights(first: wave[0], second: wave[1], middle: wave[2], fourth: wave[3], fifth: wave[4]),
        opacity: 1)
    }
  }

  /// Whether the mark moves on its own, without new levels.
  static func isWaving(_ state: ConversationState) -> Bool {
    switch state {
    case .connecting, .reconnecting, .active(.connecting), .active(.reconnecting), .active(.thinking): true
    default: false
    }
  }

  private static func level(_ level: Double, reduceMotion: Bool) -> Display {
    let level = min(max(level, 0), 1)
    if reduceMotion { return Display(heights: .resting, opacity: 0.45 + 0.55 * level) }
    return Display(heights: .scaled(0.3 + 0.7 * level), opacity: 1)
  }
}
