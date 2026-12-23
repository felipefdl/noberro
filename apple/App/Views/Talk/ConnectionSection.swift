import NoberroKit
import SwiftUI

struct ConnectionSection: View {
  @Environment(AppModel.self) private var model
  @State private var connectionError: String?
  let computerID: PairedLink.ID
  let mode: ConnectionMode
  let isUnpairing: Bool

  var body: some View {
    Section {
      LabeledContent("Mode") {
        Picker("", selection: Binding(get: { mode }, set: select)) {
          Text("Automatic").tag(ConnectionMode.automatic)
          Text("Direct only").tag(ConnectionMode.direct)
          Text("Tailcat only").tag(ConnectionMode.tailcat)
        }
        .pickerStyle(.menu)
        .labelsHidden()
        .disabled(
          model.conversation.state.isLive || model.savingConnection || model.speed.saving != nil
            || model.selectedAlerts?.saving == true || isUnpairing
        )
        .accessibilityIdentifier("connectionPicker")
        .opacity(model.savingConnection ? 0 : 1)
        .overlay(alignment: .trailing) {
          if model.savingConnection {
            ProgressView().accessibilityLabel("Saving connection")
          }
        }
      }
      ActiveRouteRow(
        chat: model.chat.activeRoute,
        voice: model.conversation.computerID == computerID ? model.conversation.activeRoute : nil)
    } header: {
      Text("Connection")
    } footer: {
      Text(
        """
        In Automatic mode, Noberro connects directly whenever possible. When you're away, Tailcat keeps you connected \
        without a VPN. [Learn more](https://tailscale.com/tailcat)
        """
      )
    }
    .alert("Couldn't change the connection", item: $connectionError) { _ in
      Button("OK", role: .cancel) {}
    } message: { message in
      Text(message)
    }
    .onChange(of: computerID) { connectionError = nil }
  }

  private func select(_ mode: ConnectionMode) {
    Task {
      do throws(PairingError) {
        try await model.setConnectionMode(mode, for: computerID)
      } catch {
        guard model.selected?.id == computerID else { return }
        connectionError = PairingMessage.connectionFailure(error)
      }
    }
  }
}
