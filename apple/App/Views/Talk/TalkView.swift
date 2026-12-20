import NoberroKit
import SwiftUI
import UIKit

/// The one screen while paired: who it talks to, the control that starts a conversation, and the open one.
struct TalkView: View {
  @Environment(AppModel.self) private var model
  @State private var showsSettings = false
  @ScaledMetric(relativeTo: .title3) private var controlsHeight = 56.0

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
          .frame(minHeight: controlsHeight)
      }
      .padding(.horizontal, 24)
      .padding(.vertical, 16)
      .frame(maxWidth: 560)
      .frame(maxWidth: .infinity)
    }
    .sheet(isPresented: $showsSettings) {
      SettingsSheet()
    }
    .onChange(of: conversation.state) { old, new in
      announce(from: old, to: new)
    }
  }

  private var header: some View {
    HStack(alignment: .firstTextBaseline) {
      ComputerSwitcher()
      Spacer(minLength: 16)
      Button {
        showsSettings = true
      } label: {
        Image(systemName: "gearshape")
          .font(.title3)
          .frame(minWidth: 44, minHeight: 44)
      }
      .buttonStyle(.glass)
      .buttonBorderShape(.circle)
      .accessibilityLabel("Settings")
      .accessibilityIdentifier("settings")
    }
  }

  /// Mute and End while a conversation is open, otherwise the catch-up start, in the same reserved row.
  private var controls: some View {
    let conversation = model.conversation
    let isLive = conversation.state.isLive
    return ZStack {
      HStack(spacing: 16) {
        Button {
          model.setMuted(!conversation.isMuted)
        } label: {
          Label(
            conversation.isMuted ? "Unmute" : "Mute",
            systemImage: conversation.isMuted ? "mic.slash.fill" : "mic.fill"
          )
          .frame(maxWidth: .infinity)
        }
        .buttonStyle(.glass)
        .accessibilityLabel("Mute")
        .accessibilityValue(conversation.isMuted ? "On" : "Off")
        .accessibilityIdentifier("mute")

        Button(role: .destructive) {
          model.end()
        } label: {
          Label("End", systemImage: "xmark")
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(.glassProminent)
        .tint(.red)
        .accessibilityLabel("End conversation")
        .accessibilityIdentifier("end")
      }
      .opacity(isLive ? 1 : 0)
      .allowsHitTesting(isLive)
      .accessibilityHidden(!isLive)

      idleAction
        .opacity(isLive ? 0 : 1)
        .allowsHitTesting(!isLive)
        .accessibilityHidden(isLive)
    }
    .controlSize(.large)
    .font(.headline)
  }

  @ViewBuilder private var idleAction: some View {
    if case .ended(let end) = model.conversation.state, end.reason == .microphoneDenied {
      Button {
        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
      } label: {
        Label("Open Settings", systemImage: "gear")
          .frame(maxWidth: .infinity)
      }
      .buttonStyle(.glass)
    } else {
      Button {
        model.start(.brief)
      } label: {
        Label("Catch me up", systemImage: "text.bubble")
          .frame(maxWidth: .infinity)
      }
      .buttonStyle(.glass)
      .accessibilityHint("Starts a conversation that begins with what happened while you were away.")
      .accessibilityIdentifier("catch-up")
    }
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
