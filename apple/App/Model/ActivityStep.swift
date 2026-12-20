import NoberroKit

/// What the Live Activity does for a snapshot of the conversation, decided apart from ActivityKit.
enum ActivityStep: Equatable {
  /// Remove every activity: the conversation ended.
  case end
  /// Request the activity: none is up for a conversation that is open.
  case request
  /// Update the activity with new content.
  case update
  case none

  /// The step for a snapshot. `isFollowing` is false once the conversation was ended from this app, until the next
  /// start; `lastContent` is what the activity shows.
  static func next(
    for snapshot: ConversationSnapshot, isFollowing: Bool, hasActivity: Bool,
    lastContent: ConversationActivityAttributes.ContentState?
  ) -> ActivityStep {
    // An end comes first, whatever the content: an end that changes nothing the activity shows still ends it.
    if case .ended = snapshot.state { return .end }
    guard isFollowing, snapshot.state.isLive else { return .none }
    guard hasActivity else { return .request }
    return lastContent == snapshot.content ? .none : .update
  }
}
