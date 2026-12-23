import NoberroKit
import SwiftUI

/// Connection, notification, and speaking speed choices save immediately. Save applies only to edited addresses.
struct SettingsSheet: View {
  @Environment(AppModel.self) private var model
  @Environment(\.dismiss) private var dismiss
  @State private var rows: [HostRow] = []
  @State private var saved: [String] = []
  @State private var saveError: String?
  @State private var confirmsUnpair = false
  @State private var unpairError: String?
  @State private var isUnpairing = false

  var body: some View {
    let speedComputer = model.savingConnection ? nil : model.selected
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

        if let setting = model.selectedAlerts {
          AgentAlertSection(setting: setting)
            .disabled(isUnpairing || model.savingConnection)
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
          }
          .onDelete { rows.remove(atOffsets: $0) }
          Button("Add address", systemImage: "plus") {
            rows.append(HostRow(text: ""))
          }
        } header: {
          Text("Addresses")
        } footer: {
          Text(addressFooter)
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
          .disabled(isUnpairing || model.savingConnection || model.selectedAlerts?.saving == true)
          .accessibilityIdentifier("unpair")
        } footer: {
          Text("To talk again after unpairing, pair with a new code.")
        }
      }
      .navigationTitle("Settings")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Cancel", role: .cancel) { dismiss() }
            .disabled(model.savingConnection)
        }
        ToolbarItem(placement: .confirmationAction) {
          Button("Save", role: .confirm) { save() }
            .disabled(!canSave || model.savingConnection)
        }
      }
      .confirmationDialog(
        "Unpair from \(model.computerName)?", isPresented: $confirmsUnpair, titleVisibility: .visible
      ) {
        Button("Unpair", role: .destructive) { unpair() }
      } message: {
        Text("This iPhone stops talking with \(model.computerName), and the computer forgets it.")
      }
      .alert(
        "Couldn't unpair",
        isPresented: Binding {
          unpairError != nil
        } set: {
          if !$0 { unpairError = nil }
        }
      ) {
        Button("Forget on This iPhone", role: .destructive) {
          if let computer = model.selected { model.forget(computer.id) }
          dismiss()
        }
        Button("Cancel", role: .cancel) {}
      } message: {
        Text(unpairError ?? "")
      }
    }
    .interactiveDismissDisabled(model.savingConnection)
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

  private var addressFooter: String {
    if let saveError { return saveError }
    if let problem = HostList.problem(in: rows.map(\.text)), rows.map(\.text) != saved {
      return problem.message
    }
    return String(localized: "Add a hostname or IP address to reach your Mac over Wi-Fi or VPN.")
  }

  private var canSave: Bool {
    let hosts = HostList.normalized(rows.map(\.text))
    return hosts != saved && HostList.problem(in: hosts) == nil
  }

  private func save() {
    guard let computer = model.selected else { return }
    do {
      try model.setHosts(HostList.normalized(rows.map(\.text)), for: computer.id)
      dismiss()
    } catch {
      saveError = PairingMessage.text(for: error)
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
        unpairError = "\(PairingMessage.text(for: error)) You can forget \(model.computerName) on this iPhone only."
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
