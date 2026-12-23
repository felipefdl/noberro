import NoberroKit
import SwiftUI

/// Switching views never opens or closes the microphone.
struct TalkView: View {
  @Environment(AppModel.self) private var model
  @State private var showsChat = false

  var body: some View {
    let conversation = model.conversation
    VStack(spacing: 0) {
      TalkHeader(showsChat: $showsChat)
        .layoutPriority(1)
      if showsChat {
        ChatTranscript(chat: model.chat)
          .scrollDismissesKeyboard(.interactively)
        ChatComposer(draft: model.draft)
          .fixedSize(horizontal: false, vertical: true)
          .layoutPriority(2)
      } else {
        VoiceStage()
          .frame(maxWidth: .infinity, maxHeight: .infinity)
        Button("Chat", systemImage: "bubble.left.and.bubble.right") {
          showsChat = true
        }
        .buttonStyle(.glass)
        .controlSize(.large)
        .accessibilityHint("Read the conversation or type a message.")
        .accessibilityIdentifier("open-chat")
        .layoutPriority(2)
      }
    }
    // Switching computers resets scroll position and focus, not the choice to type.
    .id(model.selected?.id)
    .padding(.horizontal, 16)
    .padding(.vertical, 6)
    .frame(maxWidth: 560)
    .frame(maxWidth: .infinity)
    .background {
      if !showsChat || conversation.state.isLive {
        WaveBackground().opacity(showsChat ? 0.5 : 1)
      }
    }
    .onChange(of: conversation.state) { old, new in
      announce(from: old, to: new)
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

private struct TalkHeader: View {
  @Environment(AppModel.self) private var model
  @Binding var showsChat: Bool
  @State private var showsSettings = false
  @State private var resetting: PairedLink?

  var body: some View {
    let isLive = model.conversation.state.isLive
    let chat = model.chat
    HStack(spacing: 2) {
      ComputerSwitcher()
      Spacer(minLength: 4)
      Button {
        model.start(.brief)
      } label: {
        ViewThatFits(in: .horizontal) {
          Text("Catch me up")
            .font(.subheadline.weight(.medium))
            .fixedSize()
            .padding(.horizontal, 8)
          Image(systemName: "text.bubble")
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        }
        .frame(minWidth: 44, minHeight: 44)
        .contentShape(.rect)
      }
      .foregroundStyle(Palette.ink)
      .opacity(isLive ? 0 : 1)
      .allowsHitTesting(!isLive)
      .accessibilityHidden(isLive)
      .accessibilityLabel("Catch me up")
      .accessibilityHint("Starts a conversation that begins with what happened while you were away.")
      .accessibilityIdentifier("catch-up")

      if showsChat {
        Button {
          resetting = model.selected
        } label: {
          Label("New conversation", systemImage: "square.and.pencil")
            .labelStyle(.iconOnly)
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .frame(width: 44, height: 44)
            .contentShape(.rect)
        }
        .disabled(!chat.isReady || model.draft.isSending)
        .accessibilityIdentifier("new-conversation")
        .confirmationDialog("Start a new conversation?", item: $resetting, titleVisibility: .visible) { computer in
          Button("Start over", role: .destructive) {
            guard computer.id == model.selected?.id, chat.isReady, !model.draft.isSending else { return }
            chat.reset()
          }
          Button("Cancel", role: .cancel) {}
        } message: { computer in
          Text("This clears the conversation and its memory on \(computer.computerName) and all connected devices.")
        }
      }

      Button {
        showsSettings = true
      } label: {
        Label("Settings", systemImage: "gearshape")
          .labelStyle(.iconOnly)
          .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
          .frame(width: 44, height: 44)
          .contentShape(.rect)
      }
      .accessibilityIdentifier("settings")

      if showsChat {
        Button {
          showsChat = false
        } label: {
          Label("Back to voice", systemImage: "xmark")
            .labelStyle(.iconOnly)
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .frame(width: 44, height: 44)
            .contentShape(.rect)
        }
        .accessibilityIdentifier("show-voice")
      }
    }
    .font(.body)
    .buttonStyle(.plain)
    .sheet(isPresented: $showsSettings) {
      SettingsSheet()
    }
    .onChange(of: model.notificationChatID, initial: true) {
      guard let id = model.notificationChatID, id == model.selected?.deviceID else { return }
      model.notificationChatID = nil
      showsSettings = false
      resetting = nil
      showsChat = true
    }
  }
}
