import AppIntents
import NoberroKit

/// Opens Noberro and starts a conversation with a paired computer, the one last used unless one is named: Siri, the
/// Action button, and Shortcuts.
struct StartConversationIntent: AppIntent {
  static let title: LocalizedStringResource = "Talk to your computer"
  static let description = IntentDescription(
    "Opens Noberro and starts a conversation with a computer this watch is paired with. Without a computer, it talks with the one you used last."
  )
  /// The microphone can only start while the app is in front, so the app opens before `perform()` runs.
  static var supportedModes: IntentModes { .foreground(.immediate) }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }
  static var parameterSummary: some ParameterSummary {
    Summary("Talk to \(\.$computer)")
  }

  @Parameter(title: "Computer", description: "Leave empty for the computer you used last.")
  var computer: ComputerEntity?

  @Dependency private var model: WatchModel

  @MainActor
  func perform() async throws -> some IntentResult {
    try model.start(.talk, requested: computer)
    return .result()
  }
}

struct RunButtonIntent: AppIntent {
  static let title: LocalizedStringResource = "Run assistant button"
  static let description = IntentDescription("Starts a conversation with a button on the selected computer.")
  static var supportedModes: IntentModes { .foreground(.immediate) }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }
  static var parameterSummary: some ParameterSummary {
    Summary("Run \(\.$button)")
  }

  @Parameter(title: "Button")
  var button: ButtonEntity

  @Dependency private var model: WatchModel

  @MainActor
  func perform() async throws -> some IntentResult {
    guard !model.isLive else { return .result() }
    guard model.selected != nil else { throw ConversationIntentError.notPaired }
    try model.start(.button(button.id), requested: nil)
    if let end = try await model.conversation.waitForStartup(), end.reason == .buttonUnavailable {
      throw ConversationIntentError.buttonUnavailable
    }
    return .result()
  }
}
