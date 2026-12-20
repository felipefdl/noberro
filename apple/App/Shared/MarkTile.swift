import SwiftUI

/// The icon: the green tile with the waveform bars, at any size.
struct MarkTile: View {
  var heights: BarHeights
  var barOpacity = 1.0

  var body: some View {
    GeometryReader { proxy in
      let side = min(proxy.size.width, proxy.size.height)
      // The icon's grid: bars span 536 and stand up to 470 of the 824-unit tile.
      RoundedRectangle(cornerRadius: side * 185 / 824, style: .continuous)
        .fill(Palette.tile)
        .overlay {
          BarsMark(heights)
            .fill(Palette.bars.opacity(barOpacity))
            .frame(width: side * 536 / 824, height: side * 470 / 824)
        }
        .frame(width: side, height: side)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
  }
}
