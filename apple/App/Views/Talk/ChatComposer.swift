import NoberroKit
import SwiftUI
import UIKit

struct ChatComposer: View {
  @Environment(AppModel.self) private var model
  @Bindable var draft: ChatDraft
  let includesVoice: Bool
  @Environment(\.verticalSizeClass) private var height
  @Environment(\.dynamicTypeSize) private var type
  @FocusState.Binding var isEditing: Bool

  var body: some View {
    let canSend = draft.canSend(to: model.chat)
    // A short window keeps the message field full width: status is one line above it.
    // Only controls that need a full-height slot sit beside the field.
    let short = height == .compact && includesVoice
    let sideBySide = short && needsControls
    let layout =
      sideBySide
      ? AnyLayout(HStackLayout(spacing: 12)) : AnyLayout(VStackLayout(spacing: short ? 4 : 8))
    layout {
      ChatStatus(draft: draft, includesVoice: includesVoice, isSlim: short && !sideBySide)
        .padding(.top, short && !sideBySide ? 6 : 0)
      HStack(spacing: 8) {
        if includesVoice { VoiceControl() }
        TextField("Message", text: $draft.text, axis: .vertical)
          .lineLimit(1...(height == .compact ? 1 : type.isAccessibilitySize ? 2 : 5))
          .textFieldStyle(.plain)
          .padding(.horizontal, 14)
          .padding(.vertical, 10)
          .disabled(model.chat.assistant?.profile == nil)
          .focused($isEditing)
          .frame(minHeight: 48)
          .glassEffect(.regular, in: .rect(cornerRadius: 24))
          .accessibilityIdentifier("message")

        Button("Send", systemImage: "arrow.up", action: send)
          .labelStyle(.iconOnly)
          .buttonStyle(.glassProminent)
          .buttonBorderShape(.circle)
          .controlSize(.large)
          .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
          .disabled(!canSend)
          .keyboardShortcut(.return, modifiers: .command)
          .accessibilityIdentifier("chat-send")
      }
    }
  }

  /// Call controls, or the button to Settings after the microphone was denied.
  private var needsControls: Bool {
    let state = model.conversation.state
    if case .ended(let end) = state { return end.reason == .microphoneDenied }
    return state.isLive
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
  @Environment(\.verticalSizeClass) private var height
  let draft: ChatDraft
  let includesVoice: Bool
  let isSlim: Bool
  @State private var detail: String?

  var body: some View {
    let isLive = includesVoice && model.conversation.state.isLive
    HStack(spacing: 8) {
      if let problem {
        Button {
          detail = problem
        } label: {
          Label(problem, systemImage: "exclamationmark.circle")
            .frame(maxWidth: .infinity, minHeight: isSlim ? nil : 44, alignment: .leading)
            // A slim line keeps a full-size touch target without growing.
            .padding(.vertical, isSlim ? 12 : 0)
            .contentShape(.rect)
            .padding(.vertical, isSlim ? -12 : 0)
        }
        .accessibilityHint("Shows the full message.")
        .accessibilityIdentifier("chat-error")
      } else {
        let status = status
        Text(status)
          .foregroundStyle(isLive ? Color.primary : Color.secondary)
          .frame(maxWidth: .infinity, alignment: isLive || height == .compact ? .leading : .center)
          .accessibilityHidden(status.isEmpty)
          .accessibilityIdentifier(isLive ? "phase" : "chat-status")
      }
      if isLive {
        CallControls()
      } else if includesVoice, case .ended(let end) = model.conversation.state, end.reason == .microphoneDenied {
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
    .frame(maxWidth: .infinity, minHeight: isSlim ? nil : 52)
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
    if includesVoice, case .ended(let end) = conversation.state, conversation.computerID == model.selected?.id {
      return ConversationWording.endReason(end, computerName: model.conversationComputerName)
    }
    return nil
  }

  private var status: String {
    let conversation = model.conversation
    if includesVoice && conversation.state.isLive {
      return ConversationWording.phase(
        conversation.state, isMuted: conversation.isMuted, tool: conversation.activeTool)
    }
    if draft.isSending { return String(localized: "Sending") }
    if !model.chat.isReady { return String(localized: "Connecting") }
    if model.chat.isBusy { return String(localized: "Noberro is replying") }
    if includesVoice && height == .compact { return model.assistantPicker.title }
    return ""
  }
}
