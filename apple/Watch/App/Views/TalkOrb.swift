import SwiftUI

/// The round center of the talk screen: a filled amber disc while ready, and while a conversation is open a ring
/// in the phase's color whose inner disc swells with the level of whoever is talking.
///
/// It fills the square it is given and never changes size; only its fill, glyph, and inner disc change.
struct TalkOrb: View {
  let status: TalkStatus
  /// The meter's level, 0...1.
  let level: Double

  @Environment(\.isLuminanceReduced) private var isLuminanceReduced
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let color = Palette.color(status.tone)
    ZStack {
      if status.isLive {
        Circle()
          .fill(color.opacity(isLuminanceReduced ? 0.12 : 0.22))
          .scaleEffect(isLuminanceReduced ? 0.6 : 0.6 + 0.4 * level)
          .animation(reduceMotion ? nil : .linear(duration: 0.1), value: level)
        Circle()
          .strokeBorder(color.opacity(isLuminanceReduced ? 0.6 : 1), lineWidth: 4)
        Image(systemName: status.symbol)
          .font(.title2)
          .foregroundStyle(color)
          .contentTransition(.symbolEffect(.replace))
      } else if isLuminanceReduced {
        Circle()
          .strokeBorder(color.opacity(0.6), lineWidth: 4)
        Image(systemName: status.symbol)
          .font(.title2)
          .foregroundStyle(color.opacity(0.8))
      } else {
        Circle()
          .fill(color)
        VStack(spacing: 2) {
          Image(systemName: status.symbol)
            .font(.title2)
          Text(status.title)
            .font(.headline)
        }
        .foregroundStyle(Palette.onFill)
      }
    }
    .aspectRatio(1, contentMode: .fit)
    .accessibilityHidden(true)
  }
}

#Preview("Listening") {
  TalkOrb(status: TalkStatus(.active(.listening)), level: 0.6)
    .padding()
}

#Preview("Ready") {
  TalkOrb(status: TalkStatus(.idle), level: 0)
    .padding()
}
