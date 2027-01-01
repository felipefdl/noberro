import NoberroKit
import UIKit

/// CarPlay can own voice while chat stays on the device.
struct AppSurfaces {
  let chat: StreamSurface
  let voice: StreamSurface

  init(idiom: UIUserInterfaceIdiom, carConnected: Bool) {
    chat = idiom == .pad ? .iPad : .iPhone
    voice = carConnected ? .carPlay : chat
  }
}
