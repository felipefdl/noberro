import NoberroKit

/// The words for what a conversation is doing, shared by the app and its Live Activity.
enum PhaseWording {
  static func text(_ status: ConversationActivityAttributes.Status, isMuted: Bool, tool: String?) -> String {
    switch status {
    case .connecting: "Connecting"
    case .listening: isMuted ? "Muted" : "Listening"
    case .thinking: tool ?? "Thinking"
    case .speaking: "Speaking"
    case .reconnecting: "Reconnecting"
    case .ended: "Ended"
    }
  }
}
