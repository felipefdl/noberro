import SwiftUI

/// The round center of the talk screen. While ready, a filled amber disc that starts a conversation; while one is
/// open, a ring in the phase's color around a disc that swells with the level of whoever is talking, with the
/// phase's symbol at its center.
///
/// It fills the square it is given and never changes size; only its fill, glyph, and inner disc change.
struct TalkOrb: View {
  let look: TalkLook
  /// The meter's level, 0...1.
  let level: Double

  var body: some View {
    let color = Palette.color(look.status.tone)
    // The glyph and label are part of the drawing, sized by the orb rather than the text size, so they stay inside
    // it however small larger text leaves it.
    GeometryReader { proxy in
      let side = min(proxy.size.width, proxy.size.height)
      ZStack {
        if look.status.isLive {
          live(color, side: side)
        } else {
          ready(color, side: side)
        }
      }
      .frame(width: proxy.size.width, height: proxy.size.height)
    }
    .aspectRatio(1, contentMode: .fit)
    .accessibilityHidden(true)
  }
}

#Preview("Listening") {
  TalkOrb(
    look: TalkLook(status: TalkStatus(.active(.listening)), isLuminanceReduced: false, reduceMotion: false), level: 0.6
  )
  .padding()
}

#Preview("Ready") {
  TalkOrb(look: TalkLook(status: TalkStatus(.idle), isLuminanceReduced: false, reduceMotion: false), level: 0)
    .padding()
}
