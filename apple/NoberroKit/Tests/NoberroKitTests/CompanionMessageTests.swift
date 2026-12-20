import Foundation
import Testing

@testable import NoberroKit

struct CompanionMessageTests {
  @Test(arguments: [CompanionMessage.Request.computers, .offer("5a0f")])
  func `a request reads back as itself`(request: CompanionMessage.Request) {
    #expect(CompanionMessage.request(in: CompanionMessage.encode(request)) == request)
  }

  @Test func `an offer request names its computer on the wire`() throws {
    let object = try JSONSerialization.jsonObject(with: CompanionMessage.encode(.offer("5a0f"))) as? [String: String]
    #expect(object == ["request": "pairing-offer", "computer": "5a0f"])
  }

  @Test func `an offer request without a computer, or another request, is not understood`() {
    #expect(CompanionMessage.request(in: Data(#"{"request":"pairing-offer"}"#.utf8)) == nil)
    #expect(CompanionMessage.request(in: Data(#"{"request":"pairing-offer","computer":""}"#.utf8)) == nil)
    #expect(CompanionMessage.request(in: Data(#"{"request":"other"}"#.utf8)) == nil)
    #expect(CompanionMessage.request(in: Data("not json".utf8)) == nil)
  }

  @Test func `a reply carries the computers in order`() throws {
    let computers = [CompanionComputer(id: "0f", name: "Office"), CompanionComputer(id: "5a", name: "Studio")]
    #expect(try CompanionMessage.parseComputers(CompanionMessage.reply(computers: computers)) == computers)
    #expect(try CompanionMessage.parseComputers(CompanionMessage.reply(computers: [])).isEmpty)
  }

  @Test func `a reply carries the offer`() throws {
    #expect(try CompanionMessage.parseOffer(CompanionMessage.reply(uri: "noberro://pair?v=1")) == "noberro://pair?v=1")
  }

  @Test(arguments: [
    (PairingError.notPaired, CompanionPairingError.phoneNotPaired),
    (.damagedPairing, .phoneNotPaired),
    (.rejected(status: 401, message: "unknown device"), .phoneNotPaired),
    (.unreachable("No route to host"), .computerUnreachable("No route to host")),
    (.localNetworkDenied, .phoneLocalNetworkDenied),
    (.rejected(status: 500, message: "store failed"), .phone("store failed")),
  ])
  func `a failure reply says whose problem it is`(failure: PairingError, expected: CompanionPairingError) {
    let reply = CompanionMessage.reply(failure: failure)
    #expect(throws: expected) { try CompanionMessage.parseOffer(reply) }
    #expect(throws: expected) { try CompanionMessage.parseComputers(reply) }
  }

  @Test func `a reply that is neither an answer nor an error is not understood`() {
    #expect(throws: CompanionPairingError.invalidReply) { try CompanionMessage.parseOffer(Data("{}".utf8)) }
    #expect(throws: CompanionPairingError.invalidReply) {
      try CompanionMessage.parseComputers(Data(#"{"computers":[{"id":"5a"}]}"#.utf8))
    }
    #expect(throws: CompanionPairingError.invalidReply) { try CompanionMessage.parseOffer(Data("[]".utf8)) }
  }
}
