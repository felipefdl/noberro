/// When the talk screen shows its volume control: from a change of the output volume, which is the crown turning it,
/// until `linger` after the last change. A plain value over any clock's instants; the view feeds it the clock's
/// `now` and wakes at `hidesAt`.
struct VolumeReveal<Instant: InstantProtocol<Duration>>: Equatable {
  /// How long the control stays after the last change.
  static var linger: Duration { .seconds(2) }

  private(set) var lastChange: Instant?

  /// The output volume changed at `now`.
  mutating func volumeChanged(at now: Instant) {
    lastChange = now
  }

  /// When the control hides again, while it shows.
  var hidesAt: Instant? { lastChange?.advanced(by: Self.linger) }

  /// The control shows at `now`.
  func isShown(at now: Instant) -> Bool {
    guard let hidesAt else { return false }
    return now < hidesAt
  }
}
