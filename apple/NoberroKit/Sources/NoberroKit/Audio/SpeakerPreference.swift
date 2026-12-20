/// Keeps an iPhone conversation on the speaker rather than the receiver at the ear, unless the person picked the
/// receiver.
///
/// Voice chat with voice processing can land on the receiver although the session asks for the speaker, and the
/// system drops a speaker override on its own: when audio starts or the engine is rebuilt, and when the output in use
/// goes away. Only then does the speaker come back. A route someone picked, the person from the route menu included,
/// stays as it is, and so does any other change; Bluetooth, wired, and CarPlay routes are never touched.
struct SpeakerPreference: Equatable, Sendable {
  /// Why the output is where it is.
  enum Cause: Equatable, Sendable {
    /// Audio started, or the engine was rebuilt after an interruption, a configuration change, or a media reset.
    case start
    /// The output in use went away, such as Bluetooth disconnecting or headphones unplugged.
    case deviceGone
    /// Someone picked the output: the person from the route menu, or this app's own move to the speaker.
    case choice
    /// Anything else, such as a new device arriving or the category changing.
    case other
  }

  /// The person picked the receiver and nothing they picked since replaced it.
  private(set) var personChoseReceiver = false

  /// Whether to move the voice to the speaker, now that it plays on `output` because of `cause`.
  mutating func usesSpeaker(on output: AudioRoute, after cause: Cause) -> Bool {
    switch cause {
    case .start, .deviceGone:
      return output == .receiver && !personChoseReceiver
    case .choice:
      personChoseReceiver = output == .receiver
      return false
    case .other:
      return false
    }
  }
}
