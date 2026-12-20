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
      VStack(alignment: .leading, spacing: 2) {
        Text("Talking with")
          .font(.subheadline)
          .foregroundStyle(.secondary)
        HStack(alignment: .firstTextBaseline, spacing: 6) {
          Text(model.computerName)
            .font(.title2.bold())
            .foregroundStyle(.primary)
            .lineLimit(1)
            .minimumScaleFactor(0.7)
          // Hidden, not removed, while live: the header keeps its size.
          Image(systemName: "chevron.up.chevron.down")
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(.secondary)
            .opacity(isLive ? 0 : 1)
        }
      }
      .contentShape(.rect)
    }
    .menuStyle(.button)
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

/// The header at full strength while disabled: during a conversation it names the computer being talked with.
private struct HeaderButtonStyle: ButtonStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .opacity(configuration.isPressed ? 0.6 : 1)
  }
}
