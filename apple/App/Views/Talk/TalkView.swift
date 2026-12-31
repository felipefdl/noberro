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
    GeometryReader { space in
      // A half-open display always has room for both: Chat takes the leading half.
      let divided = !space.reservedRegions(kind: .division).isEmpty
      // A flat window narrower than this presents Chat as a sheet, as a phone does.
      let hasRoom = width == .regular && (divided || space.size.width >= 700)
      let showsPane = hasRoom && (showsChat || divided)
      NavigationStack {
        Group {
          if showsPane {
            Group {
              if !divided {
                // The default split switches axes when the keyboard appears in tall windows.
                // Chat floats as a panel over the stage's canvas, so no hard edge cuts the window.
                HStack(spacing: 0) {
                  VoiceStage(sharesWindow: true)
                  chat(inPane: true)
                    .frame(width: min(space.size.width / 2, 520) - 12)
                    .background(.background, in: .rect(cornerRadius: 28))
                    .clipShape(.rect(cornerRadius: 28))
                    .padding(.trailing, 12)
                    .padding(.bottom, 8)
                }
                .background { WaveBackground() }
              } else {
                ArrangementView {
                  chat(inPane: true)
                } secondary: {
                  VoiceStage(sharesWindow: true)
                }
                .arrangementViewStyle(.split)
                .background {
                  // Paint through the split's gutter from the center of the hinge.
                  GeometryReader { canvas in
                    if let fold = canvas.reservedRegions(kind: .division).first?.frame {
                      if fold.width > fold.height {
                        WaveBackground().padding(.top, fold.midY)
                      } else {
                        WaveBackground().padding(.leading, fold.midX)
                      }
                    }
                  }
                  .ignoresSafeArea()
                }
              }
            }
            .background(.background)
            .toolbarBackgroundVisibility(.hidden, for: .navigationBar)
          } else {
            VoiceStage(sharesWindow: false)
          }
        }
        .accessibilityHidden(showsChat && !hasRoom)
        .navigationTitle(title.isEmpty ? "Noberro" : title)
        .navigationSubtitle(model.computerName)
        .toolbarTitleDisplayMode(.inline)
        .toolbarRole(showsPane ? .editor : .automatic)
        .toolbar {
          if !conversation.state.isLive {
            ToolbarTitleMenu { TalkMenu() }
          }
          ToolbarItem(placement: .topBarLeading) {
            Button("Settings", systemImage: "gearshape") { showsSettings = true }
              .accessibilityIdentifier("settings")
          }
          if showsPane {
            ToolbarItem(placement: .topBarTrailing) {
              NewConversation { isEditing = false }
            }
          }
          if !(divided && hasRoom) {
            ToolbarItem(placement: .topBarTrailing) {
              Button("Chat", systemImage: "bubble.left.and.bubble.right") {
                withAnimation { showsChat.toggle() }
              }
              .accessibilityIdentifier("chat")
            }
          }
        }
        .sheet(isPresented: $showsSettings) { SettingsSheet() }
      }
      .sheet(isPresented: Binding(get: { showsChat && !hasRoom }, set: { showsChat = $0 })) {
        chatSheet
          .presentationBackground(.background)
          .presentationDetents(space.size.height / 2 >= 350 ? [.medium, .large] : [.large])
      }
    }
    .onChange(of: conversation.state) { old, new in
      announce(from: old, to: new)
    }
  }

  private func chat(inPane: Bool) -> some View {
    ChatTranscript(chat: model.chat)
      .id(model.chat.assistant?.profile?.id)
      .safeAreaBar(edge: .bottom, spacing: 0) {
        ChatComposer(draft: model.draft, includesVoice: !inPane, isEditing: $isEditing)
          .fixedSize(horizontal: false, vertical: true)
          .padding(.horizontal, 16)
          .padding(.bottom, 8)
          .background {
            if inPane { Rectangle().fill(.background) }
          }
      }
      .id(model.selected?.id)
  }

  private var chatSheet: some View {
    NavigationStack {
      chat(inPane: false)
        .toolbarMinimizationBehavior(.never, for: .navigationBar)
        .toolbarBackground(.background, for: .navigationBar)
        .toolbarBackgroundVisibility(.visible, for: .navigationBar)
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
