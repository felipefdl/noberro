import SwiftUI

/// The talk screen's header: the selected computer, and a menu of every paired computer to pick another or pair one
/// more. It does not open while a conversation is live, which stays with its computer; its size stays the same.
struct ComputerSwitcher: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let isLive = model.conversation.state.isLive
    Menu {
      Picker("Computer", selection: selection) {
        ForEach(model.computers.choices) { choice in
          Text(choice.title).tag(choice.id)
        }
      }
      .pickerStyle(.inline)
      Button("Pair another computer", systemImage: "plus") {
        model.addComputer()
      }
    } label: {
      HStack(spacing: 6) {
        Text(model.computerName)
          .font(.title3.weight(.medium))
          .foregroundStyle(.primary)
          .lineLimit(1)
          .minimumScaleFactor(0.7)
        Image(systemName: "chevron.down")
          .font(.caption.weight(.semibold))
          .foregroundStyle(.secondary)
          .opacity(isLive ? 0 : 1)
      }
      .frame(minWidth: 44, minHeight: 44, alignment: .leading)
      .contentShape(.rect)
    }
    .menuStyle(.button)
    .menuIndicator(.hidden)
    .buttonStyle(HeaderButtonStyle())
    .disabled(isLive)
    .accessibilityLabel("Talking with \(model.computerName)")
    .accessibilityHint(isLive ? "" : "Choose the computer to talk with, or pair another.")
    .accessibilityAddTraits(.isHeader)
    .accessibilityIdentifier("computer")
  }

  private var selection: Binding<String> {
    Binding {
      model.selected?.id ?? ""
    } set: {
      model.select($0)
    }
  }
}

/// A second header row, shared by voice and chat, even before the computer answers.
struct AssistantSwitcher: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let picker = model.assistantPicker
    let computer = model.selected?.id
    HStack {
      if picker.hasMenu {
        Menu {
          Picker(
            "Assistant",
            selection: Binding {
              picker.active
            } set: { id in
              guard let id, let computer else { return }
              Task.immediate { await model.selectProfile(id, on: computer) }
            }
          ) {
            ForEach(picker.profiles) { profile in
              Text(profile.name).tag(profile.id)
            }
          }
          .pickerStyle(.inline)
        } label: {
          HStack(spacing: 6) {
            Text(picker.title)
            Image(systemName: "chevron.down")
              .font(.caption.weight(.semibold))
              .opacity(picker.canChoose ? 1 : 0)
          }
          .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
          .contentShape(.rect)
        }
        .menuStyle(.button)
        .menuIndicator(.hidden)
        .buttonStyle(HeaderButtonStyle())
        .disabled(!picker.canChoose)
        .accessibilityLabel("Assistant, \(picker.title)")
        .accessibilityHint("Changes the assistant on this computer for all devices.")
        .accessibilityIdentifier("assistant-profile")
      } else {
        Text(picker.title)
          .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
          .accessibilityIdentifier("assistant-profile")
      }
      if let failure = picker.failure {
        Text(failure)
          .font(.caption)
          .lineLimit(2)
      }
    }
    .foregroundStyle(.secondary)
    .font(.subheadline)
    .minimumScaleFactor(0.7)
    .lineLimit(1)
    .frame(maxWidth: .infinity, alignment: .leading)
    .frame(height: 44)
  }
}

/// The header at full strength while disabled: during a conversation it names the computer being talked with.
private struct HeaderButtonStyle: ButtonStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .opacity(configuration.isPressed ? 0.6 : 1)
  }
}
