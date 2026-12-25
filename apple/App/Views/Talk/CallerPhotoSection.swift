import SwiftUI

struct CallerPhotoSection: View {
  @Environment(\.scenePhase) private var scenePhase
  @State private var enabled = false
  @State private var changing = false
  @State private var failure: CallerPhoto.Failure?

  var body: some View {
    Section {
      Button(action: change) {
        LabeledContent("Show Noberro's logo on calls") {
          ZStack {
            Text("On").opacity(enabled && !changing ? 1 : 0).accessibilityHidden(!enabled || changing)
            Text("Off").opacity(!enabled && !changing ? 1 : 0).accessibilityHidden(enabled || changing)
            if changing { ProgressView().accessibilityLabel("Updating call logo") }
          }
        }
      }
      .disabled(changing)
      .accessibilityIdentifier("callerPhoto")
      .accessibilityHint(
        enabled ? Text("Removes Noberro's card from Contacts") : Text("Shows Noberro's card in Contacts")
      )
      .alert("Call logo", item: $failure) { _ in
        Button("Dismiss", role: .cancel) {}
      } message: { failure in
        Text(failure.message)
      }
    } footer: {
      Text(
        """
        Don't dial the number. It's for caller ID only. \
        With your permission, Noberro adds a read-only card without access to your other contacts.
        """)
    }
    .onChange(of: scenePhase, initial: true) {
      if scenePhase == .active && !changing { enabled = CallerPhoto.isEnabled }
    }
  }

  private func change() {
    guard !changing else { return }
    changing = true
    let enabling = !enabled
    Task {
      defer { changing = false }
      do {
        try await CallerPhoto.setEnabled(enabling)
        enabled = CallerPhoto.isEnabled
      } catch {
        enabled = CallerPhoto.isEnabled
        failure = CallerPhoto.Failure(error, enabling: enabling, isEnabled: enabled)
      }
    }
  }
}
