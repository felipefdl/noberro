import AppIntents

/// The intents as App Shortcuts: Siri phrases, Spotlight, and the Action button. Talk and Catch me up use the
/// computer last used; their per-computer shortcuts come once for each paired computer, and the app refreshes them
/// with `updateAppShortcutParameters()` whenever the list of computers changes.
struct NoberroShortcuts: AppShortcutsProvider {
  static var appShortcuts: [AppShortcut] {
    AppShortcut(
      intent: StartConversationIntent(),
      phrases: [
        "Talk to \(.applicationName)",
        "Start \(.applicationName)",
        "Talk to my computer with \(.applicationName)",
      ],
      shortTitle: "Talk",
      systemImageName: "waveform")
    AppShortcut(
      intent: StartConversationIntent(),
      phrases: [
        "Talk to \(\.$computer) with \(.applicationName)",
        "Start \(.applicationName) with \(\.$computer)",
      ],
      shortTitle: "Talk to a computer",
      systemImageName: "desktopcomputer",
      parameterPresentation: ParameterPresentation(
        for: \.$computer,
        summary: Summary("Talk to \(\.$computer)"),
        optionsCollections: {
          OptionsCollection(ComputerQuery(), title: "Computers", systemImageName: "desktopcomputer")
        }))
    AppShortcut(
      intent: CatchUpIntent(),
      phrases: [
        "Catch me up with \(.applicationName)",
        "What did I miss in \(.applicationName)",
      ],
      shortTitle: "Catch me up",
      systemImageName: "text.bubble")
    AppShortcut(
      intent: CatchUpIntent(),
      phrases: [
        "Catch me up on \(\.$computer) with \(.applicationName)",
        "What did I miss on \(\.$computer) in \(.applicationName)",
      ],
      shortTitle: "Catch me up on a computer",
      systemImageName: "text.bubble",
      parameterPresentation: ParameterPresentation(
        for: \.$computer,
        summary: Summary("Catch me up on \(\.$computer)"),
        optionsCollections: {
          OptionsCollection(ComputerQuery(), title: "Computers", systemImageName: "desktopcomputer")
        }))
    AppShortcut(
      intent: EndConversationIntent(),
      phrases: [
        "End \(.applicationName)",
        "Hang up \(.applicationName)",
      ],
      shortTitle: "End conversation",
      systemImageName: "xmark.circle")
  }

  static let shortcutTileColor: ShortcutTileColor = .teal
}
