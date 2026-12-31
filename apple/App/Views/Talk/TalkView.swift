import NoberroKit
import SwiftUI

/// Switching views never opens or closes the microphone.
struct TalkView: View {
  @Environment(AppModel.self) private var model
  @Environment(\.horizontalSizeClass) private var width
  @State private var showsChat = false
  @State private var showsSettings = false
  @FocusState private var isEditing: Bool

  var body: some View {
    let conversation = model.conversation
    let title = model.assistantPicker.title
    NavigationStack {
      VoiceStage()
        .accessibilityHidden(showsChat && width == .compact)
        .navigationTitle(title.isEmpty ? "Noberro" : title)
        .navigationSubtitle(model.computerName)
        .toolbarTitleDisplayMode(.inline)
        .toolbar {
          if !conversation.state.isLive {
            ToolbarTitleMenu { TalkMenu() }
          }
          ToolbarItem(placement: .topBarLeading) {
            Button("Settings", systemImage: "gearshape") { showsSettings = true }
              .accessibilityIdentifier("settings")
          }
          ToolbarItem(placement: .topBarTrailing) {
            Button("Chat", systemImage: "bubble.left.and.bubble.right") { showsChat.toggle() }
              .accessibilityIdentifier("chat")
          }
        }
        .sheet(isPresented: $showsSettings) { SettingsSheet() }
    }
    .inspector(isPresented: $showsChat) {
      NavigationStack {
        VStack(spacing: 8) {
          ChatTranscript(chat: model.chat)
            .id(model.chat.assistant?.profile?.id)
            .scrollDismissesKeyboard(.interactively)
          ChatComposer(draft: model.draft, includesVoice: width == .compact, isEditing: $isEditing)
            .fixedSize(horizontal: false, vertical: true)
        }
        .id(model.selected?.id)
        .padding(.horizontal)
        .padding(.bottom, 8)
        .navigationTitle("Chat")
        .toolbarTitleDisplayMode(.inline)
        .toolbar {
          ToolbarItem(placement: .cancellationAction) {
            Button("Close chat", systemImage: "xmark") { showsChat = false }
              .accessibilityIdentifier("close-chat")
          }
          ToolbarItem(placement: .primaryAction) {
            NewConversation { isEditing = false }
          }
        }
      }
      .presentationDetents([.medium, .large])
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

private struct NewConversation: View {
  @Environment(AppModel.self) private var model
  private struct ResetTarget {
    let computer: PairedLink
    let profile: AssistantProfile
    let stream: UUID
  }

  @State private var resetting: ResetTarget?
  let dismissKeyboard: () -> Void

  var body: some View {
    let chat = model.chat
    Button {
      if let computer = model.selected, let profile = chat.assistant?.profile, let stream = chat.streamID {
        dismissKeyboard()
        resetting = ResetTarget(computer: computer, profile: profile, stream: stream)
      }
    } label: {
      Label("New conversation", systemImage: "square.and.pencil")
    }
    .disabled(!chat.isReady || model.draft.isSending)
    .accessibilityIdentifier("new-conversation")
    .confirmationDialog("Start a new conversation?", item: $resetting, titleVisibility: .visible) { target in
      Button("Start over", role: .destructive) {
        guard target.computer.id == model.selected?.id, target.profile == chat.assistant?.profile,
          target.stream == chat.streamID, chat.isReady, !model.draft.isSending
        else { return }
        chat.reset()
      }
      Button("Cancel", role: .cancel) {}
    } message: { target in
      Text(
        "This clears the conversation and memory for \(target.profile.name) on \(target.computer.computerName) and all connected devices."
      )
    }
    .onChange(of: chat.streamID) { resetting = nil }
    .onChange(of: chat.assistant?.profile) { resetting = nil }
  }
}
