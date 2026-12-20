import AVKit
import SwiftUI

/// The system's audio route menu, invisible: laid over a control that draws it, so a tap opens the menu. The picker
/// has no public way to open its menu other than a tap on it.
struct RoutePicker: UIViewRepresentable {
  func makeUIView(context: Context) -> AVRoutePickerView {
    let picker = AVRoutePickerView()
    picker.backgroundColor = .clear
    // Clear, not hidden: a hidden view receives no touches.
    picker.tintColor = .clear
    picker.activeTintColor = .clear
    return picker
  }

  func updateUIView(_ picker: AVRoutePickerView, context: Context) {}
}
