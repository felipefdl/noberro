import NoberroKit
import SwiftUI
import UIKit

/// Flat displays share one canvas. On a fold each part gets its own region.
struct VoiceStage: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let end = selectedEnd
    ArrangementView {
      StageRegion(controls: true) { diameter in
        VoiceActions(end: end, diameter: diameter)
      }
    } secondary: {
      StageRegion(controls: false) { _ in
        VoiceStatus(end: end)
      }
      .background { WaveBackground() }
    }
    .arrangementViewStyle(.overlay)
  }

  private var selectedEnd: ConversationEnd? {
    let conversation = model.conversation
    guard case .ended(let end) = conversation.state, conversation.computerID == model.selected?.id else { return nil }
    return end
  }
}

private struct StageRegion<Content: View>: View {
  @Environment(\.splitArrangementAxis) private var split
  @Environment(\.dynamicTypeSize) private var typeSize
  let controls: Bool
  @ViewBuilder let content: (CGFloat) -> Content

  var body: some View {
    GeometryReader { geometry in
      let size = geometry.size
      let horizontal = split == nil && typeSize.isAccessibilitySize && size.height < 480
      let vertical = split == nil && !horizontal
      let diameter = min(180, max(112, size.height * 0.24))
      // Both layers meet just above the microphone. Its center stays on the stage's midpoint.
      let boundary = max(size.height * 0.35, (size.height - diameter) / 2)
      ScrollView {
        content(diameter)
          .padding(.horizontal)
          .padding(.vertical, vertical ? 0 : 8)
          .frame(maxWidth: .infinity)
      }
      .scrollBounceBehavior(.basedOnSize)
      .defaultScrollAnchor(controls ? .top : .bottom)
      .defaultScrollAnchor(vertical ? (controls ? .top : .bottom) : .center, for: .alignment)
      .frame(
        width: horizontal ? size.width / 2 : nil,
        height: vertical ? (controls ? size.height - boundary : boundary) : nil
      )
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: controls ? .bottomTrailing : .topLeading)
    }
    .multilineTextAlignment(.center)
  }
}

private struct VoiceStatus: View {
  @Environment(AppModel.self) private var model
  let end: ConversationEnd?

  var body: some View {
    let conversation = model.conversation
    VStack(spacing: 12) {
      VoiceCaption(end: end)
      Text(ConversationWording.phase(conversation.state, isMuted: conversation.isMuted, tool: conversation.activeTool))
        .lineLimit(2, reservesSpace: true)
        .accessibilityIdentifier("phase")
        .font(.title2.weight(.semibold))
    }
    .padding(.bottom, 20)
  }
}

private struct VoiceActions: View {
  @Environment(AppModel.self) private var model
  @Environment(\.dynamicTypeSize) private var typeSize
  @ScaledMetric(relativeTo: .subheadline) private var slotHeight = 44.0
  let end: ConversationEnd?
  let diameter: CGFloat

  var body: some View {
    let live = model.conversation.state.isLive
    let buttons = model.assistant?.buttons ?? []
    VStack(spacing: diameter * 0.1) {
      ZStack {
        if live {
          VoiceMeter()
            .foregroundStyle(Palette.ink)
            .aspectRatio(536 / 470, contentMode: .fit)
            .frame(height: diameter * 0.8)
            .accessibilityHidden(true)
        } else {
          Button {
            model.start(.talk)
          } label: {
            Color.clear
              .aspectRatio(1, contentMode: .fit)
              .frame(height: diameter - 44)
              .overlay {
                Image(systemName: "mic.fill")
                  .font(.system(size: diameter * 0.44))
              }
          }
          .accessibilityLabel("Talk")
          .controlSize(.extraLarge)
          .buttonBorderShape(.circle)
          .buttonStyle(.glassProminent)
          .disabled(model.assistantInactive)
          .accessibilityHint("Starts voice with \(model.computerName).")
          .accessibilityIdentifier("talk")
        }
      }
      .frame(height: diameter)
      Color.clear.frame(height: max(72, slotHeight + 24)).overlay {
        if live {
          CallControls()
        } else if end?.reason == .microphoneDenied, let url = URL(string: UIApplication.openSettingsURLString) {
          Link("Open Settings", destination: url)
            .buttonStyle(.glass)
        } else {
          ScrollView(.horizontal) {
            HStack(spacing: 12) {
              ForEach(buttons.prefix(3), id: \.id) { button in
                Button(button.name) { model.start(.button(button.id)) }
                  .buttonStyle(.glass)
                  .controlSize(typeSize.isAccessibilitySize ? .large : .regular)
                  .font(.subheadline.weight(.medium))
                  .fixedSize()
                  .accessibilityIdentifier("button-\(button.id)")
              }
            }
            .padding(.horizontal, 8)
          }
          .scrollClipDisabled()
          .scrollBounceBehavior(.basedOnSize)
          .defaultScrollAnchor(.center, for: .alignment)
        }
      }
    }
  }
}

private struct VoiceCaption: View {
  @Environment(AppModel.self) private var model
  @Environment(\.dynamicTypeSize) private var typeSize
  let end: ConversationEnd?

  var body: some View {
    let conversation = model.conversation
    Text(verbatim: " ")
      .lineLimit(typeSize.isAccessibilitySize ? 2 : 3, reservesSpace: true)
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
        } else if let failure = model.assistantPicker.failure {
          Text(failure)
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
      Image(systemName: "mic.fill")
        .opacity(state.isLive ? 0 : 1)
        .overlay {
          if state.isLive {
            VoiceMeter()
              .aspectRatio(536 / 470, contentMode: .fit)
              .frame(height: 22)
          }
        }
    }
    .buttonStyle(.glass)
    .buttonBorderShape(.circle)
    .controlSize(.large)
    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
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
