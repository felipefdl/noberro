import Foundation
import NoberroKit
import Testing

@testable import NoberroWatch

/// The speaking speed's wiring and the boost in Settings. The speed's states and wording are the kit's
/// `SpeedSetting`, tested there.
@MainActor
struct SettingsTests {
  // MARK: Speaking speed

  @Test func `the speed is the selected computer's, read and saved through the watch's client`() async {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let model = Sample.model(client: client)

    await model.speed.load(model.selected)
    #expect(client.speedReads == [Sample.studio.id])
    #expect(model.speed.row.detail == "1x")

    #expect(await model.speed.save(1.25))
    #expect(client.savedSpeeds == [1.25])
    #expect(model.speed.row.detail == "1.25x")
  }

  // MARK: Boost

  @Test func `the boost starts off and reaches the audio at launch`() {
    let applied = BoostLog()
    let model = Sample.model(
      client: FakePairingClient(), transport: FailingTransport(error: TalkError.timedOut),
      applyBoost: { applied.boosts.append($0) })

    #expect(model.boost == .off)
    #expect(applied.boosts == [.off])
  }

  @Test func `a boost chosen is applied and kept across launches`() {
    let preferences = Sample.preferences()
    let applied = BoostLog()
    let model = Sample.model(
      client: FakePairingClient(), transport: FailingTransport(error: TalkError.timedOut),
      preferences: preferences, applyBoost: { applied.boosts.append($0) })

    model.boost = .most
    #expect(applied.boosts == [.off, .most])

    let relaunched = Sample.model(
      client: FakePairingClient(), transport: FailingTransport(error: TalkError.timedOut),
      preferences: preferences, applyBoost: { applied.boosts.append($0) })
    #expect(relaunched.boost == .most)
    #expect(applied.boosts.last == .most)
  }

  @Test func `the boost is named for a watch, not in decibels`() {
    #expect(VoiceBoost.allCases.map(BoostSetting.title) == ["Off", "Louder", "Loudest"])
  }
}

/// The boosts the model applied, in order.
final class BoostLog {
  var boosts: [VoiceBoost] = []
}
