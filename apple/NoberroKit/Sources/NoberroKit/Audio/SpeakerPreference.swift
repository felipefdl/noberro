/// Chooses between an iPhone's speaker and its receiver, the earpiece, for a conversation: the speaker by default,
/// the receiver while the phone is held to the ear, and the receiver for good once the person picks it.
///
/// Voice chat with voice processing can land on the receiver although the session asks for the speaker, and the
/// system drops a speaker override on its own: when audio starts or the engine is rebuilt, and when the output in use
/// goes away. Then the speaker comes back, unless the phone is at the ear. Raising the phone to the ear moves the
/// voice to the receiver and lowering it moves it back, as a phone call does; the system does neither for an app. It
/// acts only on the speaker and the receiver: Bluetooth, wired, and CarPlay routes are never touched.
struct SpeakerPreference: Equatable, Sendable {
  /// What happened.
  enum Event: Equatable, Sendable {
    /// Audio started, or the engine was rebuilt after an interruption, a configuration change, or a media reset.
    case start
    /// The output in use went away, such as Bluetooth disconnecting or headphones unplugged.
    case deviceGone
    /// Someone picked the output: the person from the route menu, or this app's own move.
    case choice
    /// Anything else, such as a new device arriving or the category changing.
    case other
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

  /// The person picked the receiver and nothing they picked since replaced it.
  private(set) var personChoseReceiver = false
  /// The phone is at the ear, as the proximity sensor last reported.
  private(set) var isNear = false

  /// Where to move the voice, now that it plays on `output` after `event`; nil to leave it.
  mutating func move(on output: AudioRoute, after event: Event) -> Move? {
    switch event {
    case .near: isNear = true
    case .far: isNear = false
    // At the ear the screen is off, so a pick then is this app's own move to the receiver, not the person's.
    case .choice where !isNear: personChoseReceiver = output == .receiver
    case .choice, .other, .start, .deviceGone: break
    }
    switch (event, output) {
    case (.choice, _), (.other, _):
      return nil
    case (_, .speaker):
      return isNear ? .receiver : nil
    case (_, .receiver):
      return isNear || personChoseReceiver ? nil : .speaker
    default:
      return nil
    }
  }
}
