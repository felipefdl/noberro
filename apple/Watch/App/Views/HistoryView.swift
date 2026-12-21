import NoberroKit
import SwiftUI

/// The foreground observer already feeds the idle screen. Opening history never starts or replaces voice.
struct HistoryView: View {
  @Environment(Chat.self) private var chat

  var body: some View {
    ChatTranscript(chat: chat)
      .privacySensitive()
      .overlay {
        if chat.lines.isEmpty {
          if let error = chat.error {
            ScrollView {
              Text(error)
                .font(.footnote)
                .multilineTextAlignment(.center)
            }
          } else if !chat.isReady || chat.isBusy {
            ProgressView()
              .accessibilityLabel(chat.isBusy ? "Noberro is replying" : "Connecting")
          }
        }
      }
      .navigationTitle(chat.error != nil && !chat.isReady ? "Offline" : "Conversation")
  }
}
