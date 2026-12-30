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
          .id(model.chat.assistant?.profile?.id)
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
  private struct ResetTarget {
    let computer: PairedLink
    let profile: AssistantProfile
    let stream: UUID
  }

  @State private var resetting: ResetTarget?

  var body: some View {
    let isLive = model.conversation.state.isLive
    let chat = model.chat
    let buttons = model.assistant?.buttons ?? []
    VStack(alignment: .leading, spacing: 0) {
      HStack(spacing: 2) {
        ComputerSwitcher()
        Spacer(minLength: 4)

        if showsChat {
          Button {
            if let computer = model.selected, let profile = chat.assistant?.profile, let stream = chat.streamID {
              resetting = ResetTarget(computer: computer, profile: profile, stream: stream)
            }
          } label: {
            Label("New conversation", systemImage: "square.and.pencil")
              .labelStyle(.iconOnly)
              .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
              .frame(width: 44, height: 44)
              .contentShape(.rect)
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
      Text(model.assistant?.title ?? "")
        .font(.subheadline)
        .foregroundStyle(.secondary)
        .lineLimit(1, reservesSpace: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier("assistant-profile")
      HStack(spacing: 6) {
        ForEach(0..<3) { slot in
          Color.clear
            .frame(height: 44)
            .overlay {
              if !isLive, buttons.indices.contains(slot) {
                let button = buttons[slot]
                Button {
                  model.start(.button(button.id))
                } label: {
                  Label(button.name, systemImage: "play.fill")
                    .font(.subheadline.weight(.medium))
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .contentShape(.rect)
                }
                .foregroundStyle(Palette.ink)
                .accessibilityIdentifier("button-\(button.id)")
              }
            }
        }
      }
    }
    .onChange(of: chat.streamID) { resetting = nil }
    .onChange(of: chat.assistant?.profile) { resetting = nil }
    .font(.body)
    .buttonStyle(.plain)
    .sheet(isPresented: $showsSettings) {
      SettingsSheet()
    }
  }
}
