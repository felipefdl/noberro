import SwiftUI

struct TalkMenu: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let picker = model.assistantPicker
    let computer = model.selected?.id
    if picker.hasMenu {
      Section("Assistant") {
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
        .disabled(!picker.canChoose)
        .accessibilityHint("Changes the assistant on this computer for all devices.")
      }
    }
    Section("Computer") {
      Picker("Computer", selection: selection) {
        ForEach(model.computers.choices) { choice in
          Text(choice.title).tag(choice.id)
        }
      }
      .pickerStyle(.inline)
      Button("Pair another computer", systemImage: "plus") { model.addComputer() }
    }
  }

  private var selection: Binding<String> {
    Binding {
      model.selected?.id ?? ""
    } set: {
      model.select($0)
    }
  }
}
