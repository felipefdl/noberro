/// Chooses between an iPhone's speaker and its receiver, the earpiece, for a conversation, from what the person chose
/// and whether the phone is at the ear, never from why the route changed.
///
/// The same rule holds after every event, and acts only while the voice plays on the speaker or the receiver: on the
/// receiver, unless the person chose it or the phone is at the ear, the voice moves to the speaker; on the speaker,
/// when the person chose the receiver or the phone is at the ear, it moves to the receiver. A device in use, such as
/// Bluetooth, a wired headset, or CarPlay, is never touched; when it goes away the rule applies to whichever of the
/// two the system fell back to. Raising the phone to the ear moves the voice to the receiver and lowering it moves it
/// back, as a phone call does; the system does neither for an app. A choice is never vetoed or undone: with a device
/// chosen the iPhone's own outputs are left to the system, which moves the voice to the device, until no device is
/// left, and then the voice goes to the speaker.
///
/// A move the system refuses is tried again once, not endlessly, and one it keeps turning back is given up after a
/// few: the route changes and rebuilds that follow a move count against it until something else happens, such as a
/// start, the ear, a choice, or a device coming or going.
struct SpeakerPreference: Equatable, Sendable {
  /// Where the person chose the voice to play.
  enum Choice: Equatable, Sendable {
    case speaker
    case receiver
    /// A device; once none is left, the speaker.
    case external
  }

  /// What happened before the rule is applied.
  enum Event: Equatable, Sendable {
    /// Audio started.
    case start
    /// The engine was rebuilt after an interruption or a configuration change.
    case rebuild
    /// The person chose an output.
    case choice
    /// A device arrived or went away, such as Bluetooth connecting or headphones unplugged.
    case deviceChange
    /// Any other route change, this app's own moves included.
    case routeChange
    /// The proximity sensor reports the phone at the ear.
    case near
    /// The proximity sensor reports the phone away from the ear.
    case far
  }

  /// Where to move the voice.
  enum Move: Equatable, Sendable {
    case speaker
    case receiver
  }

  /// Moves in a row that left the voice where it was: the first and one more try.
  static let refusedLimit = 2
  /// Moves since the last event that was not this app's own doing, for a system that keeps turning them back.
  static let moveLimit = 6

  var choice = Choice.speaker
  /// A device such as Bluetooth, a wired headset, or CarPlay is available to choose.
  var hasDevices = false
  /// The phone is at the ear, as the proximity sensor last reported.
  private(set) var isNear = false
  private var moves = 0
  private var refused = 0

  /// Where to move the voice, now that it plays on `output` after `event`; nil to leave it, or when moves ran out
  /// (`wanted` then still says where it should be).
  mutating func move(on output: AudioRoute, after event: Event) -> Move? {
    switch event {
    case .near: isNear = true
    case .far: isNear = false
    case .start, .rebuild, .choice, .deviceChange, .routeChange: break
    }
    switch event {
    case .start, .choice, .deviceChange, .near, .far:
      moves = 0
      refused = 0
    case .rebuild, .routeChange: break
    }
    guard let move = wanted(on: output) else {
      refused = 0
      return nil
    }
    guard moves < Self.moveLimit, refused < Self.refusedLimit else { return nil }
    moves += 1
    refused += 1
    return move
  }

  /// Where the voice should be while it plays on `output`; nil where it is right or not on the iPhone's own outputs.
  func wanted(on output: AudioRoute) -> Move? {
    let choice = choice == .external && !hasDevices ? .speaker : choice
    switch (output, choice) {
    case (.receiver, .speaker): return isNear ? nil : .speaker
    case (.speaker, .speaker): return isNear ? .receiver : nil
    case (.speaker, .receiver): return .receiver
    default: return nil
    }
  }
}
