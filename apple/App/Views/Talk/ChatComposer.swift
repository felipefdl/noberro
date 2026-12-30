import NoberroKit
import SwiftUI
import UIKit

struct ChatComposer: View {
  @Environment(AppModel.self) private var model
  @Bindable var draft: ChatDraft
  @FocusState private var isEditing: Bool

  var body: some View {
    let canSend = draft.canSend(to: model.chat)
    VStack(spacing: 6) {
      ChatStatus(draft: draft)
      HStack(spacing: 6) {
        VoiceControl()
        TextField("Message Noberro", text: $draft.text)
          .textFieldStyle(.plain)
          .disabled(model.chat.assistant?.profile == nil)
          .focused($isEditing)
          .submitLabel(.send)
          .onSubmit(send)
          .frame(minHeight: 44)
          .accessibilityIdentifier("message")

        Button(action: send) {
          Label("Send", systemImage: "arrow.up")
            .labelStyle(.iconOnly)
            .font(.body.weight(.semibold))
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .foregroundStyle(canSend ? Color(.systemBackground) : Color.secondary)
            .frame(width: 36, height: 36)
            .background(canSend ? Palette.ink : Color.secondary.opacity(0.2), in: .circle)
            .frame(width: 44, height: 44)
            .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .disabled(!canSend)
        .keyboardShortcut(.return, modifiers: .command)
        .accessibilityIdentifier("chat-send")
      }
      .padding(5)
      .glassEffect(.regular, in: .capsule)
    }
  }

  private func send() {
    guard draft.canSend(to: model.chat) else { return }
    isEditing = true
    Task { await model.send(draft) }
  }
}

/// Voice controls and delivery feedback share a fixed slot. Tap a long error to read it in full.
private struct ChatStatus: View {
  @Environment(AppModel.self) private var model
  @Environment(\.openURL) private var openURL
  let draft: ChatDraft
  @State private var detail: String?

  var body: some View {
    let isLive = model.conversation.state.isLive
    HStack(spacing: 8) {
      if let problem {
        Button {
          detail = problem
        } label: {
          Label(problem, systemImage: "exclamationmark.circle")
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(.rect)
        }
        .accessibilityHint("Shows the full message.")
        .accessibilityIdentifier("chat-error")
      } else {
        let status = status
        Text(status)
          .foregroundStyle(isLive ? Color.primary : Color.secondary)
          .minimumScaleFactor(0.75)
          .frame(maxWidth: .infinity, alignment: isLive ? .leading : .center)
          .accessibilityHidden(status.isEmpty)
          .accessibilityIdentifier(isLive ? "phase" : "chat-status")
      }
      if isLive {
        CallControls()
      } else if case .ended(let end) = model.conversation.state, end.reason == .microphoneDenied {
        Button("Open Settings", systemImage: "gear") {
          if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.glass)
        .buttonBorderShape(.circle)
        .controlSize(.large)
      }
    }
    .font(.subheadline)
    .lineLimit(1, reservesSpace: true)
    .frame(maxWidth: .infinity, minHeight: 52)
    .alert("Noberro", item: $detail) { _ in
      Button("Dismiss", role: .cancel) {}
    } message: { message in
      Text(message)
    }
  }

  private var problem: String? {
    if draft.isTooLong { return String(localized: "Shorten your message to 8192 UTF-8 bytes or less.") }
    if let failure = draft.failure ?? model.chat.error { return failure }
    guard model.chat.isReady, !model.chat.isBusy, !draft.isSending else { return nil }
    let conversation = model.conversation
    if case .ended(let end) = conversation.state, conversation.computerID == model.selected?.id {
      return ConversationWording.endReason(end, computerName: model.conversationComputerName)
    }
    return nil
  }

  private var status: String {
    let conversation = model.conversation
    if conversation.state.isLive {
      return ConversationWording.phase(
        conversation.state, isMuted: conversation.isMuted, tool: conversation.activeTool)
    }
    if draft.isSending { return String(localized: "Sending") }
    if !model.chat.isReady { return String(localized: "Connecting") }
    if model.chat.isBusy { return String(localized: "Noberro is replying") }
    return ""
  }
}
