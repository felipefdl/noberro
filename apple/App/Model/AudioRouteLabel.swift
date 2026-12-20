import NoberroKit

/// How the Audio button shows where the voice plays: its symbol and the route's name for VoiceOver.
struct AudioRouteLabel: Equatable {
  var symbol: String
  /// Empty before the conversation's audio has started.
  var name: String
}

extension AudioRouteLabel {
  init(_ route: AudioRoute?) {
    switch route {
    case .speaker: (symbol, name) = ("speaker.wave.2.fill", "Speaker")
    case .receiver: (symbol, name) = ("iphone", "iPhone")
    case .bluetoothHFP, .bluetoothA2DP: (symbol, name) = ("airpods", "Bluetooth")
    case .wired: (symbol, name) = ("headphones", "Headphones")
    case .carPlay: (symbol, name) = ("car.fill", "CarPlay")
    case .other: (symbol, name) = ("speaker.wave.2", "Other")
    case nil: (symbol, name) = ("speaker.wave.2", "")
    }
  }
}
