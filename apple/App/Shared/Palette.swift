import SwiftUI
import UIKit

/// The icon's colors: pasture green and the light bars of the waveform mark.
enum Palette {
  /// The tile's green, lighter at the top.
  static let pastureTop = Color(red: 0x3a / 255, green: 0x9a / 255, blue: 0x6c / 255)
  static let pastureBottom = Color(red: 0x1d / 255, green: 0x5a / 255, blue: 0x40 / 255)
  /// The bars.
  static let bars = Color(red: 0xf3 / 255, green: 0xf1 / 255, blue: 0xe9 / 255)
  /// Green for symbols and text on the system background: 4.5:1 or more in light and dark.
  static let ink = Color(
    UIColor { traits in
      traits.userInterfaceStyle == .dark
        ? UIColor(red: 0x5c / 255, green: 0xc4 / 255, blue: 0x92 / 255, alpha: 1)
        : UIColor(red: 0x1f / 255, green: 0x64 / 255, blue: 0x46 / 255, alpha: 1)
    })

  static let tile = LinearGradient(colors: [pastureTop, pastureBottom], startPoint: .top, endPoint: .bottom)
}

/// Heights of the mark's five bars, each 0...1 of the tallest.
nonisolated struct BarHeights: Equatable, Sendable {
  var first: Double
  var second: Double
  var middle: Double
  var fourth: Double
  var fifth: Double

  /// The icon's bars: the middle one tallest.
  static let resting = BarHeights(
    first: 190.0 / 470, second: 330.0 / 470, middle: 1, fourth: 330.0 / 470, fifth: 190.0 / 470)
  /// Every bar at its least, a row of dots.
  static let flat = BarHeights(first: 0, second: 0, middle: 0, fourth: 0, fifth: 0)

  /// The resting shape scaled toward flat: `level` 0 is a row of dots, 1 the resting shape.
  static func scaled(_ level: Double) -> BarHeights {
    let level = min(max(level, 0), 1)
    let resting = Self.resting
    return BarHeights(
      first: resting.first * level, second: resting.second * level, middle: resting.middle * level,
      fourth: resting.fourth * level, fifth: resting.fifth * level)
  }

  var all: [Double] { [first, second, middle, fourth, fifth] }
}

/// The waveform mark: five rounded bars drawn at the icon's proportions.
@Animatable
nonisolated struct BarsMark: Shape {
  var first: Double
  var second: Double
  var middle: Double
  var fourth: Double
  var fifth: Double

  init(_ heights: BarHeights) {
    first = heights.first
    second = heights.second
    middle = heights.middle
    fourth = heights.fourth
    fifth = heights.fifth
  }

  func path(in rect: CGRect) -> Path {
    var path = Path()
    // The icon's proportions: bars 64 wide on a 118 step.
    let step = rect.width / (4 + 64.0 / 118)
    let width = step * 64 / 118
    for (index, level) in [first, second, middle, fourth, fifth].enumerated() {
      let height = max(width, rect.height * min(max(level, 0), 1))
      let bar = CGRect(x: rect.minX + CGFloat(index) * step, y: rect.midY - height / 2, width: width, height: height)
      path.addRoundedRect(in: bar, cornerSize: CGSize(width: width / 2, height: width / 2))
    }
    return path
  }
}
