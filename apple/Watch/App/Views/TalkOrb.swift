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

  private func live(_ color: Color, side: Double) -> some View {
    let meter = look.meter(level)
    return ZStack {
      Circle()
        .fill(
          EllipticalGradient(
            colors: [color.opacity(meter.fill), color.opacity(meter.fill * 0.4)], endRadiusFraction: 0.5)
        )
        .scaleEffect(meter.scale)
      Circle()
        .strokeBorder(color.opacity(look.emphasis), lineWidth: 3)
        .shadow(color: color.opacity(0.6 * meter.glow), radius: 8)
      glyph
        .font(.system(size: side * 0.32, weight: .semibold))
        .foregroundStyle(color.opacity(look.emphasis))
        .animation(look.animates ? .smooth : nil, value: look.status.symbol)
    }
    .animation(look.animates ? .linear(duration: 0.1) : nil, value: meter)
  }

  @ContentBuilder
  private func ready(_ color: Color, side: Double) -> some View {
    if look.isLuminanceReduced {
      Circle()
        .strokeBorder(color.opacity(look.emphasis), lineWidth: 3)
      label(side: side)
        .foregroundStyle(color.opacity(look.emphasis))
    } else {
      Circle()
        .fill(color.gradient)
      label(side: side)
        .foregroundStyle(Palette.onFill)
    }
  }

  private func label(side: Double) -> some View {
    VStack(spacing: side * 0.02) {
      glyph
        .font(.system(size: side * 0.28, weight: .semibold))
      Text(look.status.title)
        .font(.system(size: side * 0.2, weight: .semibold, design: .rounded))
    }
  }

  /// Give each motion its own image identity. Otherwise the reconnect arrow finishes its rotation on the
  /// microphone when SwiftUI replaces the symbol.
  @ContentBuilder
  private var glyph: some View {
    let image = Image(systemName: look.status.symbol)
    switch look.symbolMotion {
    case .still:
      image.contentTransition(.symbolEffect(.replace))
    case .progress:
      image.symbolEffect(.variableColor.iterative, options: .repeat(.continuous))
    case .rotate:
      image.symbolEffect(.rotate, options: .repeat(.continuous))
    case .breathe:
      image.symbolEffect(.breathe, options: .repeat(.continuous))
    }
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
