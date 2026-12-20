import SwiftUI

/// The watch's colors. Each is light enough on black for text and glyphs (contrast above 7:1), on the talk screen's
/// tinted background too, and the talk orb's dark glyph on the ready color stays above 7:1 as well.
enum Palette {
  /// An sRGB color as plain numbers, so its contrast can be checked.
  struct RGB: Equatable {
    let red: Double
    let green: Double
    let blue: Double

    static let black = RGB(red: 0, green: 0, blue: 0)

    var color: Color { Color(red: red, green: green, blue: blue) }

    /// WCAG 2.1 relative luminance.
    var luminance: Double {
      func linear(_ value: Double) -> Double {
        value <= 0.040_45 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
      }
      return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    /// WCAG 2.1 contrast ratio with another color, 1...21.
    func contrast(with other: RGB) -> Double {
      let (light, dark) = luminance > other.luminance ? (luminance, other.luminance) : (other.luminance, luminance)
      return (light + 0.05) / (dark + 0.05)
    }

    /// This color at `opacity` over black.
    func overBlack(_ opacity: Double) -> RGB {
      RGB(red: red * opacity, green: green * opacity, blue: blue * opacity)
    }
  }

  static func rgb(_ tone: TalkStatus.Tone) -> RGB {
    switch tone {
    // Ready to talk: a warm amber.
    case .ready: RGB(red: 1.0, green: 0.73, blue: 0.33)
    // Opening or resuming: a neutral gray.
    case .waiting: RGB(red: 0.68, green: 0.70, blue: 0.73)
    case .listening: RGB(red: 0.40, green: 0.88, blue: 0.76)
    case .thinking: RGB(red: 0.76, green: 0.69, blue: 1.0)
    case .speaking: RGB(red: 0.52, green: 0.79, blue: 1.0)
    }
  }

  static func color(_ tone: TalkStatus.Tone) -> Color { rgb(tone).color }

  static let ready = color(.ready)
  /// The glyph and text on a filled orb.
  static let onFill = Color.black
  /// Ending a conversation, as the system's end call.
  static let end = Color.red
}
