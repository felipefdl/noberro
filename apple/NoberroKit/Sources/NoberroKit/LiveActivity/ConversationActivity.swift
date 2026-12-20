#if os(iOS)
  import ActivityKit
  import Foundation

  /// The Live Activity of a conversation, shared by the app that starts it and the widget extension that draws it.
  public struct ConversationActivityAttributes: ActivityAttributes {
    /// What changes during the conversation.
    public struct ContentState: Codable, Hashable, Sendable {
      /// What the conversation is doing, as a word the activity can show.
      public var status: Status
      public var isMuted: Bool
      /// A label for the tool call in progress.
      public var activeTool: String?
      /// When the conversation's session came up, for a timer; nil while it has not yet.
      public var startedAt: Date?

      public init(status: Status, isMuted: Bool, activeTool: String?, startedAt: Date? = nil) {
        self.status = status
        self.isMuted = isMuted
        self.activeTool = activeTool
        self.startedAt = startedAt
      }
    }

    /// The conversation's state reduced to what a Live Activity shows.
    public enum Status: String, Codable, Hashable, Sendable {
      case connecting
      case listening
      case thinking
      case speaking
      case reconnecting
      case ended
    }

    /// The computer's name.
    public var computerName: String

    public init(computerName: String) {
      self.computerName = computerName
    }
  }

  extension ConversationActivityAttributes.ContentState {
    /// The activity's content for a conversation's current state.
    @MainActor
    public init(_ conversation: Conversation) {
      let status: ConversationActivityAttributes.Status =
        switch conversation.state {
        case .idle, .connecting, .active(.connecting), .active(.reconnecting): .connecting
        case .active(.listening): .listening
        case .active(.thinking): .thinking
        case .active(.speaking): .speaking
        case .reconnecting: .reconnecting
        case .ended: .ended
        }
      self.init(
        status: status, isMuted: conversation.isMuted, activeTool: conversation.activeTool,
        startedAt: conversation.startedAt)
    }
  }
#endif
