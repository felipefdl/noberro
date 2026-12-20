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

/// Opens Noberro and starts a conversation that begins with a spoken catch-up, with the computer last used unless
/// one is named.
struct CatchUpIntent: AppIntent {
  static let title: LocalizedStringResource = "Catch up with your computer"
  static let description = IntentDescription(
    "Opens Noberro and starts a conversation in which your computer first tells you what happened. Without a computer, it is the one you used last."
  )
  static var supportedModes: IntentModes { .foreground(.immediate) }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }
  static var parameterSummary: some ParameterSummary {
    Summary("Catch up with \(\.$computer)")
  }

  @Parameter(title: "Computer", description: "Leave empty for the computer you used last.")
  var computer: ComputerEntity?

  @Dependency private var model: WatchModel

  @MainActor
  func perform() async throws -> some IntentResult {
    try model.start(.brief, requested: computer)
    return .result()
  }
}
