import ActivityKit
import Foundation
import NoberroKit
import UIKit
import os

/// What the Live Activity and the pairing follow of a conversation.
struct ConversationSnapshot: Equatable, Sendable {
  var state: ConversationState
  var content: ConversationActivityAttributes.ContentState

  init(_ conversation: Conversation) {
    state = conversation.state
    content = ConversationActivityAttributes.ContentState(conversation)
  }

  init(state: ConversationState, content: ConversationActivityAttributes.ContentState) {
    self.state = state
    self.content = content
  }
}

/// The conversation's Live Activity: requested as a conversation starts, updated while it runs, ended with it.
///
/// The activity outlives the app when the app is killed, so every content carries a stale date the running app
/// keeps pushing forward: once the app stops pushing, the activity shows that the conversation ended.
final class ConversationActivities {
  /// How long an activity counts as current without word from the app.
  static let staleAfter: Duration = .seconds(180)
  /// How long the app waits without a change before it pushes the stale date forward. A conversation that is
  /// talking updates the activity anyway; this only fires while it is quiet, at most 30 times an hour.
  static let refreshAfter: Duration = .seconds(120)

  /// The activity's ID: `Activity` is not `Sendable`, so each call looks it up where it runs.
  private var activityID: String?
  private var lastContent: ConversationActivityAttributes.ContentState?
  /// A conversation was started and not ended from here: until then, the activity follows it.
  private var isFollowing = false
  private var refresh: Task<Void, Never>?
  private static let log = Logger(subsystem: "git.felipefdl.noberro", category: "activity")

  /// Ends the activities left over from an earlier run, which belong to no conversation: the app was killed. Runs
  /// at launch, before any intent can start a conversation, so it never ends the activity a start requests.
  init() {
    let orphans = Activity<ConversationActivityAttributes>.activities.map(\.id)
    guard !orphans.isEmpty else { return }
    Task { await Self.end(orphans) }
  }

  /// Requests the activity for a conversation that is starting. The app must be in front, or running an intent.
  func begin(computerName: String, content: ConversationActivityAttributes.ContentState) {
    isFollowing = true
    request(computerName: computerName, content: content)
  }

  /// Brings the activity in line with the conversation. Returns once ActivityKit has the change, so an intent that
  /// awaits it returns with the activity already showing its effect.
  func sync(_ snapshot: ConversationSnapshot, computerName: String) async {
    let step = ActivityStep.next(
      for: snapshot, isFollowing: isFollowing, hasActivity: activityID != nil, lastContent: lastContent)
    switch step {
    case .end: await end()
    // The request failed before, for example with the app in the background; it may succeed now.
    case .request: request(computerName: computerName, content: snapshot.content)
    case .update: await push(snapshot.content)
    case .none: break
    }
  }

  /// Ends every activity of the app at once, an orphan's too, and stops following the conversation.
  func end() async {
    isFollowing = false
    activityID = nil
    lastContent = nil
    refresh?.cancel()
    refresh = nil
    let ids = Activity<ConversationActivityAttributes>.activities.map(\.id)
    guard !ids.isEmpty else { return }
    // Without audio the app may be suspended any moment after a conversation ends.
    let app = UIApplication.shared
    let task = app.beginBackgroundTask(withName: "End the Live Activity")
    await Self.end(ids)
    app.endBackgroundTask(task)
  }

  /// Ends the activities before the process exits, waiting for ActivityKit up to a second: termination gives no
  /// chance to await.
  func endBeforeExit() {
    refresh?.cancel()
    let ids = Activity<ConversationActivityAttributes>.activities.map(\.id)
    guard !ids.isEmpty else { return }
    let done = DispatchSemaphore(value: 0)
    Task.detached {
      await Self.end(ids)
      done.signal()
    }
    _ = done.wait(timeout: .now() + 1)
  }

  private func request(computerName: String, content: ConversationActivityAttributes.ContentState) {
    guard activityID == nil, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
    do {
      activityID = try Activity.request(
        attributes: ConversationActivityAttributes(computerName: computerName),
        content: Self.content(content)
      ).id
      lastContent = content
      scheduleRefresh()
    } catch {
      Self.log.error("starting the Live Activity failed: \(error.localizedDescription)")
    }
  }

  /// Updates the activity with the content and a stale date pushed forward.
  private func push(_ content: ConversationActivityAttributes.ContentState) async {
    guard let activityID else { return }
    lastContent = content
    scheduleRefresh()
    await Self.update(activityID, content: Self.content(content))
  }

  private func scheduleRefresh() {
    refresh?.cancel()
    refresh = Task { [weak self] in
      try? await Task.sleep(for: Self.refreshAfter)
      guard !Task.isCancelled, let self, let content = self.lastContent else { return }
      await self.push(content)
    }
  }

  private typealias Content = ActivityContent<ConversationActivityAttributes.ContentState>

  private static func content(_ state: ConversationActivityAttributes.ContentState) -> Content {
    ActivityContent(state: state, staleDate: .now.addingTimeInterval(TimeInterval(staleAfter.components.seconds)))
  }

  @concurrent
  private nonisolated static func update(_ id: String, content: Content) async {
    guard let activity = Activity<ConversationActivityAttributes>.activities.first(where: { $0.id == id }) else {
      return
    }
    await activity.update(content)
  }

  @concurrent
  private nonisolated static func end(_ ids: [String]) async {
    for activity in Activity<ConversationActivityAttributes>.activities where ids.contains(activity.id) {
      await activity.end(nil, dismissalPolicy: .immediate)
    }
  }
}
