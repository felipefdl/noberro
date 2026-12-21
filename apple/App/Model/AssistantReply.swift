import Foundation

/// Foundation parses the inline styles. Each block needs its own layout because SwiftUI Text ignores block intents.
struct AssistantReply {
  struct Block: Identifiable {
    let id: Int
    let text: AttributedString
    let kind: PresentationIntent.Kind
    let marker: String?
    let depth: Int

    var plainText: String {
      let content = String(text.characters)
      return marker.map { "\($0) \(content)" } ?? content
    }
  }

  let blocks: [Block]

  var plainText: String { blocks.map(\.plainText).joined(separator: "\n") }

  init(_ source: String) {
    let parsed = (try? AttributedString(markdown: source)) ?? AttributedString(source)
    let safe = parsed.transformingAttributes(\.imageURL, \.link) { image, link in
      image.value = nil
      guard let url = link.value else { return }
      let scheme = url.scheme?.lowercased()
      if (scheme != "https" && scheme != "http") || url.host()?.isEmpty != false {
        link.value = nil
      }
    }

    var result: [Block] = []
    for (intent, range) in safe.runs[\.presentationIntent] {
      guard let intent, let leaf = intent.components.first else { continue }
      var text = AttributedString(safe[range])
      text.presentationIntent = nil
      var marker: String?
      for (item, list) in zip(intent.components, intent.components.dropFirst()) {
        guard case .listItem(let ordinal) = item.kind else { continue }
        marker = list.kind == .orderedList ? "\(ordinal)." : "•"
        break
      }
      result.append(
        Block(id: leaf.identity, text: text, kind: leaf.kind, marker: marker, depth: intent.indentationLevel))
    }
    blocks = result.isEmpty ? [Block(id: 0, text: safe, kind: .paragraph, marker: nil, depth: 0)] : result
  }
}
