import NoberroKit
import SwiftUI

/// The screens behind the talk screen.
enum Route: Hashable {
  case settings
  case history
  case pairAnother
  case speed
}

/// Pairing while the watch has no computer, the talk screen with the selected one otherwise.
struct RootView: View {
  let model: WatchModel

  @Environment(\.scenePhase) private var phase
  @State private var chat = Chat(keychain: DeviceKeychain())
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
        case .history: HistoryView()
        case .pairAnother: PairView(model: model, isAddingComputer: true)
        case .speed: SpeedChoiceView(model: model)
        }
      }
    }
    .environment(chat)
    .onChange(of: observedComputer, initial: true) { _, computer in
      if let computer {
        chat.connect(to: computer, surface: .watch)
      } else {
        chat.disconnect()
      }
    }
    .onDisappear { chat.disconnect() }
    .onChange(of: chat.removedComputerID) { _, id in
      if let id { model.chatRemoved(id) }
    }
    // Picking, pairing, or removing a computer returns to the talk screen with the one now selected.
    .onChange(of: model.selected?.id) {
      path.removeAll()
    }
    // An intent can start voice from another screen, and a spoken goodbye can end it there.
    .onChange(of: model.isLive) {
      path.removeAll()
    }
    // Leaving Pair another also stops an outstanding request to the iPhone.
    .onChange(of: path.contains(.pairAnother)) { _, isPairing in
      if !isPairing { model.cancelPairing() }
    }
  }

  private var observedComputer: PairedLink? {
    guard phase == .active else { return nil }
    return model.isLive ? model.liveComputer : model.selected
  }
}
