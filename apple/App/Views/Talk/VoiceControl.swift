import NoberroKit
import SwiftUI

/// The large control: the icon's tile, which starts a conversation, and whose bars are the voice meter while one is
/// open.
struct VoiceControl: View {
  @Environment(AppModel.self) private var model
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let conversation = model.conversation
    let state = conversation.state
    Button {
      model.start(.talk)
    } label: {
      TimelineView(.animation(minimumInterval: 1.0 / 30, paused: reduceMotion || !Meter.isWaving(state))) { context in
        let display = Meter.display(
          state: state, isMuted: conversation.isMuted, levels: conversation.levels,
          time: context.date.timeIntervalSinceReferenceDate, reduceMotion: reduceMotion)
        MarkTile(heights: display.heights, barOpacity: display.opacity)
          .animation(reduceMotion ? nil : .smooth(duration: 0.12), value: display.heights)
          .animation(.smooth(duration: 0.2), value: display.opacity)
      }
      .shadow(color: Palette.pastureBottom.opacity(0.35), radius: 18, y: 10)
    }
    .buttonStyle(TileButtonStyle())
    .disabled(state.isLive)
    .accessibilityLabel(state.isLive ? "Voice" : "Talk")
    .accessibilityValue(
      state.isLive ? ConversationWording.phase(state, isMuted: conversation.isMuted, tool: conversation.activeTool) : ""
    )
    .accessibilityHint(state.isLive ? "" : "Starts a conversation with \(model.computerName).")
    .accessibilityAddTraits(state.isLive ? [.updatesFrequently] : [])
    .accessibilityRemoveTraits(state.isLive ? [.isButton] : [])
    .accessibilityIdentifier("talk")
  }
}

/// Presses the tile in a little, without changing its frame.
private struct TileButtonStyle: ButtonStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .scaleEffect(configuration.isPressed ? 0.96 : 1)
      .animation(.smooth(duration: 0.15), value: configuration.isPressed)
  }
}
