import SwiftUI

/// The screens behind the talk screen.
enum Route: Hashable {
  case settings
  case pairAnother
  case speed
}

/// Pairing while the watch has no computer, the talk screen with the selected one otherwise.
struct RootView: View {
  let model: WatchModel

  @State private var path: [Route] = []

  var body: some View {
    NavigationStack(path: $path) {
      Group {
        if model.selected == nil {
          PairView(model: model, isAddingComputer: false)
        } else {
          TalkView(model: model)
        }
      }
      #if DEBUG
        .modifier(TestLaunch.LuminanceOverride())
      #endif
      .navigationDestination(for: Route.self) { route in
        switch route {
        case .settings: SettingsView(model: model)
        case .pairAnother: PairView(model: model, isAddingComputer: true)
        case .speed: SpeedChoiceView(model: model)
        }
      }
    }
    // Picking, pairing, or removing a computer returns to the talk screen with the one now selected.
    .onChange(of: model.selected?.id) {
      path.removeAll()
    }
    // Leaving the screen for pairing another computer drops a failure it showed.
    .onChange(of: path.contains(.pairAnother)) { _, isPairing in
      if !isPairing { model.cancelPairing() }
    }
  }
}
