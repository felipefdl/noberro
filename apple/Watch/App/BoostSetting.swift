import Foundation
import NoberroKit

/// The watch's boost: how it is named in Settings, and where the watch keeps it across launches. It is this watch's
/// own setting, the same for every computer.
enum BoostSetting {
  static let key = "NoberroBoost"

  /// The stored boost, off when none is stored.
  static func read(_ defaults: UserDefaults) -> VoiceBoost {
    defaults.string(forKey: key).flatMap(VoiceBoost.init(rawValue:)) ?? .off
  }

  static func write(_ boost: VoiceBoost, to defaults: UserDefaults) {
    defaults.set(boost.rawValue, forKey: key)
  }

  static func title(_ boost: VoiceBoost) -> String {
    switch boost {
    case .off: "Off"
    case .more: "Louder"
    case .most: "Loudest"
    }
  }
}
