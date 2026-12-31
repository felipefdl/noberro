import NoberroKit
import SwiftUI

/// Done saves edited addresses. Other settings take effect immediately.
struct SettingsSheet: View {
  @Environment(AppModel.self) private var model
  @Environment(\.dismiss) private var dismiss
  @State private var rows: [HostRow] = []
  @State private var saved: [String] = []
  @State private var saveError: String?
  @State private var confirmsUnpair = false
  @State private var unpairError: String?
  @State private var isUnpairing = false
  @FocusState private var editingAddress: Bool

  var body: some View {
    let speedComputer = model.savingConnection ? nil : model.selected
    let hosts = HostList.normalized(rows.map(\.text))
    let problem = hosts == saved ? nil : HostList.problem(in: hosts)
    NavigationStack {
      Form {
        Section {
          LabeledContent("Name", value: model.computerName)
          speedRow
        } header: {
          Text("Computer")
        } footer: {
          // Two lines kept for the longest failure, so the rows below stay put when one shows.
          Text(model.speed.saveFailure ?? SpeedSetting.footer)
            .lineLimit(2, reservesSpace: true)
            .accessibilityIdentifier("speedFooter")
        }

        if let computer = model.selected {
          ConnectionSection(
            computerID: computer.id, mode: computer.connectionMode, isUnpairing: isUnpairing)
        }

        Section {
          ForEach($rows) { $row in
            TextField("Name or IP address", text: $row.text)
              .textContentType(.URL)
              .keyboardType(.URL)
              .textInputAutocapitalization(.never)
              .autocorrectionDisabled()
              .accessibilityLabel("Address")
              .focused($editingAddress)
          }
          .onDelete { rows.remove(atOffsets: $0) }
          Button("Add address", systemImage: "plus") {
            rows.append(HostRow(text: ""))
          }
        } header: {
          Text("Addresses")
        } footer: {
          Text(
            problem?.message ?? saveError
              ?? String(localized: "Add a hostname or IP address to reach your Mac over Wi-Fi or VPN."))
        }

        if Bundle.main.object(forInfoDictionaryKey: "NoberroOffersCallerPhoto") as? Bool == true {
          CallerPhotoSection()
        }

        Section {
          Button(role: .destructive) {
            confirmsUnpair = true
          } label: {
            if isUnpairing {
              LabeledContent("Unpairing") { ProgressView() }
            } else {
              Text("Unpair")
            }
          }
          .disabled(isUnpairing || model.savingConnection)
          .accessibilityIdentifier("unpair")
        } footer: {
          Text("To talk again after unpairing, pair with a new code.")
        }
      }
      .navigationTitle("Settings")
      .navigationBarTitleDisplayMode(.inline)
      .toolbarMinimizationBehavior(.never, for: .navigationBar)
      .toolbar {
        ToolbarItem(placement: .confirmationAction) {
          Button(role: .confirm) {
            editingAddress = false
            guard problem == nil else { return }
            if save(hosts) { dismiss() }
          }
          .accessibilityLabel("Done")
          .accessibilityIdentifier("settings-done")
          .disabled(model.savingConnection || isUnpairing)
        }
      }
      .confirmationDialog(
        "Unpair from \(model.computerName)?", isPresented: $confirmsUnpair, titleVisibility: .visible
      ) {
        Button("Unpair", role: .destructive) { unpair() }
      } message: {
        Text("This device stops talking with \(model.computerName), and the computer forgets it.")
      }
      .alert(
        "Couldn't unpair",
        isPresented: Binding {
          unpairError != nil
        } set: {
          if !$0 { unpairError = nil }
        }
      ) {
        Button("Forget on This Device", role: .destructive) {
          if let computer = model.selected { model.forget(computer.id) }
          dismiss()
        }
        Button("Cancel", role: .cancel) {}
      } message: {
        Text(unpairError ?? "")
      }
    }
    .presentationSizing(.form)
    .interactiveDismissDisabled(hosts != saved || model.savingConnection || isUnpairing)
    .onChange(of: hosts) { saveError = nil }
    .onChange(of: model.selected?.id, initial: true) {
      saveError = nil
      saved = model.selected?.hosts ?? []
      rows = saved.map { HostRow(text: $0) }
    }
    .task(id: speedComputer) { await model.speed.load(speedComputer) }
  }

  /// The speed as a menu of the computer's choices, or why there is none, in a row of one size in every state.
  private var speedRow: some View {
    let speed = model.speed
    return LabeledContent("Speaking speed") {
      ZStack(alignment: .trailing) {
        if speed.row.canChoose {
          // The selection is always the computer's own speed: a pick saves, and a failed save leaves it there.
          Picker(
            "Speaking speed",
            selection: Binding {
              speed.currentChoice ?? 1
            } set: { value in
              Task {
                guard !model.savingConnection else { return }
                await speed.save(value)
              }
            }
          ) {
            ForEach(speed.choices, id: \.self) { value in
              Text(SpeakingSpeed.label(value)).tag(value)
            }
          }
          .pickerStyle(.menu)
          .labelsHidden()
          .disabled(speed.saving != nil || model.savingConnection)
          .opacity(speed.saving == nil ? 1 : 0)
          .accessibilityIdentifier("speedPicker")
        } else {
          Text(speed.row.detail)
            .foregroundStyle(.secondary)
            .accessibilityIdentifier("speedDetail")
        }
        if let saving = speed.saving {
          HStack(spacing: 6) {
            ProgressView()
            Text(SpeakingSpeed.label(saving))
              .foregroundStyle(.secondary)
          }
          .accessibilityElement(children: .combine)
          .accessibilityLabel("Saving \(SpeakingSpeed.label(saving))")
        }
      }
    }
  }

  private func save(_ hosts: [String]) -> Bool {
    guard hosts != saved, let computer = model.selected else { return true }
    do {
      try model.setHosts(hosts, for: computer.id)
      saved = hosts
      return true
    } catch {
      saveError = PairingMessage.text(for: error)
      return false
    }
  }

  private func unpair() {
    guard let computer = model.selected else { return }
    isUnpairing = true
    Task {
      do {
        try await model.unpair(computer.id)
        dismiss()
      } catch {
        unpairError = "\(PairingMessage.text(for: error)) You can forget \(model.computerName) on this device only."
      }
      isUnpairing = false
    }
  }
}

/// One address being edited.
private struct HostRow: Identifiable {
  let id = UUID()
  var text: String
}
