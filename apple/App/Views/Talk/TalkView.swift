import NoberroKit
import SwiftUI
import UIKit

/// The one screen while paired: who it talks to, the control that starts a conversation, and the open one.
struct TalkView: View {
  @Environment(AppModel.self) private var model
  @State private var showsSettings = false

  var body: some View {
    let conversation = model.conversation
    FillingScrollView {
      VStack(spacing: 0) {
        header
        Spacer(minLength: 32)
        VoiceControl()
          .frame(width: 216, height: 216)
        StatusText()
          .padding(.top, 28)
        Spacer(minLength: 32)
        controls
      }
      .padding(.horizontal, 24)
      .padding(.vertical, 16)
      .frame(maxWidth: 560)
      .frame(maxWidth: .infinity)
    }
    .background { WaveBackground() }
    .sheet(isPresented: $showsSettings) {
      SettingsSheet()
    }
    .onChange(of: conversation.state) { old, new in
      announce(from: old, to: new)
    }
  }

  /// The computer, then Catch me up while no conversation is open, and Settings. The computer's name gives way first.
  private var header: some View {
    let isLive = model.conversation.state.isLive
    return HStack(alignment: .center, spacing: 8) {
      ComputerSwitcher()
      Spacer(minLength: 8)
      Button {
        model.start(.brief)
      } label: {
        Label("Catch me up", systemImage: "text.bubble")
          .font(.subheadline.weight(.semibold))
          .lineLimit(1)
          .frame(minHeight: 44)
      }
      .buttonStyle(.glass)
      .fixedSize()
      .layoutPriority(1)
      .opacity(isLive ? 0 : 1)
      .allowsHitTesting(!isLive)
      .accessibilityHidden(isLive)
      .accessibilityHint("Starts a conversation that begins with what happened while you were away.")
      .accessibilityIdentifier("catch-up")

      Button {
        showsSettings = true
      } label: {
        Image(systemName: "gearshape")
          .font(.title3)
          .frame(minWidth: 44, minHeight: 44)
      }
      .buttonStyle(.glass)
      .buttonBorderShape(.circle)
      .fixedSize()
      .layoutPriority(1)
      .accessibilityLabel("Settings")
      .accessibilityIdentifier("settings")
    }
  }

  /// Audio, End, and Mute while a conversation is open; when the microphone was refused, the way to Settings; in the
  /// same reserved slot.
  private var controls: some View {
    let isLive = model.conversation.state.isLive
    let showsSettingsLink = !isLive && isMicrophoneDenied
    return ZStack {
      CallControls()
        .opacity(isLive ? 1 : 0)
        .allowsHitTesting(isLive)
        .accessibilityHidden(!isLive)

      Button {
        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
      } label: {
        Label("Open Settings", systemImage: "gear")
          .font(.headline)
      }
      .buttonStyle(.glass)
      .controlSize(.large)
      .opacity(showsSettingsLink ? 1 : 0)
      .allowsHitTesting(showsSettingsLink)
      .accessibilityHidden(!showsSettingsLink)
    }
  }

  private var isMicrophoneDenied: Bool {
    if case .ended(let end) = model.conversation.state { end.reason == .microphoneDenied } else { false }
  }

  private func announce(from old: ConversationState, to new: ConversationState) {
    let conversation = model.conversation
    guard
      let text = ConversationWording.announcement(
        from: old, to: new, isMuted: conversation.isMuted, tool: conversation.activeTool,
        computerName: model.conversationComputerName)
    else { return }
    var announcement = AttributedString(text)
    announcement.accessibilitySpeechAnnouncementPriority = .low
    AccessibilityNotification.Announcement(announcement).post()
  }
}

/// The phase and the last line said, or why the conversation ended, in fixed space.
private struct StatusText: View {
  @Environment(AppModel.self) private var model

  var body: some View {
    let conversation = model.conversation
    VStack(spacing: 10) {
      Text(
        ConversationWording.phase(conversation.state, isMuted: conversation.isMuted, tool: conversation.activeTool)
      )
      .font(.title3.weight(.semibold))
      .lineLimit(1)
      .minimumScaleFactor(0.7)
      .contentTransition(.opacity)
      .accessibilityIdentifier("phase")

      // A space keeps the three reserved lines when there is nothing to show; an empty text has no height.
      Text(caption.isEmpty ? " " : caption)
        .font(.body)
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
        .lineLimit(3, reservesSpace: true)
        .truncationMode(.head)
        .accessibilityHidden(caption.isEmpty)
        .accessibilityIdentifier("caption")
    }
    .frame(maxWidth: .infinity)
  }

  private var caption: String {
    let conversation = model.conversation
    switch conversation.state {
    case .ended(let end):
      return ConversationWording.endReason(end, computerName: model.conversationComputerName) ?? ""
    case .idle:
      return ""
    default:
      return conversation.transcript.last?.text ?? ""
    }
  }
}
