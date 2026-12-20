import NoberroKit

/// How the Audio button and its menu show an output: its symbol and its name.
struct AudioRouteLabel: Equatable {
  var symbol: String
  /// Empty before the conversation's audio has started.
  var name: String
}

extension AudioRouteLabel {
  init(_ output: AudioOutput?) {
    name = output?.name ?? ""
    symbol =
      switch output?.kind {
      case .speaker: "speaker.wave.2.fill"
      case .receiver: "iphone"
      case .bluetoothHFP, .bluetoothA2DP: "airpods"
      case .wired: "headphones"
      case .carPlay: "car.fill"
      case .other, nil: "speaker.wave.2"
      }
  }
}
