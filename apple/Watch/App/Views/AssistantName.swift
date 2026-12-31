import SwiftUI

struct AssistantName: View {
  let model: WatchModel
  @State private var choosing = false

  var body: some View {
    let picker = model.assistantPicker
    Group {
      if picker.hasMenu {
        Button {
          choosing = true
        } label: {
          HStack(spacing: 3) {
            Text(picker.title)
            Image(systemName: "chevron.down")
              .imageScale(.small)
              .accessibilityHidden(true)
          }
          .frame(maxWidth: .infinity, minHeight: 24)
          .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(!picker.canChoose)
        .accessibilityLabel(picker.title)
        .accessibilityHint("Choose an assistant for all devices.")
      } else {
        Text(picker.title)
          .foregroundStyle(.secondary)
          .frame(maxWidth: .infinity, minHeight: 24)
      }
    }
    .font(.caption2)
    .lineLimit(1, reservesSpace: true)
    .accessibilityIdentifier("assistant-profile")
    .sheet(isPresented: $choosing) {
      AssistantChoices(model: model)
    }
  }
}

private struct AssistantChoices: View {
  let model: WatchModel
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    let picker = model.assistantPicker
    let computer = model.selected?.id
    List(picker.profiles) { profile in
      let selected = profile.id == picker.active
      Button {
        dismiss()
        if let computer {
          Task { await model.selectProfile(profile.id, on: computer) }
        }
      } label: {
        HStack {
          Text(profile.name)
            .lineLimit(2)
          Spacer(minLength: 4)
          Image(systemName: "checkmark")
            .foregroundStyle(Palette.ready)
            .opacity(selected ? 1 : 0)
            .accessibilityHidden(true)
        }
      }
      .disabled(!picker.canChoose)
      .accessibilityAddTraits(selected ? .isSelected : [])
      .accessibilityIdentifier("assistant-\(profile.id)")
    }
    .navigationTitle("Assistant")
  }
}
