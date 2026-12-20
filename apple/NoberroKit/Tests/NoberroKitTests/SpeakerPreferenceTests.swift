import Testing

@testable import NoberroKit

struct SpeakerPreferenceTests {
  /// Whether each change, in order, moves the voice to the speaker.
  private func decisions(_ changes: [(AudioRoute, SpeakerPreference.Cause)]) -> [Bool] {
    var preference = SpeakerPreference()
    return changes.map { preference.usesSpeaker(on: $0.0, after: $0.1) }
  }

  @Test func `a start on the receiver moves to the speaker`() {
    #expect(decisions([(.receiver, .start)]) == [true])
  }

  @Test func `bluetooth, wired, carplay, and the speaker itself are left alone`() {
    for route in [AudioRoute.speaker, .bluetoothHFP, .bluetoothA2DP, .wired, .carPlay, .other] {
      #expect(decisions([(route, .start), (route, .deviceGone)]) == [false, false])
    }
  }

  @Test func `a device going away that lands on the receiver moves to the speaker`() {
    #expect(decisions([(.bluetoothHFP, .other), (.receiver, .deviceGone)]) == [false, true])
  }

  @Test func `the receiver the person picked stays, through a rebuild and a device going away`() {
    #expect(
      decisions([(.speaker, .choice), (.receiver, .choice), (.receiver, .start), (.receiver, .deviceGone)])
        == [false, false, false, false])
  }

  @Test func `picking another output after the receiver lets the speaker come back`() {
    #expect(
      decisions([(.receiver, .choice), (.bluetoothHFP, .choice), (.receiver, .deviceGone)]) == [false, false, true])
  }

  @Test func `other changes never move the voice`() {
    #expect(decisions([(.receiver, .other), (.receiver, .start)]) == [false, true])
  }
}
