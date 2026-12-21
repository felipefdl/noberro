import NoberroKit
import SwiftUI

/// A compact row alongside the meter, with End between the audio controls.
struct CallControls: View {
  @Environment(AppModel.self) private var model
  @ScaledMetric(relativeTo: .body) private var scaledDiameter = 44.0

  var body: some View {
    let conversation = model.conversation
    let isMuted = conversation.isMuted
    let diameter = min(max(scaledDiameter, 44), 52)
    let route = AudioRouteLabel(conversation.output)
    HStack(spacing: 8) {
      Menu {
        Picker("Audio", selection: outputSelection) {
          ForEach(conversation.outputs) { output in
            let label = AudioRouteLabel(output)
            Label(label.name, systemImage: label.symbol).tag(output.id)
          }
        }
        .pickerStyle(.inline)
      } label: {
        Image(systemName: route.symbol)
          .contentTransition(.symbolEffect(.replace))
      }
      .menuStyle(.button)
      .menuIndicator(.hidden)
      .buttonStyle(CallButtonStyle(glass: .regular, diameter: diameter))
      .foregroundStyle(Color.primary)
      .accessibilityLabel("Audio")
      .accessibilityValue(route.name)
      .accessibilityHint("Chooses where the voice plays.")
      .accessibilityIdentifier("audio")

      Button {
        model.end()
      } label: {
        Image(systemName: "phone.down.fill")
      }
      .buttonStyle(CallButtonStyle(glass: .regular.tint(.red), diameter: diameter))
      .foregroundStyle(.white)
      .accessibilityLabel("End voice")
      .accessibilityIdentifier("end")

      Button {
        model.setMuted(!isMuted)
      } label: {
        Image(systemName: isMuted ? "mic.slash.fill" : "mic.fill")
          .contentTransition(.symbolEffect(.replace))
      }
      // Muted is a white disc with a black glyph in both appearances, as on a phone call.
      .buttonStyle(CallButtonStyle(glass: isMuted ? .regular.tint(.white) : .regular, diameter: diameter))
      .foregroundStyle(isMuted ? Color.black : Color.primary)
      .accessibilityLabel("Mute")
      .accessibilityValue(isMuted ? "On" : "Off")
      .accessibilityIdentifier("mute")
    }
    .font(.body)
    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
    .fixedSize()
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

/// A glass circle of a fixed diameter, the same for every control in the row.
private struct CallButtonStyle: ButtonStyle {
  let glass: Glass
  let diameter: Double

  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .frame(width: diameter, height: diameter)
      .contentShape(.circle)
      .glassEffect(glass.interactive(), in: .circle)
  }
}
