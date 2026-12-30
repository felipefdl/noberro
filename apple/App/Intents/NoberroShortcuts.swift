import AppIntents

/// Talk can name a computer. Assistant buttons come from the selected computer's active profile.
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
      intent: RunButtonIntent(),
      phrases: ["Run \(\.$button) with \(.applicationName)"],
      shortTitle: "Run assistant button",
      systemImageName: "play.fill",
      parameterPresentation: ParameterPresentation(
        for: \.$button,
        summary: Summary("Run \(\.$button)"),
        optionsCollections: {
          OptionsCollection(ButtonQuery(), title: "Buttons", systemImageName: "play.fill")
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
