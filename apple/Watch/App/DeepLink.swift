import Foundation
import NoberroKit

/// The links that open the watch app into a conversation, from its widget: `noberro://talk` and
/// `noberro://catch-up`.
enum DeepLink {
  /// How a link starts a conversation, or nil when it is not one of these links.
  static func start(for url: URL) -> ConversationStart? {
    guard url.scheme == "noberro" else { return nil }
    switch url.host() {
    case "talk": return .talk
    case "catch-up": return .brief
    default: return nil
    }
  }
}
