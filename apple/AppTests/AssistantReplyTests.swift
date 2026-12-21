import Foundation
import Testing

@testable import Noberro

struct AssistantReplyTests {
  @Test func `mixed inline styles stay together in list items and the watch preview has no markup`() throws {
    let reply = AssistantReply("**Done**\n- **Atlas**: *ready*\n- `build`\n\n1. Review\n2. Publish")
    #expect(reply.plainText == "Done\n• Atlas: ready\n• build\n1. Review\n2. Publish")
    let item = try #require(reply.blocks.first { $0.marker == "•" })
    #expect(item.text.runs.first?.inlinePresentationIntent?.contains(.stronglyEmphasized) == true)
    #expect(item.text.runs.last?.inlinePresentationIntent?.contains(.emphasized) == true)
  }

  @Test func `an unfinished code fence preserves indentation and literal Markdown while streaming`() throws {
    let reply = AssistantReply("# Example\n\n```swift\n  print(\"**literal**\")\n  return")
    let code = try #require(reply.blocks.last)
    #expect(code.kind == .codeBlock(languageHint: "swift"))
    #expect(code.plainText.hasPrefix("  print(\"**literal**\")\n  return"))
  }

  @Test func `only web links are active and remote images stay inert`() throws {
    let reply = AssistantReply(
      "[Docs](https://example.com) [Local](file:///tmp/a) [App](noberro://talk) ![Chart](https://example.com/a)")
    let text = try #require(reply.blocks.first?.text)
    #expect(text.runs.compactMap { $0.link?.absoluteString } == ["https://example.com"])
    #expect(!text.runs.contains { $0.imageURL != nil })
    #expect(reply.plainText.hasPrefix("Docs Local App"))
  }
}
