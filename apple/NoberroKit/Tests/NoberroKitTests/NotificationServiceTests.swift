import Foundation
import Testing

@testable import NoberroKit

@MainActor
struct NotificationServiceTests {
  let store = MemoryPairingStore(fixedKey: PairingFixture.key)

  private func paired(then answers: [ScriptedComputer.Answer]) async throws -> (
    NotificationService, ScriptedComputer, PairedLink
  ) {
    let host = ScriptedComputer(clock: ManualClock(), script: ["studio.local": [.pair(.studio)] + answers])
    let link = try await PairingService(store: store, requester: host)
      .pair(with: try PairingFixture.offer(hosts: ["studio.local"]), deviceName: "Jordan's iPhone")
    return (NotificationService(store: store, requester: host), host, link)
  }

  @Test func `registration uses lowercase hex including leading zeros and removal sends explicit null`() async throws {
    let off = ScriptedComputer.Answer.json(status: 200, body: #"{"available":true,"enabled":false}"#)
    let on = ScriptedComputer.Answer.json(status: 200, body: #"{"available":true,"enabled":true}"#)
    let (service, host, link) = try await paired(then: [off, on, off])

    let initial = try await service.status(for: link)
    #expect(initial.available && !initial.enabled)
    #expect(host.requests.last == .init(method: "GET", path: "/v1/notifications", body: nil))
    let enabled = try await service.setToken(Data([0, 10, 255]), for: link)
    #expect(enabled.enabled)
    #expect(host.requests.last == .init(method: "POST", path: "/v1/notifications", body: #"{"token":"000aff"}"#))
    let disabled = try await service.setToken(nil, for: link)
    #expect(!disabled.enabled)
    #expect(host.requests.last == .init(method: "POST", path: "/v1/notifications", body: #"{"token":null}"#))
  }

  @Test func `a replaced pairing cannot refresh through the new device identity`() async throws {
    let (service, host, link) = try await paired(then: [])
    let old = PairedLink(
      id: link.id, computerName: link.computerName, hosts: link.hosts, port: link.port, deviceID: "previous")
    let attempts = host.attempts
    await #expect(throws: PairingError.notPaired) { try await service.setToken(Data([1]), for: old) }
    #expect(host.attempts == attempts)
  }

  @Test func `an older computer and a malformed response do not authorize registration`() async throws {
    let (service, _, link) = try await paired(then: [
      .json(status: 404, body: ""), .json(status: 200, body: #"{"available":true,"enabled":1}"#),
    ])
    await #expect(throws: PairingError.rejected(status: 404, message: nil)) { try await service.status(for: link) }
    await #expect(throws: PairingError.invalidResponse) { try await service.status(for: link) }
  }
}
