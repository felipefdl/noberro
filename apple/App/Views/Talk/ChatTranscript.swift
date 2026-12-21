import NoberroKit
import SwiftUI

/// Display only the computer's lines. A spoken turn also arrives over the voice stream, but belongs here just once.
struct ChatTranscript: View {
  let chat: Chat
  @State private var position = ScrollPosition(edge: .bottom)
  @State private var followsLatest = true

  #if os(iOS)
    private let rowSpacing: CGFloat = 24
  #else
    private let rowSpacing: CGFloat = 14
  #endif

  var body: some View {
    ScrollView {
      LazyVStack(spacing: rowSpacing) {
        ForEach(chat.lines) { line in
          TranscriptRow(line: line)
        }
      }
      .padding(.vertical, rowSpacing / 2)
    }
    .defaultScrollAnchor(.bottom, for: .initialOffset)
    #if os(iOS)
      .defaultScrollAnchor(.top, for: .alignment)
    #else
      .defaultScrollAnchor(.bottom, for: .alignment)
    #endif
    .defaultScrollAnchor(followsLatest ? .bottom : nil, for: .sizeChanges)
    .scrollPosition($position)
    .onScrollPhaseChange { _, phase, context in
      // Don't pull someone reading earlier turns back down on every word of a streaming answer.
      let geometry = context.geometry
      followsLatest = phase == .idle && geometry.visibleRect.maxY >= geometry.contentSize.height - 8
    }
    .onChange(of: chat.lines.last) { _, line in
      if line == nil { followsLatest = true }
      if followsLatest { position.scrollTo(edge: .bottom) }
    }
    .overlay {
      if chat.isReady && chat.lines.isEmpty && !chat.isBusy && chat.error == nil {
        #if os(iOS)
          ChatInvitation()
        #else
          Text("No messages yet")
            .font(.subheadline)
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .accessibilityIdentifier("empty-chat")
        #endif
      }
    }
  }
}

#if os(iOS)
  private struct ChatInvitation: View {
    var body: some View {
      let title = Text("Ask about your agents")
        .font(.title2.weight(.medium))
        .multilineTextAlignment(.center)
        .accessibilityIdentifier("empty-chat")
      ViewThatFits(in: .vertical) {
        VStack(spacing: 18) {
          MarkTile(heights: .resting)
            .frame(width: 64, height: 64)
            .accessibilityHidden(true)
          title
        }
        title
      }
      .padding(.horizontal)
    }
  }
#endif

private struct TranscriptRow: View {
  let line: TranscriptLine

  var body: some View {
    let isUser = line.role == .user
    Text(line.text)
      .font(.body)
      .fixedSize(horizontal: false, vertical: true)
      .accessibilityLabel(isUser ? Text("You: \(line.text)") : Text("Noberro: \(line.text)"))
      .accessibilityAddTraits(line.isFinal ? [] : .updatesFrequently)
      .accessibilityIdentifier(isUser ? "user-message" : "assistant-message")
      #if os(iOS)
        .textSelection(.enabled)
        .lineSpacing(3)
        .padding(.horizontal, isUser ? 16 : 4)
        .padding(.vertical, isUser ? 11 : 0)
        .background(Palette.ink.opacity(isUser ? 0.12 : 0), in: .rect(cornerRadius: 21))
        .padding(.leading, isUser ? 40 : 0)
      #else
        .padding(.horizontal, isUser ? 9 : 4)
        .padding(.vertical, isUser ? 6 : 0)
        .background(Palette.color(.listening).opacity(isUser ? 0.18 : 0), in: .rect(cornerRadius: 14))
      #endif
      .frame(maxWidth: .infinity, alignment: isUser ? .trailing : .leading)
  }
}
