import Foundation
import Testing

@testable import NoberroKit

/// The speaking speed against a scripted computer at studio.local, with no network.
@MainActor
struct SpeedServiceTests {
  let store = MemoryPairingStore(fixedKey: PairingFixture.key)
  let clock = ManualClock()

  static let answer =
    #"{"profile":"coding","provider":"xai","speed":1.25,"presets":[0.75,1.0,1.25,1.5],"adjustable":true}"#

  /// Pairs Studio, then gives the scripted computer `answers` for the requests after pairing.
  func paired(then answers: [ScriptedComputer.Answer]) async throws -> (SpeedService, ScriptedComputer, PairedLink) {
    let computer = ScriptedComputer(clock: clock, script: ["studio.local": [.pair(.studio)] + answers])
    let access = LocalNetworkAccess(clock: clock, heldBack: { LocalNetworkAccess.failsLikeHeldBack($0) })
    let link = try await PairingService(store: store, localNetwork: access, requester: computer)
      .pair(with: try PairingFixture.offer(hosts: ["studio.local"]), deviceName: "Jordan's Apple Watch")
    return (SpeedService(store: store, localNetwork: access, requester: computer), computer, link)
  }

  @Test func `reads the computer's speed`() async throws {
    let (service, computer, link) = try await paired(then: [.json(status: 200, body: Self.answer)])

    let speed = try await service.speed(of: link.id)

    #expect(speed == SpeakingSpeed(scope: .coding, speed: 1.25, presets: [0.75, 1, 1.25, 1.5], adjustable: true))
    #expect(computer.requests.last == .init(method: "GET", path: "/v1/speed", body: nil))
  }

  @Test func `saves a speed and returns the one in effect`() async throws {
    let clamped = #"{"profile":"coding","provider":"xai","speed":1.5,"presets":[0.75,1.0,1.25,1.5],"adjustable":true}"#
    let (service, computer, link) = try await paired(then: [.json(status: 200, body: clamped)])

    let speed = try await service.setSpeed(1.75, scope: .coding, for: link.id)

    #expect(speed.speed == 1.5)
    let request = try #require(computer.requests.last)
    #expect(request.method == "PUT" && request.path == "/v1/speed")
    let body = try JSONSerialization.jsonObject(with: Data((request.body ?? "").utf8)) as? [String: Any]
    #expect(body?["profile"] as? String == "coding")
    #expect(body?["provider"] as? String == "xai")
    #expect(body?["speed"] as? Double == 1.75)
  }

