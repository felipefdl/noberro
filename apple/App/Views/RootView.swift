import SwiftUI

/// Pairing until a computer is paired or while pairing another, then the conversation.
struct RootView: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    if model.computers.isEmpty || model.pairing != .idle || model.isAddingComputer {
      PairingView()
    } else {
      TalkView()
    }
  }
}
