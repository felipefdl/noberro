import Testing

@testable import NoberroKit

struct SpeakerPreferenceTests {
  typealias Move = SpeakerPreference.Move

  /// Where each event, in order, moves the voice, after the person chose `choice`.
  private func moves(
    _ events: [(AudioRoute, SpeakerPreference.Event)], choice: SpeakerPreference.Choice = .speaker,
    hasDevices: Bool = false
  ) -> [Move?] {
    var preference = SpeakerPreference()
    preference.choice = choice
    preference.hasDevices = hasDevices
    return events.map { preference.move(on: $0.0, after: $0.1) }
  }

  @Test func `a start on the receiver moves to the speaker`() {
    #expect(moves([(.receiver, .start)]) == [.speaker])
    #expect(moves([(.speaker, .start)]) == [nil])
  }

  @Test func `a late change to the receiver moves back to the speaker, whatever its reason`() {
    // Our own speaker override, then voice processing or a category change taking the voice to the receiver.
    #expect(
      moves([(.receiver, .start), (.speaker, .routeChange), (.receiver, .routeChange)]) == [.speaker, nil, .speaker])
    #expect(moves([(.speaker, .start), (.receiver, .rebuild)]) == [nil, .speaker])
  }

  @Test func `choosing the receiver moves there and holds it through rebuilds and route changes`() {
    #expect(
      moves(
        [(.speaker, .choice), (.receiver, .routeChange), (.receiver, .rebuild), (.speaker, .rebuild)], choice: .receiver
      )
        == [.receiver, nil, nil, .receiver])
  }

  @Test func `devices in use are never touched`() {
    for route in [AudioRoute.bluetoothHFP, .bluetoothA2DP, .wired, .carPlay, .other] {
      for choice in [SpeakerPreference.Choice.speaker, .receiver, .external] {
        let events: [SpeakerPreference.Event] = [.start, .rebuild, .choice, .deviceChange, .routeChange, .near, .far]
        #expect(moves(events.map { (route, $0) }, choice: choice).allSatisfy { $0 == nil })
      }
    }
  }

  @Test func `a chosen device that goes away falls back to the speaker`() {
    #expect(moves([(.bluetoothHFP, .choice), (.receiver, .deviceChange)], choice: .external) == [nil, .speaker])
    #expect(moves([(.speaker, .deviceChange)], choice: .external) == [nil])
  }

  @Test func `choosing a device leaves the iPhone's own outputs to the system while one is there`() {
    #expect(moves([(.receiver, .choice), (.speaker, .near)], choice: .external, hasDevices: true) == [nil, nil])
  }

  @Test(
    arguments: [AudioRoute.speaker, .receiver, .bluetoothHFP], [SpeakerPreference.Choice.speaker, .receiver, .external])
  func `any choice takes effect from any output and holds`(from: AudioRoute, choice: SpeakerPreference.Choice) {
    let target: AudioRoute =
      switch choice {
      case .speaker: .speaker
      case .receiver: .receiver
      case .external: .bluetoothHFP
      }
    // Leaving a device, the system falls back to either of the iPhone's own outputs.
    for landing in [AudioRoute.speaker, .receiver] {
      var preference = SpeakerPreference()
      preference.hasDevices = true
      preference.choice = choice
      var output = from
      func apply(_ event: SpeakerPreference.Event) {
        switch preference.move(on: output, after: event) {
        case .speaker: output = .speaker
        case .receiver: output = .receiver
        case nil: break
        }
      }
      apply(.choice)
      if choice == .external {
        output = .bluetoothHFP
      } else if !(output == .speaker || output == .receiver) {
        output = landing
      }
      apply(.routeChange)
      #expect(output == target, "from \(from) to \(choice), landing on \(landing)")
      apply(.rebuild)
      apply(.routeChange)
      apply(.far)
      #expect(output == target, "holds from \(from) to \(choice)")
    }
  }

  @Test func `after the ear the voice returns to the person's choice`() {
    #expect(moves([(.speaker, .near), (.receiver, .far)], choice: .speaker) == [.receiver, .speaker])
    #expect(moves([(.receiver, .near), (.receiver, .far)], choice: .receiver) == [nil, nil])
    #expect(moves([(.bluetoothHFP, .near), (.bluetoothHFP, .far)], choice: .external, hasDevices: true) == [nil, nil])
  }

  @Test func `the ear takes the voice to the receiver and away from it back to the speaker`() {
    #expect(moves([(.speaker, .near), (.receiver, .routeChange), (.receiver, .far)]) == [.receiver, nil, .speaker])
  }

  @Test func `the chosen receiver stays when the phone leaves the ear`() {
    #expect(moves([(.receiver, .near), (.receiver, .far)], choice: .receiver) == [nil, nil])
  }

  @Test func `a rebuild or a device going away at the ear keeps the receiver`() {
    #expect(moves([(.speaker, .near), (.receiver, .rebuild), (.receiver, .deviceChange)]) == [.receiver, nil, nil])
    #expect(moves([(.speaker, .near), (.speaker, .rebuild)]) == [.receiver, .receiver])
    #expect(moves([(.bluetoothHFP, .near), (.speaker, .deviceChange)]) == [nil, .receiver])
  }

  @Test func `a refused move is tried once more, then left until something else happens`() {
    #expect(
      moves([(.receiver, .start), (.receiver, .routeChange), (.receiver, .routeChange), (.receiver, .far)])
        == [.speaker, .speaker, nil, .speaker])
  }

  @Test func `a move the system keeps turning back is given up after a few`() {
    let pingPong =
      [(AudioRoute.receiver, SpeakerPreference.Event.start)]
      + Array(repeating: [(AudioRoute.speaker, .routeChange), (.receiver, .routeChange)], count: 10).joined()
    let made = moves(pingPong).compactMap { $0 }
    #expect(made.count == SpeakerPreference.moveLimit)
  }
}
