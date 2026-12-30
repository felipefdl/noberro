import Foundation
import Testing

@testable import NoberroKit

/// A speed client the test answers for, holding reads until it releases them.
@MainActor
final class FakeSpeedClient: SpeedClient {
  static let studioSpeed = SpeakingSpeed(scope: .coding, speed: 1, presets: [0.75, 1, 1.25, 1.5], adjustable: true)

  var speedResult: Result<SpeakingSpeed, SpeedError> = .success(studioSpeed)
  var saveError: SpeedError?
  /// Holds `speed(of:)` until `release()`.
  var holds = false
  private(set) var reads: [PairedLink.ID] = []
  private(set) var saved: [Double] = []
  private var held: [CheckedContinuation<Void, Never>] = []

  func speed(of computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed {
    reads.append(computer)
    if holds { await withCheckedContinuation { held.append($0) } }
    return try speedResult.get()
  }

  func setSpeed(_ speed: Double, scope: SpeedScope, for computer: PairedLink.ID) async throws(SpeedError)
    -> SpeakingSpeed
  {
    if let saveError { throw saveError }
    saved.append(speed)
    let answer = SpeakingSpeed(scope: .coding, speed: speed, presets: Self.studioSpeed.presets, adjustable: true)
    speedResult = .success(answer)
    return answer
  }

  func release() {
    for read in held { read.resume() }
    held = []
  }
}

@MainActor
struct SpeedSettingTests {
  let client = FakeSpeedClient()

  @Test func `the row says it is loading until the computer answers, then shows the speed`() async {
    client.holds = true
    let setting = SpeedSetting(client: client)

    let loading = Task { await setting.load(.studio) }
    await settle()
    #expect(setting.row.detail == "Loading")
    #expect(!setting.row.canChoose)
    #expect(setting.choices.isEmpty)

    client.release()
    await loading.value
    #expect(setting.state == .loaded(FakeSpeedClient.studioSpeed))
    #expect(setting.row.detail == "1x")
    #expect(setting.row.canChoose)
    #expect(setting.isCurrent(1))
    #expect(setting.currentChoice == 1)
    #expect(client.reads == [PairedLink.studio.id])
  }

  @Test(arguments: [
    (SpeedError.failed(.unreachable("No route to host")), "Can't reach the computer"),
    (.failed(.untrustedComputer), "Can't reach the computer"),
    (.failed(.localNetworkDenied), "No local network access"),
    (.olderComputer, "Update Noberro on the computer"),
    (.notAdjustable, "Its voice has one speed"),
    (.failed(.rejected(status: 500, message: "store failed")), "Not available right now"),
  ])
  func `each reason the speed is unavailable is said in the row`(error: SpeedError, detail: String) async {
    client.speedResult = .failure(error)
    let setting = SpeedSetting(client: client)

    await setting.load(.studio)

    #expect(setting.row.detail == detail)
    #expect(!setting.row.canChoose)
  }

  @Test func `a voice the computer reports as fixed cannot be changed`() async {
    client.speedResult = .success(SpeakingSpeed(scope: .coding, speed: 1, presets: [1], adjustable: false))
    let setting = SpeedSetting(client: client)

    await setting.load(.studio)

    #expect(setting.row.detail == "Its voice has one speed")
    #expect(!setting.row.canChoose)
  }

  @Test func `no computer has no speed to read`() async {
    let setting = SpeedSetting(client: client)
    await setting.load(nil)
    #expect(client.reads.isEmpty)
    #expect(await !setting.save(1.25))
  }

  @Test func `a saved speed is the computer's from then on`() async {
    let setting = SpeedSetting(client: client)
    await setting.load(.studio)

    #expect(await setting.save(1.25))

    #expect(client.saved == [1.25])
    #expect(setting.row.detail == "1.25x")
    #expect(setting.saveFailure == nil)
    #expect(setting.saving == nil)
  }

  @Test func `a failed save says why and keeps the speed the computer has`() async {
    let setting = SpeedSetting(client: client)
    await setting.load(.studio)
    client.saveError = .failed(.unreachable("No route to host"))

    #expect(await !setting.save(1.5))

    #expect(setting.saveFailure == "Can't reach Studio. The speed didn't change.")
    #expect(setting.state == .loaded(FakeSpeedClient.studioSpeed))
    #expect(setting.isCurrent(1))
    #expect(setting.saving == nil)

    // Loading again, as opening Settings does, starts clean.
    await setting.load(.studio)
    #expect(setting.saveFailure == nil)
  }

  @Test func `a voice that turned fixed while choosing shows as fixed`() async {
    let setting = SpeedSetting(client: client)
    await setting.load(.studio)
    client.saveError = .notAdjustable

    await setting.save(1.5)

    #expect(setting.saveFailure == "Studio's voice can't change its speed.")
    #expect(setting.row.detail == "Its voice has one speed")
  }

  @Test(arguments: [
    (SpeedError.olderComputer, "Noberro on Studio is older. Update it to change the speed here."),
    (.failed(.localNetworkDenied), "Noberro isn't allowed on the local network, so it can't reach Studio."),
    (.failed(.rejected(status: 500, message: "disk full")), "Studio didn't save the speed. disk full"),
  ])
  func `a failed save names the computer and the reason`(error: SpeedError, message: String) {
    #expect(SpeedSetting.saveFailure(error, computer: "Studio") == message)
  }

  @Test func `an answer for a computer no longer shown is dropped`() async {
    client.holds = true
    let setting = SpeedSetting(client: client)

    let stale = Task { await setting.load(.studio) }
    await settle()
    client.holds = false
    client.speedResult = .success(SpeakingSpeed(scope: .coding, speed: 1.5, presets: [1, 1.5], adjustable: true))
    await setting.load(.office)
    #expect(client.reads == [PairedLink.studio.id, PairedLink.office.id])

    client.speedResult = .success(FakeSpeedClient.studioSpeed)
    client.release()
    await stale.value
    #expect(setting.row.detail == "1.5x", "Studio's late answer does not replace Office's")
  }
}
