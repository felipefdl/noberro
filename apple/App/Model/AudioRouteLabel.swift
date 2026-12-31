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
      case .bluetoothHFP, .bluetoothA2DP: Self.bluetoothSymbol(named: name)
      case .wired: "headphones"
      case .carPlay: "car.fill"
      case .other, nil: "speaker.wave.2"
      }
  }

  /// iOS says a route is Bluetooth, never what kind of device it is: a car, a speaker and earbuds look alike.
  /// Only a name that says so earns a device's own symbol.
  private static func bluetoothSymbol(named name: String) -> String {
    if name.localizedStandardContains("AirPods Max") { return "airpodsmax" }
    if name.localizedStandardContains("AirPods Pro") { return "airpodspro" }
    if name.localizedStandardContains("AirPods") { return "airpods" }
    return "dot.radiowaves.left.and.right"
  }
}
