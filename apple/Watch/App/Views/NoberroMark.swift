import SwiftUI

/// The app's mark, as on its icon: five bars on the green gradient, in the watch's round form. Drawn from the
/// icon's 1024-point artwork (`Watch/AppIcon.icon/Assets/bars.svg`), so it scales without an image asset.
struct NoberroMark: View {
  /// Bar centers and heights on the 1024-point canvas; every bar is 79.5 wide with round ends.
  private static let bars: [(x: Double, height: Double)] = [
    (218.75, 236.1), (365.35, 410.1), (511.95, 584.1), (658.65, 410.1), (805.25, 236.1),
  ]
  private static let barWidth = 79.5
  private static let top = Color(red: 0.227, green: 0.604, blue: 0.424)
  private static let bottom = Color(red: 0.114, green: 0.353, blue: 0.251)
  private static let bar = Color(red: 0.953, green: 0.945, blue: 0.914)

  var body: some View {
    Canvas { context, size in
      let scale = min(size.width, size.height) / 1024
      for bar in Self.bars {
        let rect = CGRect(
          x: (bar.x - Self.barWidth / 2) * scale, y: (512 - bar.height / 2) * scale,
          width: Self.barWidth * scale, height: bar.height * scale)
        context.fill(Path(roundedRect: rect, cornerRadius: Self.barWidth / 2 * scale), with: .color(Self.bar))
      }
    }
    .background { Circle().fill(LinearGradient(colors: [Self.top, Self.bottom], startPoint: .top, endPoint: .bottom)) }
    .aspectRatio(1, contentMode: .fit)
    .accessibilityHidden(true)
  }
}

#Preview {
  NoberroMark()
    .frame(width: 60)
}
