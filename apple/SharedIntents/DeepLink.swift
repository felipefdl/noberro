import Foundation
import NoberroKit

/// Both apps accept `noberro://talk` and `noberro://button/<id>`.
enum DeepLink {
  /// How a link starts a conversation, or nil when it is not one of these links.
  static func start(for url: URL) -> ConversationStart? {
    guard url.scheme == "noberro" else { return nil }
    switch url.host() {
    case "talk": return .talk
    case "button":
      let path = url.pathComponents
      guard path.count == 2, !path[1].isEmpty else { return nil }
      return .button(path[1])
    default: return nil
    }
  }

  #if DEBUG
    static func launchStart(_ defaults: UserDefaults) -> ConversationStart? {
      guard let value = defaults.string(forKey: "NoberroStart") else { return nil }
      if value == "talk" { return .talk }
      let prefix = "button:"
      guard value.hasPrefix(prefix), value.count > prefix.count else { return nil }
      return .button(String(value.dropFirst(prefix.count)))
    }
  #endif
}
