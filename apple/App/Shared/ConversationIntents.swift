import AppIntents
import NoberroKit

// Compiled into the app and the widget extension: the extension's Live Activity buttons and control name these
// intents, and `allowedExecutionTargets` runs every one of them in the app, which owns the conversation.

/// What the intents ask of the app. The app registers its model in `IntentHost` at launch.
@MainActor
protocol ConversationCommands: AnyObject {
  /// Every paired computer, by name.
  var pairedComputers: [PairedLink] { get }
  /// The computer last used, nil when none is paired.
  var selectedComputer: PairedLink? { get }
  /// The computer of the open or opening conversation, nil when none is live.
  var liveComputer: PairedLink? { get }
  /// Starting needs the app on screen first: the microphone permission has not been asked yet.
  var needsForegroundToStart: Bool { get }
  /// Keep the intent running until the call starts or fails. iOS can suspend us as soon as it returns.
  func startFromIntent(_ mode: ConversationStart, with computer: PairedLink) async throws
  /// Hangs up and removes the Live Activity, also one left from a killed run, before returning: the app may be
  /// suspended as soon as the intent returns.
  func endConversation() async
  /// Mutes or unmutes, and returns once the Live Activity shows it.
  func setMutedShowingActivity(_ muted: Bool) async
}

/// Where the intents find the app's conversation.
@MainActor
enum IntentHost {
  static var commands: (any ConversationCommands)?

  static func resolve() throws(ConversationIntentError) -> any ConversationCommands {
    guard let commands else { throw .unavailable }
    return commands
  }
}

/// Opens a conversation with a paired computer, the one last used unless one is named, and starts listening.
/// The phone schema lets iOS validate a background button press as a request to start a call.
@AppIntent(schema: .phone.startCall)
struct StartConversationIntent: AudioRecordingIntent, LiveActivityIntent {
  static let title: LocalizedStringResource = "Talk to your computer"
  static let description = IntentDescription(
    "Starts a conversation with a computer Noberro is paired with. Without a computer, it talks with the one you used last."
  )
  static var supportedModes: IntentModes { [.background, .foreground(.dynamic)] }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }
  static var authenticationPolicy: IntentAuthenticationPolicy { .alwaysAllowed }
  static var parameterSummary: some ParameterSummary {
    Summary("Talk to \(\.$computer)")
  }

  var destination: CallDestination
  var audioVisualMode: CallMode

  @Parameter(title: "Computer", description: "Leave empty for the computer you used last.")
  var computer: ComputerEntity?

  // Controls and saved Talk shortcuts already specify the action. Only the computer can vary.
  init() {
    destination = .person(NoberroRecipient())
    audioVisualMode = .audio
  }

  func perform() async throws -> some IntentResult {
    try await ConversationStarter.start(.talk, with: computer, from: self)
    return .result()
  }
}

/// Opens a conversation that begins with a spoken catch-up, with the computer last used unless one is named.
struct CatchUpIntent: AudioRecordingIntent, LiveActivityIntent {
  static let title: LocalizedStringResource = "Catch me up"
  static let description = IntentDescription(
    "Starts a conversation in which your computer first tells you what happened while you were away. Without a computer, it is the one you used last."
  )
  static var supportedModes: IntentModes { [.background, .foreground(.dynamic)] }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }
  static var parameterSummary: some ParameterSummary {
    Summary("Catch me up on \(\.$computer)")
  }

  @Parameter(title: "Computer", description: "Leave empty for the computer you used last.")
  var computer: ComputerEntity?

  @MainActor
  func perform() async throws -> some IntentResult {
    try await ConversationStarter.start(.brief, with: computer, from: self)
    return .result()
  }
}

/// Hangs up the open conversation and removes its Live Activity, also when no conversation is open.
nonisolated struct EndConversationIntent: LiveActivityIntent {
  static let title: LocalizedStringResource = "End conversation"
  static let description = IntentDescription("Ends the conversation with your computer.")
  static var supportedModes: IntentModes { .background }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }

  @MainActor
  func perform() async throws -> some IntentResult {
    try await IntentHost.resolve().endConversation()
    return .result()
  }
}

/// Mutes or unmutes the microphone of the open conversation. A `SetValueIntent`, so the activity's Mute toggle flips
/// at the tap, before the app has run it.
struct SetMutedIntent: SetValueIntent, LiveActivityIntent {
  static let title: LocalizedStringResource = "Mute microphone"
  static let description = IntentDescription("Mutes or unmutes the microphone in the conversation.")
  static var supportedModes: IntentModes { .background }
  static var allowedExecutionTargets: IntentExecutionTargets { .main }

  @Parameter(title: "Muted", default: true)
  var value: Bool

  init() {}

  /// The toggle passes the value it flips to: the system does not set it on a Live Activity's toggle.
  init(value: Bool) {
    self.value = value
  }

  @MainActor
  func perform() async throws -> some IntentResult {
    try await IntentHost.resolve().setMutedShowingActivity(value)
    return .result()
  }
}

/// The start shared by the talk and catch-up intents: in the background when it can, else through the app.
@MainActor
private enum ConversationStarter {
  static func start(_ mode: ConversationStart, with computer: ComputerEntity?, from intent: some AppIntent)
    async throws
  {
    let commands = try IntentHost.resolve()
    let choice = try IntentStart.choose(
      computer, computers: commands.pairedComputers, selected: commands.selectedComputer, live: commands.liveComputer)
    switch choice {
    case .alreadyLive:
      return
    case .notPaired:
      // The app shows how to pair.
      guard intent.systemContext.currentMode.canContinueInForeground else { throw ConversationIntentError.notPaired }
      try await intent.continueInForeground(alwaysConfirm: false)
    case .start(let link):
      if commands.needsForegroundToStart {
        guard intent.systemContext.currentMode.canContinueInForeground else {
          throw intent.needsToContinueInForegroundError("Noberro needs to ask for the microphone first.")
        }
        try await intent.continueInForeground(alwaysConfirm: false)
      }
      try await commands.startFromIntent(mode, with: link)
    }
  }
}
