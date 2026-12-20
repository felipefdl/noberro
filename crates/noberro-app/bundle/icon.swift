// Draws the app icon from vector shapes into an .iconset folder: a green rounded square with five light bars, the
// same waveform as the menu bar glyph. Usage: swift icon.swift <out.iconset>
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let out = URL(fileURLWithPath: CommandLine.arguments.dropFirst().first ?? "AppIcon.iconset")
try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
  CGColor(
    srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255,
    blue: CGFloat(hex & 0xff) / 255, alpha: alpha)
}

/// Draws the icon on a 1024-unit canvas scaled to `pixels`.
func render(_ pixels: Int) -> CGImage? {
  guard
    let context = CGContext(
      data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
      space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
  else { return nil }
  let scale = CGFloat(pixels) / 1024
  context.scaleBy(x: scale, y: scale)

  // The macOS icon grid: an 824-unit rounded square, centered, with a soft drop shadow.
  let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
  let shape = CGPath(roundedRect: tile, cornerWidth: 185, cornerHeight: 185, transform: nil)
  context.saveGState()
  context.setShadow(offset: CGSize(width: 0, height: -10), blur: 24, color: color(0x000000, 0.28))
  context.addPath(shape)
  context.setFillColor(color(0x24704f))
  context.fillPath()
  context.restoreGState()

  // Pasture green, lighter at the top.
  context.saveGState()
  context.addPath(shape)
  context.clip()
  let gradient = CGGradient(
    colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: [color(0x3a9a6c), color(0x1d5a40)] as CFArray,
    locations: [0, 1])!
  context.drawLinearGradient(
    gradient, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
  context.restoreGState()

  // Five bars, the middle one tallest.
  let heights: [CGFloat] = [190, 330, 470, 330, 190]
  let width: CGFloat = 64
  let step: CGFloat = 118
  context.setFillColor(color(0xf3f1e9))
  for (index, height) in heights.enumerated() {
    let x = 512 + (CGFloat(index) - 2) * step - width / 2
    let bar = CGRect(x: x, y: 512 - height / 2, width: width, height: height)
    context.addPath(CGPath(roundedRect: bar, cornerWidth: width / 2, cornerHeight: width / 2, transform: nil))
  }
  context.fillPath()
  return context.makeImage()
}

for points in [16, 32, 128, 256, 512] {
  for factor in [1, 2] {
    let name = factor == 1 ? "icon_\(points)x\(points).png" : "icon_\(points)x\(points)@2x.png"
    guard let image = render(points * factor),
      let destination = CGImageDestinationCreateWithURL(
        out.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString, 1, nil)
    else {
      FileHandle.standardError.write("could not draw \(name)\n".data(using: .utf8)!)
      exit(1)
    }
    CGImageDestinationAddImage(destination, image, nil)
    guard CGImageDestinationFinalize(destination) else { exit(1) }
  }
}
