import NoberroKit
import SwiftUI
import UIKit

/// The caption and controls keep their places even before the conversation starts.
struct VoiceStage: View {
  @Environment(AppModel.self) private var model
  @Environment(\.verticalSizeClass) private var verticalSizeClass

  var body: some View {
    let conversation = model.conversation
    let compact = verticalSizeClass == .compact
    let layout = compact ? AnyLayout(HStackLayout(spacing: 8)) : AnyLayout(VStackLayout(spacing: 24))
    let end = selectedEnd
    ScrollView {
      layout {
        VoiceCaption(end: end)

        VStack(spacing: compact ? 6 : 14) {
          VoiceDisc(diameter: compact ? 144 : 168)
          Text(
            ConversationWording.phase(conversation.state, isMuted: conversation.isMuted, tool: conversation.activeTool)
          )
          .font(.title2.weight(.semibold))
          .lineLimit(2, reservesSpace: true)
          .minimumScaleFactor(0.75)
          .accessibilityIdentifier("phase")
        }
        .frame(width: compact ? 168 : nil)

        Color.clear
          .frame(height: 52)
          .overlay {
            if conversation.state.isLive {
              CallControls()
            } else if end?.reason == .microphoneDenied, let url = URL(string: UIApplication.openSettingsURLString) {
              Link(destination: url) {
                Label("Open Settings", systemImage: "gear")
                  .labelStyle(.iconOnly)
                  .frame(width: 44, height: 44)
              }
              .buttonStyle(.glass)
              .buttonBorderShape(.circle)
            }
          }
      }
      .multilineTextAlignment(.center)
      .padding(.vertical, 8)
    }
    .defaultScrollAnchor(.center, for: .alignment)
    .scrollBounceBehavior(.basedOnSize)
  }

  private var selectedEnd: ConversationEnd? {
    let conversation = model.conversation
    guard case .ended(let end) = conversation.state, conversation.computerID == model.selected?.id else { return nil }
    return end
  }
}

private struct VoiceDisc: View {
  @Environment(AppModel.self) private var model
  let diameter: CGFloat

  var body: some View {
    let disc = Circle()
      .fill(Palette.tile)
      .frame(width: diameter, height: diameter)
      .shadow(color: Palette.pastureBottom.opacity(0.25), radius: 8, y: 5)
    ZStack {
      if model.conversation.state.isLive {
        disc.overlay {
          VoiceMeter()
            .foregroundStyle(Palette.bars)
            .frame(width: diameter * 536 / 824, height: diameter * 470 / 824)
        }
        .accessibilityHidden(true)
      } else {
        Button {
          model.start(.talk)
        } label: {
          disc.overlay {
            Image(systemName: "mic.fill")
              .resizable()
              .scaledToFit()
              .frame(height: diameter * 0.44)
              .foregroundStyle(Palette.bars)
          }
          .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .disabled(model.assistantInactive)
        .accessibilityLabel("Talk")
        .accessibilityHint("Starts voice with \(model.computerName).")
        .accessibilityIdentifier("talk")
      }
    }
    .padding(10)
    .background(Palette.ink.opacity(0.1), in: .circle)
  }
}

private struct VoiceCaption: View {
  @Environment(AppModel.self) private var model
  let end: ConversationEnd?

  var body: some View {
    let conversation = model.conversation
    Text(verbatim: " ")
      .lineLimit(3, reservesSpace: true)
      .hidden()
      .frame(maxWidth: .infinity)
      .overlay(alignment: .bottom) {
        if conversation.state.isLive, let line = conversation.caption {
          // Grow upward so even a multiline reply always shows the latest words.
          Text(line.text)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityLabel(line.role == .user ? Text("You: \(line.text)") : Text("Noberro: \(line.text)"))
            .accessibilityAddTraits(line.isFinal ? [] : .updatesFrequently)
            .accessibilityIdentifier("caption")
        } else if let end, let reason = ConversationWording.endReason(end, computerName: model.conversationComputerName)
        {
          ScrollView {
            Text(reason)
          }
          .defaultScrollAnchor(.center, for: .alignment)
        }
      }
      .clipped()
      .font(.body)
  }
}

private struct VoiceMeter: View {
  @Environment(AppModel.self) private var model
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let conversation = model.conversation
    let state = conversation.state
    TimelineView(.animation(minimumInterval: 1.0 / 30, paused: reduceMotion || !Meter.isWaving(state))) { context in
      let display = Meter.display(
        state: state, isMuted: conversation.isMuted, levels: conversation.levels,
        time: context.date.timeIntervalSinceReferenceDate, reduceMotion: reduceMotion)
      BarsMark(display.heights)
        .opacity(display.opacity)
        .animation(reduceMotion ? nil : .smooth(duration: 0.12), value: display.heights)
        .animation(.smooth(duration: 0.2), value: display.opacity)
    }
  }
}

/// The composer's microphone becomes Noberro's five-bar meter while voice is open.
struct VoiceControl: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let conversation = model.conversation
    let state = conversation.state
    Button {
      model.start(.talk)
    } label: {
      ZStack {
        if state.isLive {
          VoiceMeter()
            .foregroundStyle(Palette.ink)
            .frame(width: 25, height: 22)
        } else {
          Image(systemName: "mic.fill")
            .font(.title3)
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .foregroundStyle(Palette.ink)
        }
      }
      .frame(width: 44, height: 44)
      .contentShape(.circle)
    }
    .buttonStyle(.plain)
    .disabled(state.isLive || model.assistantInactive)
    .accessibilityLabel(state.isLive ? "Voice" : "Talk")
    .accessibilityValue(
      state.isLive ? ConversationWording.phase(state, isMuted: conversation.isMuted, tool: conversation.activeTool) : ""
    )
    .accessibilityHint(state.isLive ? "" : "Starts voice with \(model.computerName).")
    .accessibilityAddTraits(state.isLive ? [.updatesFrequently] : [])
    .accessibilityRemoveTraits(state.isLive ? [.isButton] : [])
    .accessibilityIdentifier("talk")
  }
}
