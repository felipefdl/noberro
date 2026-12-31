import AppIntents
import SwiftUI

/// Pairing until a computer is paired or while pairing another, then the conversation.
struct RootView: View {
  @Environment(AppModel.self) private var model
  @Environment(\.scenePhase) private var phase
  @State private var window = UUID()

  var body: some View {
    ZStack {
      if model.computers.isEmpty || model.pairing != .idle || model.isAddingComputer {
        PairingView()
      } else {
        TalkView()
      }
    }
    .onChange(of: phase, initial: true) {
      // System alerts briefly make the scene inactive, including the first microphone prompt.
      if phase != .inactive { model.setChatVisible(phase == .active, in: window) }
      if phase == .active { model.refreshProfiles() }
    }
    .onChange(of: model.chat.assistant) { model.chatRouteChanged() }
    .onChange(of: model.conversation.assistant) { model.refreshProfiles() }
    .onChange(of: model.assistant?.buttons) {
      NoberroShortcuts.updateAppShortcutParameters()
    }
    .onDisappear { model.setChatVisible(false, in: window) }
  }
}
