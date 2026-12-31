import Foundation
import Testing

@testable import NoberroKit

@MainActor
struct ProfileServiceTests {
  @Test func `lists assistants in order and sends only the chosen id`() async throws {
    let profiles = #"[{"id":"coding","name":"Coding"},{"id":"home","name":"Home"}]"#
    let clock = ManualClock()
    let computer = ScriptedComputer(
      clock: clock,
      script: [
        "studio.local": [
          .pair(.studio), .json(status: 200, body: #"{"active":"coding","profiles":\#(profiles)}"#),
          .json(status: 200, body: #"{"active":"home","profiles":\#(profiles)}"#),
          .json(status: 409, body: #"{"code":"unknown_profile","error":"Assistant removed."}"#),
          .json(status: 200, body: #"{"active":null,"profiles":[]}"#), .json(status: 404, body: ""),
        ]
      ])
    let service = PairingService(store: MemoryPairingStore(fixedKey: PairingFixture.key), requester: computer)
    let link = try await service.pair(
      with: PairingFixture.offer(hosts: ["studio.local"]), deviceName: "Jordan's iPhone")
    let list = try await service.profiles(on: link.id)
    let expected = [AssistantProfile(id: "coding", name: "Coding"), AssistantProfile(id: "home", name: "Home")]
    #expect(list == AssistantProfiles(active: "coding", profiles: expected))
    #expect(computer.requests.last == .init(method: "GET", path: "/v1/profiles", body: nil))
    let selected = try await service.selectProfile("home", on: link.id)
    #expect(selected == AssistantProfiles(active: "home", profiles: expected))
    let request = try #require(computer.requests.last)
    #expect(request.method == "PUT" && request.path == "/v1/profile")
    #expect(request.body == #"{"profile":"home"}"#)
    await #expect(throws: PairingError.routeConflict("unknown_profile", message: "Assistant removed.")) {
      try await service.selectProfile("missing", on: link.id)
    }
    #expect(try await service.profiles(on: link.id) == AssistantProfiles(active: nil, profiles: []))
    #expect(try await service.profiles(on: link.id) == nil)
  }
}