  @Test func `a route preserves the names and order of all three buttons`() async throws {
    let route = #"""
      {"state":"available","profile":{"id":"home","name":"Home"},"buttons":[
        {"id":"music","name":"Play music"},{"id":"lights","name":"Lights"},{"id":"news","name":"News"}
      ]}
      """#
    let (_, computer, link) = try await paired(then: [.json(status: 200, body: route)])
    let service = PairingService(store: store, requester: computer)
    let assistant = try await service.assistant(on: link.id)
    #expect(
      assistant.buttons == [
        AssistantButton(id: "music", name: "Play music"), AssistantButton(id: "lights", name: "Lights"),
        AssistantButton(id: "news", name: "News"),
      ])
  }

  @Test func `voice only clients read assistant buttons without opening a stream`() async throws {
    let home = #"{"state":"available","profile":{"id":"home","name":"Home"},"buttons":[]}"#
    let (_, computer, link) = try await paired(then: [
      .json(status: 200, body: home),
      .json(status: 200, body: #"{"state":"no_assistant","profile":null,"buttons":[]}"#),
    ])
    let service = PairingService(store: store, requester: computer)
    let route = try await service.assistant(on: link.id)
    #expect(route == .available(AssistantProfile(id: "home", name: "Home"), buttons: []))
    #expect(computer.requests.last == .init(method: "GET", path: "/v1/route", body: nil))
    #expect(try await service.assistant(on: link.id) == .noAssistant)
  }

  @Test func `a stale write reloads the new scope without repeating the write`() async throws {
    let changed = #"{"profile":"home","provider":"openai","speed":1.0,"presets":[1.0,1.25],"adjustable":true}"#
    let (service, computer, link) = try await paired(then: [
      .json(status: 200, body: Self.answer), .json(status: 409, body: #"{"code":"stale_route","error":"Changed"}"#),
      .json(status: 200, body: changed),
    ])
    let setting = SpeedSetting(client: service)
    await setting.load(link)
    #expect(await !setting.save(1.5))
    #expect(setting.current?.scope == SpeedScope(profile: "home", provider: "openai"))
    #expect(setting.current?.speed == 1)
    #expect(computer.requests.suffix(3).map(\.method) == ["GET", "PUT", "GET"])
  }

  @Test func `an older computer is told apart from an unreachable one`() async throws {
    let (service, _, link) = try await paired(then: [.json(status: 404, body: "")])
    await #expect(throws: SpeedError.olderComputer) { try await service.speed(of: link.id) }
  }

  @Test func `a voice that cannot change speed refuses a save`() async throws {
    let (service, _, link) = try await paired(then: [.json(status: 409, body: #"{"error":"fixed speed"}"#)])
    await #expect(throws: SpeedError.notAdjustable) { try await service.setSpeed(1, scope: .coding, for: link.id) }
  }

  @Test func `an unreachable computer is a failure of its own`() async throws {
    let (service, _, link) = try await paired(then: [.refused])
    let error = await #expect(throws: SpeedError.self) { try await service.speed(of: link.id) }
    guard case .failed(.unreachable) = error else {
      Issue.record("expected unreachable, got \(String(describing: error))")
      return
    }
  }

  @Test func `a save the computer cannot store says why`() async throws {
    let (service, _, link) = try await paired(then: [.json(status: 500, body: #"{"error":"disk full"}"#)])
    await #expect(throws: SpeedError.failed(.rejected(status: 500, message: "disk full"))) {
      try await service.setSpeed(1, scope: .coding, for: link.id)
    }
  }

  @Test(arguments: [
    "not json", #"{"profile":"coding","provider":"xai","speed":"fast","presets":[1],"adjustable":true}"#,
    #"{"profile":"coding","provider":"xai","speed":1,"adjustable":true}"#,
    #"{"profile":"coding","provider":"xai","speed":1,"presets":[1]}"#,
    #"{"profile":"coding","provider":"xai","speed":0,"presets":[1],"adjustable":true}"#,
  ])
  func `a malformed answer is not understood`(body: String) async throws {
    let (service, _, link) = try await paired(then: [.json(status: 200, body: body)])
    await #expect(throws: SpeedError.failed(.invalidResponse)) { try await service.speed(of: link.id) }
  }

  @Test func `a computer this device is not paired with is not asked`() async {
    let service = SpeedService(store: store, requester: ScriptedComputer(clock: clock, script: [:]))
    await #expect(throws: SpeedError.failed(.notPaired)) { try await service.speed(of: "attic") }
  }
}

struct SpeakingSpeedTests {
  @Test func `speeds read as the Mac app labels them`() {
    #expect(
      [0.75, 1, 1.25, 1.5, 1.1, 0.7, 1.05].map(SpeakingSpeed.label) == [
        "0.75x", "1x", "1.25x", "1.5x", "1.1x", "0.7x", "1.05x",
      ])
  }

  @Test func `a speed that is not a preset is offered too, in order`() {
    let presets = [0.75, 1, 1.25, 1.5]
    #expect(SpeakingSpeed(scope: .coding, speed: 1.25, presets: presets, adjustable: true).choices == presets)
    #expect(
      SpeakingSpeed(scope: .coding, speed: 1.1, presets: presets, adjustable: true).choices == [
        0.75, 1, 1.1, 1.25, 1.5,
      ])
    #expect(SpeakingSpeed(scope: .coding, speed: 1.0000001, presets: presets, adjustable: true).choices == presets)
  }
}
