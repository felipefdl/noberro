import Testing

@testable import NoberroKit

struct SpeakerPreferenceTests {
  typealias Move = SpeakerPreference.Move

  /// Where each event, in order, moves the voice.
  private func moves(_ events: [(AudioRoute, SpeakerPreference.Event)]) -> [Move?] {
    var preference = SpeakerPreference()
    return events.map { preference.move(on: $0.0, after: $0.1) }
  }

  @Test func `a start on the receiver moves to the speaker`() {
    #expect(moves([(.receiver, .start)]) == [.speaker])
  }

  @Test func `bluetooth, wired, carplay, and the speaker itself are left alone`() {
    for route in [AudioRoute.speaker, .bluetoothHFP, .bluetoothA2DP, .wired, .carPlay, .other] {
      #expect(moves([(route, .start), (route, .deviceGone)]) == [nil, nil])
    }
  }

  @Test func `a device going away that lands on the receiver moves to the speaker`() {
    #expect(moves([(.bluetoothHFP, .other), (.receiver, .deviceGone)]) == [nil, .speaker])
  }

  @Test func `the receiver the person picked stays, through a rebuild and a device going away`() {
    #expect(
      moves([(.speaker, .choice), (.receiver, .choice), (.receiver, .start), (.receiver, .deviceGone)])
        == [nil, nil, nil, nil])
  }

  @Test func `picking another output after the receiver lets the speaker come back`() {
    #expect(moves([(.receiver, .choice), (.bluetoothHFP, .choice), (.receiver, .deviceGone)]) == [nil, nil, .speaker])
  }

  @Test func `other changes never move the voice`() {
    #expect(moves([(.receiver, .other), (.receiver, .start)]) == [nil, .speaker])
  }

  @Test func `the ear takes the voice to the receiver and away from it back to the speaker`() {
    #expect(moves([(.speaker, .near), (.receiver, .far)]) == [.receiver, .speaker])
  }

  @Test func `the receiver the person picked stays when the phone leaves the ear`() {
    #expect(moves([(.receiver, .choice), (.receiver, .near), (.receiver, .far)]) == [nil, nil, nil])
  }

  @Test func `bluetooth, wired, and carplay stay put at the ear and away from it`() {
    for route in [AudioRoute.bluetoothHFP, .bluetoothA2DP, .wired, .carPlay] {
      #expect(moves([(route, .near), (route, .far)]) == [nil, nil])
    }
  }

  @Test func `a rebuild or a device going away at the ear keeps the receiver`() {
    #expect(moves([(.speaker, .near), (.receiver, .start), (.receiver, .deviceGone)]) == [.receiver, nil, nil])
    #expect(moves([(.speaker, .near), (.speaker, .start)]) == [.receiver, .receiver])
    #expect(moves([(.bluetoothHFP, .near), (.speaker, .deviceGone)]) == [nil, .receiver])
  }

  @Test func `this app's own move to the receiver at the ear is not the person's pick`() {
    #expect(moves([(.speaker, .near), (.receiver, .choice), (.receiver, .far)]) == [.receiver, nil, .speaker])
  }
}
