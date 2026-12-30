import Foundation
import NoberroKit
import Testing

@testable import NoberroWatch

struct PresentationTests {
  @Test func `each phase has its own title and the meter follows the talker`() {
    let listening = TalkStatus(.active(.listening))
    let speaking = TalkStatus(.active(.speaking))
    let levels = AudioLevels(input: 0.3, output: 0.8)

    #expect(listening.title == "Listening")
    #expect(listening.level(levels) == Double(Float(0.3)))
    #expect(speaking.level(levels) == Double(Float(0.8)))
    #expect(TalkStatus(.active(.thinking)).level(levels) == 0)
  }

  @Test func `muted listening stays live and ignores the microphone until unmuted`() {
    let muted = TalkStatus(.active(.listening), isMuted: true)
    let unmuted = TalkStatus(.active(.listening), isMuted: false)
    let levels = AudioLevels(input: 0.3, output: 0.8)

    #expect(muted.title == "Muted")
    #expect(muted.symbol == "mic.slash.fill")
    #expect(muted.tone == .waiting)
    #expect(muted.symbolMotion == .still)
    #expect(muted.isLive)
    #expect(muted.level(levels) == 0)
    #expect(unmuted.title == "Listening")
    #expect(unmuted.level(levels) == Double(Float(0.3)))
  }

  @Test func `muting changes nothing outside listening`() {
    let states: [ConversationState] = [
      .idle, .connecting, .active(.connecting), .reconnecting, .active(.reconnecting), .active(.thinking),
      .active(.speaking), .ended(ConversationEnd(reason: .hangup)),
    ]
    for state in states {
      #expect(TalkStatus(state, isMuted: true) == TalkStatus(state))
    }

    let speaking = TalkStatus(.active(.speaking), isMuted: true)
    #expect(speaking.level(AudioLevels(input: 0.3, output: 0.8)) == Double(Float(0.8)))
  }

  @Test func `the device's stream and the voice provider read the same`() {
    #expect(TalkStatus(.connecting) == TalkStatus(.active(.connecting)))
    #expect(TalkStatus(.reconnecting) == TalkStatus(.active(.reconnecting)))
    #expect(TalkStatus(.reconnecting).isLive)
    #expect(!TalkStatus(.ended(ConversationEnd(reason: .gone))).isLive)
  }

  @Test(arguments: [EndReason.ended, .hangup])
  func `plain endings say nothing`(reason: EndReason) {
    #expect(Messages.ending(ConversationEnd(reason: reason), computer: "Studio") == nil)
  }

  @Test(arguments: [
    EndReason.replaced, .removed, .gone, .error, .unreachable, .connectionLost, .microphoneDenied,
    .localNetworkDenied, .audioFailed, .notPaired,
  ])
  func `other endings say why`(reason: EndReason) {
    let text = Messages.ending(ConversationEnd(reason: reason), computer: "Studio")
    #expect(text?.isEmpty == false)
  }

  @Test func `the computer's own error message wins`() {
    let end = ConversationEnd(reason: .error, message: "The voice provider refused the key.")
    #expect(Messages.ending(end, computer: "Studio") == "The voice provider refused the key.")
  }

  @Test func `only removal and a lost pairing return to pairing`() {
    let all: [EndReason] = [
      .ended, .hangup, .replaced, .removed, .gone, .error, .unreachable, .connectionLost, .microphoneDenied,
      .localNetworkDenied, .audioFailed, .notPaired,
    ]
    let unpairing = all.filter { Messages.unpairs(ConversationEnd(reason: $0)) }
    #expect(Set(unpairing) == [.removed, .notPaired])
  }

  @Test func `the phone's own errors are passed on`() {
    let text = Messages.pairingFailure(
      CompanionPairingError.phone("The pairing code has expired."), computer: nil, phoneAppInstalled: true)
    #expect(text == "Your iPhone couldn't get a pairing code. The pairing code has expired.")
  }

  @Test func `an unpaired phone is not mistaken for this watch`() {
    let text = Messages.pairingFailure(CompanionPairingError.phoneNotPaired, computer: nil, phoneAppInstalled: true)
    #expect(text.contains("iPhone"))
    #expect(!text.contains("This device"))
  }

  @Test func `an iPhone without local network access is told apart from an unreachable computer`() {
    let text = Messages.pairingFailure(
      CompanionPairingError.phoneLocalNetworkDenied, computer: nil, phoneAppInstalled: true)
    #expect(text.contains("Settings, Privacy & Security, Local Network"))
    #expect(!text.contains("network, or keep"))
  }

  @Test func `widget links start the right conversation`() throws {
    #expect(DeepLink.start(for: try #require(URL(string: "noberro://talk"))) == .talk)
    #expect(DeepLink.start(for: try #require(URL(string: "noberro://button/summary"))) == .button("summary"))
    #expect(DeepLink.start(for: try #require(URL(string: "noberro://button"))) == nil)
    #expect(DeepLink.start(for: try #require(URL(string: "noberro://pair?v=1"))) == nil)
    #expect(DeepLink.start(for: try #require(URL(string: "https://talk"))) == nil)
  }
}
