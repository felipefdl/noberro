import NoberroKit
import SwiftUI

/// A compact row alongside the meter, with End between the audio controls.
struct CallControls: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let conversation = model.conversation
    let isMuted = conversation.isMuted
    let route = AudioRouteLabel(conversation.output)
    HStack(spacing: 24) {
      Menu {
        Picker("Audio", selection: outputSelection) {
          ForEach(conversation.outputs) { output in
            let label = AudioRouteLabel(output)
            Label(label.name, systemImage: label.symbol).tag(output.id)
          }
        }
        .pickerStyle(.inline)
      } label: {
        symbol(route.symbol)
      }
      .menuStyle(.button)
      .menuIndicator(.hidden)
      .foregroundStyle(Color.primary)
      .accessibilityLabel("Audio")
      .accessibilityValue(route.name)
      .accessibilityHint("Chooses where the voice plays.")
      .accessibilityIdentifier("audio")

      Button {
        model.end()
      } label: {
        symbol("phone.down.fill")
      }
      .buttonStyle(.glass(.regular.tint(.red)))
      .foregroundStyle(.white)
      .accessibilityLabel("End voice")
      .accessibilityIdentifier("end")

      Button {
        model.setMuted(!isMuted)
      } label: {
        symbol(isMuted ? "mic.slash.fill" : "mic.fill")
      }
      // Muted is a white disc with a black glyph in both appearances, as on a phone call.
      .buttonStyle(.glass(isMuted ? .regular.tint(.white) : .regular))
      .foregroundStyle(isMuted ? Color.black : Color.primary)
      .accessibilityLabel("Mute")
      .accessibilityValue(isMuted ? "On" : "Off")
      .accessibilityIdentifier("mute")
    }
    .font(.body)
    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
    .controlSize(.large)
    .buttonStyle(.glass)
    .buttonBorderShape(.circle)
    .fixedSize()
  }

  private func symbol(_ name: String) -> some View {
    Color.clear
      .aspectRatio(1, contentMode: .fit)
      .frame(height: 24)
      .overlay { Image(systemName: name).contentTransition(.symbolEffect(.replace)) }
  }

  /// The output in use, and choosing another.
  private var outputSelection: Binding<String> {
    let conversation = model.conversation
    return Binding {
      conversation.output?.id ?? ""
    } set: { id in
      guard let output = conversation.outputs.first(where: { $0.id == id }) else { return }
      conversation.select(output)
    }
  }
}
