import AppIntents

/// The App Shortcuts, available without setup in Siri, Spotlight, the Shortcuts app, and the Action button settings.
/// Talk and Catch up use the computer last used; their per-computer shortcuts come once for each paired computer,
/// and the model refreshes them with `updateAppShortcutParameters()` whenever the list of computers changes.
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
      intent: CatchUpIntent(),
      phrases: [
        "Catch me up with \(.applicationName)",
        "Get a briefing from \(.applicationName)",
      ],
      shortTitle: "Catch up",
      systemImageName: "text.bubble"
    )
    AppShortcut(
      intent: CatchUpIntent(),
      phrases: [
        "Catch me up on \(\.$computer) with \(.applicationName)",
        "Get a briefing from \(\.$computer) in \(.applicationName)",
      ],
      shortTitle: "Catch up with a computer",
      systemImageName: "text.bubble",
      parameterPresentation: ParameterPresentation(
        for: \.$computer,
        summary: Summary("Catch up with \(\.$computer)"),
        optionsCollections: {
          OptionsCollection(ComputerQuery(), title: "Computers", systemImageName: "desktopcomputer")
        })
    )
  }
}
