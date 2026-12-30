import Foundation
import Testing

@testable import Noberro

struct ChatDraftTests {
  @Test func `drafts stay on the original computer and profile across an unconfirmed send`() async {
    let drafts = ChatDrafts()
    let coding = drafts.draft(computer: "studio", profile: "coding")
    coding.text = "Check the build"
    await coding.send { _ in
      let home = drafts.draft(computer: "studio", profile: "home")
      #expect(home.text.isEmpty)
      home.text = "Turn on the lights"
      throw URLError(.networkConnectionLost)
    }
    #expect(drafts.draft(computer: "office", profile: "coding").text.isEmpty)
    #expect(drafts.draft(computer: "studio", profile: "coding").text == "Check the build")
    #expect(drafts.draft(computer: "studio", profile: "home").text == "Turn on the lights")
  }

  @Test func `an acknowledgment never erases edits made while waiting for it`() async {
    let draft = ChatDraft()
    draft.text = "Check the agents"
    await draft.send { text in
      #expect(text == "Check the agents")
      draft.text = "Check the agents in the billing project"
      #expect(!draft.canSubmit)
      await draft.send { _ in Issue.record("A second turn went out before the first was accepted.") }
    }
    #expect(draft.text == "Check the agents in the billing project")
    #expect(draft.canSubmit)
  }

  @Test func `a failed send keeps the text and permits a deliberate retry`() async {
    let draft = ChatDraft()
    draft.text = "Check the build"
    await draft.send { _ in throw URLError(.networkConnectionLost) }
    #expect(draft.failure != nil)
    #expect(draft.text == "Check the build")
    await draft.send { text in #expect(text == "Check the build") }
    #expect(draft.text.isEmpty)
    #expect(draft.failure == nil)
  }

  @Test func `blank drafts and messages over the UTF-8 limit stay unsent`() {
    let draft = ChatDraft()
    draft.text = " \t\n"
    #expect(!draft.canSubmit)
    draft.text = String(repeating: "é", count: 4096)
    #expect(draft.canSubmit)
    draft.text += "!"
    #expect(draft.isTooLong)
    #expect(!draft.canSubmit)
  }
}
