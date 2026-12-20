import NoberroKit
import Testing

@testable import Noberro

struct ActivityStepTests {
  private typealias Content = ConversationActivityAttributes.ContentState

  private let listening = Content(status: .listening, isMuted: false, activeTool: nil)
  private let ended = Content(status: .ended, isMuted: false, activeTool: nil)

  private func step(
    _ state: ConversationState, _ content: Content, following: Bool = true, activity: Bool = true,
    showing: Content? = nil
  ) -> ActivityStep {
    ActivityStep.next(
      for: ConversationSnapshot(state: state, content: content), isFollowing: following, hasActivity: activity,
      lastContent: showing)
  }

  @Test func `an end ends the activity even when what it shows does not change`() {
    #expect(step(.ended(ConversationEnd(reason: .hangup)), ended, showing: ended) == .end)
  }

  @Test func `an end ends the activity when the app already let go of it or never had one`() {
    #expect(step(.ended(ConversationEnd(reason: .error, message: "Lost")), ended, following: false) == .end)
    #expect(step(.ended(ConversationEnd(reason: .gone)), ended, activity: false) == .end)
  }

  @Test func `an open conversation without an activity requests one`() {
    #expect(step(.active(.listening), listening, activity: false) == .request)
  }

  @Test func `a conversation ended from the app gets no new activity while it closes`() {
    #expect(step(.active(.speaking), listening, following: false, activity: false) == .none)
  }

  @Test func `nothing happens before a conversation starts`() {
    #expect(step(.idle, listening, following: false, activity: false) == .none)
  }

  @Test func `changed content updates the activity and unchanged content does not`() {
    let thinking = Content(status: .thinking, isMuted: false, activeTool: "Checking agents")
    #expect(step(.active(.thinking), thinking, showing: listening) == .update)
    #expect(step(.active(.listening), listening, showing: listening) == .none)
  }

  @Test func `a mute updates the activity once`() {
    let muted = Content(status: .listening, isMuted: true, activeTool: nil)
    // The intent's own sync sends the mute.
    #expect(step(.active(.listening), muted, showing: listening) == .update)
    // The observation loop's sync, and the computer's confirmation after it, find it shown already.
    #expect(step(.active(.listening), muted, showing: muted) == .none)
  }
}
