import SwiftUI
import WatchKit

/// The system's volume control for this watch's audio route (the speaker or headphones), focused so the Digital
/// Crown changes the volume. It shows the level and turns it up and down; it draws nothing of its own.
struct VolumeControl: WKInterfaceObjectRepresentable {
  /// The control's color, to match the screen.
  let tint: Color

  func makeWKInterfaceObject(context: Context) -> WKInterfaceVolumeControl {
    let control = WKInterfaceVolumeControl(origin: .local)
    control.setTintColor(UIColor(tint))
    // Focus once the control is on screen: the crown then goes to it rather than to nothing.
    Task { @MainActor in control.focus() }
    return control
  }

  func updateWKInterfaceObject(_ control: WKInterfaceVolumeControl, context: Context) {
    control.setTintColor(UIColor(tint))
    control.focus()
  }

  static func dismantleWKInterfaceObject(_ control: WKInterfaceVolumeControl, coordinator: Void) {
    control.resignFocus()
  }
}
