import NoberroKit
import SwiftUI

/// The secondary screen: the paired computers with the selected one marked and pairing another; the selected
/// computer's speaking speed (its own setting, for every device); this watch's boost; and unpairing the selected
/// computer behind a confirmation. Picking a computer returns to the talk screen.
struct SettingsView: View {
  @Bindable var model: WatchModel

  @State private var isConfirmingUnpair = false
  @State private var isUnpairing = false
  /// Why unpairing at the computer failed; the person can then remove the pairing from the watch only.
  @State private var unpairFailure: String?
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    List {
      Section {
        ForEach(model.computers.choices) { choice in
          Button {
            model.select(choice.id)
            dismiss()
          } label: {
            HStack {
              Text(choice.title)
                .lineLimit(2)
              Spacer(minLength: 4)
              // Always laid out, so the name keeps its width whichever row is marked.
              Image(systemName: "checkmark")
                .foregroundStyle(Palette.ready)
                .opacity(choice.isSelected ? 1 : 0)
                .accessibilityHidden(true)
            }
          }
          // A conversation stays with its computer.
          .disabled(model.isLive)
          .accessibilityAddTraits(choice.isSelected ? .isSelected : [])
          .accessibilityIdentifier("computerRow")
        }
        NavigationLink(value: Route.pairAnother) {
          Label("Pair another computer", systemImage: "plus")
        }
        .disabled(model.isLive)
        .accessibilityIdentifier("pairAnother")
      } header: {
        Text("Computers")
      }
      Section {
        NavigationLink(value: Route.history) {
          Label("Conversation", systemImage: "text.bubble")
        }
        .accessibilityIdentifier("history")
        speedRow
      } header: {
        Text(model.computerName)
      } footer: {
        Text(SpeedSetting.footer)
      }
      Section {
        Picker("Boost", selection: $model.boost) {
          ForEach(VoiceBoost.allCases, id: \.self) { boost in
            Text(BoostSetting.title(boost)).tag(boost)
          }
        }
        .pickerStyle(.navigationLink)
        .accessibilityIdentifier("boost")
      } header: {
        Text("This watch")
      } footer: {
        Text("Boost plays the voice louder than the watch's volume reaches.")
      }
      Section {
        Button(role: .destructive) {
          isConfirmingUnpair = true
        } label: {
          ZStack {
            Text("Unpair \(model.computerName)")
              .opacity(isUnpairing ? 0 : 1)
            ProgressView()
              .opacity(isUnpairing ? 1 : 0)
              .accessibilityLabel("Unpairing")
          }
          .frame(maxWidth: .infinity)
        }
        .disabled(isUnpairing)
        .accessibilityIdentifier("unpair")
      } footer: {
        Text("Unpairing removes this watch from \(model.computerName). Pair again through your iPhone.")
      }
    }
    .task(id: model.selected?.id) { await model.speed.load(model.selected) }
    .navigationTitle("Settings")
    .confirmationDialog("Unpair from \(model.computerName)?", isPresented: $isConfirmingUnpair) {
      Button("Unpair", role: .destructive) {
        Task { await unpair() }
      }
      Button("Cancel", role: .cancel) {}
    }
    .alert("Couldn't unpair", item: $unpairFailure) { _ in
      Button("Remove from watch", role: .destructive) {
        removeHere()
      }
      Button("Cancel", role: .cancel) {}
    } message: { failure in
      Text("\(failure) Remove the pairing from this watch only?")
    }
  }

  /// The speaking speed, or why there is none, in a slot of the same size in every state.
  private var speedRow: some View {
    let row = model.speed.row
    return NavigationLink(value: Route.speed) {
      VStack(alignment: .leading, spacing: 2) {
        Text("Speaking speed")
        Text(row.detail)
          .font(.footnote)
          .foregroundStyle(.secondary)
          .lineLimit(2, reservesSpace: true)
          .accessibilityIdentifier("speedDetail")
      }
      .frame(maxWidth: .infinity, alignment: .leading)
    }
    .disabled(!row.canChoose)
    .accessibilityIdentifier("speed")
  }

  private func unpair() async {
    isUnpairing = true
    defer { isUnpairing = false }
    do {
      try await model.unpair()
      dismiss()
    } catch {
      unpairFailure = error.localizedDescription
    }
  }

  private func removeHere() {
    do {
      try model.forgetHere()
      dismiss()
    } catch {
      unpairFailure = error.localizedDescription
    }
  }
}
