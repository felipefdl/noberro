import NoberroKit
import SwiftUI

/// The open conversation's controls, as on a phone call: Audio, End, and Mute, round glass buttons with a label
/// underneath, End in the middle.
struct CallControls: View {
  @Environment(AppModel.self) private var model
  @ScaledMetric(relativeTo: .title2) private var scaledDiameter = 68.0

  var body: some View {
    let conversation = model.conversation
    let isMuted = conversation.isMuted
    let diameter = min(scaledDiameter, 96)
    let route = AudioRouteLabel(conversation.output)
    HStack(alignment: .top, spacing: 0) {
      CallControl(title: "Audio") {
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
      }

      CallControl(title: "End") {
        Button {
          model.end()
        } label: {
          Image(systemName: "phone.down.fill")
        }
        .buttonStyle(CallButtonStyle(glass: .regular.tint(.red), diameter: diameter))
        .foregroundStyle(.white)
        .accessibilityLabel("End conversation")
        .accessibilityIdentifier("end")
      }

      CallControl(title: "Mute") {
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
    }
    .font(.title2)
    .frame(maxWidth: 360)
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

/// One round control and its label underneath, in a column of a third of the row.
private struct CallControl<Content: View>: View {
  let title: LocalizedStringKey
  @ViewBuilder let content: Content

  var body: some View {
    VStack(spacing: 8) {
      content
      Text(title)
        .font(.footnote.weight(.medium))
        .lineLimit(1)
        .accessibilityHidden(true)
    }
    .frame(maxWidth: .infinity)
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
