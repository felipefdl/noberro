import NoberroKit
import SwiftUI

/// Display only the computer's lines. A spoken turn also arrives over the voice stream, but belongs here just once.
struct ChatTranscript: View {
  let chat: Chat
  #if os(watchOS)
    @State private var position = ScrollPosition(idType: TranscriptLine.ID.self, edge: .bottom)
  #endif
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
      #if os(watchOS)
        .scrollTargetLayout()
      #endif
      .padding(.vertical, rowSpacing / 2)
    }
    .defaultScrollAnchor(.bottom, for: .initialOffset)
    #if os(iOS)
      .contentMargins(.horizontal, 16, for: .scrollContent)
      .scrollDismissesKeyboard(.interactively)
      .scrollBounceBehavior(.always)
      .scrollEdgeEffectStyle(.hard, for: .top)
      .scrollEdgeEffectStyle(.soft, for: .bottom)
    #else
      .scrollPosition($position)
    #endif
    .defaultScrollAnchor(followsLatest ? .bottom : nil, for: .sizeChanges)
    .defaultScrollAnchor(.bottom, for: .alignment)
    .onScrollPhaseChange { _, phase, context in
      // Don't pull someone reading earlier turns back down on every word of a streaming answer.
      let geometry = context.geometry
      followsLatest = phase == .idle && geometry.visibleRect.maxY >= geometry.contentSize.height - 8
    }
    #if os(watchOS)
      .onChange(of: chat.lines.last) { _, line in
        if line == nil { followsLatest = true }
        if followsLatest { position.scrollTo(edge: .bottom) }
      }
    #else
      .onChange(of: chat.lines.isEmpty) { _, empty in
        if empty { followsLatest = true }
      }
    #endif
    .overlay {
      if chat.isReady && chat.lines.isEmpty && !chat.isBusy && chat.error == nil {
        #if os(iOS)
          ChatInvitation()
            .allowsHitTesting(false)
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
      let title = Text("Start a chat")
        .font(.title2.weight(.medium))
        .multilineTextAlignment(.center)
        .accessibilityIdentifier("empty-chat")
      ViewThatFits(in: .vertical) {
        VStack(spacing: 16) {
          MarkTile(heights: .resting)
            .aspectRatio(1, contentMode: .fit)
            .frame(height: 64)
            .accessibilityHidden(true)
          title
        }
        title
        Color.clear
      }
      .padding(.horizontal)
    }
  }
#endif

private struct TranscriptRow: View {
  let line: TranscriptLine

  var body: some View {
    let isUser = line.role == .user
    VStack(alignment: .leading) {
      if isUser {
        Text(line.text)
          .fixedSize(horizontal: false, vertical: true)
          .accessibilityLabel("You: \(line.text)")
          .accessibilityIdentifier("user-message")
      } else {
        AssistantMessage(source: line.text)
      }
    }
    .font(.body)
    .accessibilityAddTraits(line.isFinal ? [] : .updatesFrequently)
    #if os(iOS)
      .textSelection(.enabled)
      .lineSpacing(3)
      .padding(.horizontal, isUser ? 16 : 0)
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

private struct AssistantMessage: View {
  let source: String

  var body: some View {
    let reply = AssistantReply(source)
    VStack(alignment: .leading, spacing: 6) {
      ForEach(reply.blocks) { block in
        let first = block.id == reply.blocks.first?.id
        HStack(alignment: .firstTextBaseline, spacing: 6) {
          if let marker = block.marker {
            Text(marker)
              .fixedSize()
              .accessibilityHidden(true)
          }
          let text = Text(block.text)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityLabel(first ? Text("Noberro: \(block.plainText)") : Text(block.plainText))
            .accessibilityIdentifier("assistant-message", isEnabled: first)
          switch block.kind {
          case .header(let level):
            text.font(level == 1 ? .title3.bold() : .headline)
              .accessibilityAddTraits(.isHeader)
          case .codeBlock:
            text.font(.callout.monospaced())
          default:
            text
          }
        }
        .padding(.leading, CGFloat(min(block.depth, 2)) * 12)
        .padding(.top, !first && block.marker == nil ? 6 : 0)
      }
    }
  }
}
