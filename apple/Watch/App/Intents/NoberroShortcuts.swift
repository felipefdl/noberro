import AppIntents

/// Talk can name a computer. Assistant buttons come from the selected computer's active profile.
nonisolated struct NoberroShortcuts: AppShortcutsProvider {
  static var appShortcuts: [AppShortcut] {
    AppShortcut(
      intent: StartConversationIntent(),
      phrases: [
        "Talk to \(.applicationName)",
        "Start a conversation in \(.applicationName)",
      ],
      shortTitle: "Talk",
      systemImageName: "waveform"
    )
    AppShortcut(
      intent: StartConversationIntent(),
      phrases: [
        "Talk to \(\.$computer) with \(.applicationName)",
        "Start a conversation with \(\.$computer) in \(.applicationName)",
      ],
      shortTitle: "Talk to a computer",
      systemImageName: "desktopcomputer",
      parameterPresentation: ParameterPresentation(
        for: \.$computer,
        summary: Summary("Talk to \(\.$computer)"),
        optionsCollections: {
          OptionsCollection(ComputerQuery(), title: "Computers", systemImageName: "desktopcomputer")
        })
    )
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
  }
}
