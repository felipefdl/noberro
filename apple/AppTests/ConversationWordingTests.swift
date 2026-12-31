import NoberroKit
import Testing

@testable import Noberro

struct ConversationWordingTests {
  @Test func `the active route reflects connected streams and identifies both when they differ`() {
    #expect(ConversationWording.activeRoute(chat: nil, voice: nil) == "Not connected")
    #expect(ConversationWording.activeRoute(chat: nil, voice: .tailcat) == "Tailcat")
    #expect(ConversationWording.activeRoute(chat: .direct, voice: nil) == "Direct")
    #expect(ConversationWording.activeRoute(chat: .tailcat, voice: .tailcat) == "Tailcat")
    #expect(ConversationWording.activeRoute(chat: .direct, voice: .tailcat) == "Chat: Direct\nVoice: Tailcat")
    #expect(ConversationWording.activeRoute(chat: .tailcat, voice: .direct) == "Chat: Tailcat\nVoice: Direct")
  }

  @Test func `the phase names the tool while thinking and the mute while listening`() {
    #expect(ConversationWording.phase(.active(.thinking), isMuted: false, tool: "Checking agents") == "Checking agents")
    #expect(ConversationWording.phase(.active(.thinking), isMuted: false, tool: nil) == "Thinking")
    #expect(ConversationWording.phase(.active(.listening), isMuted: true, tool: nil) == "Muted")
    #expect(ConversationWording.phase(.reconnecting, isMuted: false, tool: nil) == "Reconnecting")
    #expect(ConversationWording.phase(.idle, isMuted: false, tool: nil) == "Tap to talk")
  }

  @Test func `the provider's connecting and the stream's are both connecting`() {
    #expect(ConversationWording.status(.connecting) == .connecting)
    #expect(ConversationWording.status(.active(.connecting)) == .connecting)
    #expect(ConversationWording.status(.active(.reconnecting)) == .reconnecting)
    #expect(ConversationWording.status(.ended(ConversationEnd(reason: .hangup))) == .ended)
  }

  @Test func `ordinary endings say nothing, the others say why`() {
    #expect(ConversationWording.endReason(ConversationEnd(reason: .hangup), computerName: "Studio") == nil)
    #expect(ConversationWording.endReason(ConversationEnd(reason: .ended), computerName: "Studio") == nil)
    #expect(
      ConversationWording.endReason(ConversationEnd(reason: .removed), computerName: "Studio")
        == "Studio unpaired this device.")
    #expect(
      ConversationWording.endReason(ConversationEnd(reason: .notPaired), computerName: "Studio")
        == "This device isn't paired with a computer.")
    let unreachable = ConversationWording.endReason(ConversationEnd(reason: .unreachable), computerName: "Studio")
    #expect(unreachable?.hasPrefix("Couldn't reach Studio.") == true)
    let localNetwork = ConversationWording.endReason(
      ConversationEnd(reason: .localNetworkDenied), computerName: "Studio")
    #expect(localNetwork?.contains("Settings, Privacy & Security, Local Network") == true)
    #expect(localNetwork?.contains("Couldn't reach") == false)
    #expect(
      ConversationWording.endReason(
        ConversationEnd(reason: .error, message: "The model refused."), computerName: "Studio")
        == "The model refused.")
  }

  @Test func `announcements stay quiet while the assistant speaks and on a tapped start`() {
    func announce(_ old: ConversationState, _ new: ConversationState, tool: String? = nil) -> String? {
      ConversationWording.announcement(from: old, to: new, isMuted: false, tool: tool, computerName: "Studio")
    }
    #expect(announce(.idle, .connecting) == nil)
    #expect(announce(.active(.thinking), .active(.speaking)) == nil)
    #expect(announce(.active(.speaking), .active(.listening)) == "Listening")
    #expect(announce(.active(.listening), .active(.thinking), tool: "Checking agents") == "Checking agents")
    #expect(announce(.active(.listening), .ended(ConversationEnd(reason: .hangup))) == "Conversation ended")
    #expect(announce(.active(.listening), .active(.listening)) == nil)
  }
}
