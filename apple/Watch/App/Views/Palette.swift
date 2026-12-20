import SwiftUI

/// The watch's colors. Each is light enough on black for text and glyphs (contrast above 7:1), and the talk
/// orb's dark glyph on the ready color stays above 7:1 too.
enum Palette {
  /// Ready to talk: a warm amber.
  static let ready = Color(red: 1.0, green: 0.73, blue: 0.33)
  /// Opening or resuming: a neutral gray.
  static let waiting = Color(red: 0.68, green: 0.70, blue: 0.73)
  static let listening = Color(red: 0.40, green: 0.88, blue: 0.76)
  static let thinking = Color(red: 0.76, green: 0.69, blue: 1.0)
  static let speaking = Color(red: 0.52, green: 0.79, blue: 1.0)
  /// The glyph on a filled orb.
  static let onFill = Color.black

  static func color(_ tone: TalkStatus.Tone) -> Color {
    switch tone {
    case .ready: ready
    case .waiting: waiting
    case .listening: listening
    case .thinking: thinking
    case .speaking: speaking
    }
  }
}
