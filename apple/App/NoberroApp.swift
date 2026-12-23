import NoberroKit
import SwiftUI

@main
struct NoberroApp: App {
  @UIApplicationDelegateAdaptor(PhoneNotifications.self) private var notifications
  private let model = AppModel.shared

  init() {
    // Intents can launch the app in the background; they find the conversation here.
    IntentHost.commands = model
    #if DEBUG
      // Simulators without the Simulator app cannot confirm a noberro:// link or tap: `-NoberroPairingURI <uri>`
      // pairs at launch when this iPhone is not paired, and `-NoberroStart talk|brief` then starts a conversation.
      let defaults = UserDefaults.standard
      let uri = defaults.string(forKey: "NoberroPairingURI")
      let start: ConversationStart? =
        switch defaults.string(forKey: "NoberroStart") {
        case "talk": .talk
        case "brief": .brief
        default: nil
        }
      if uri != nil || start != nil {
        let model = model
        Task {
          if let uri, !model.isPaired { await model.pair(uri: uri) }
          if let start { model.start(start) }
        }
      }
    #endif
  }

  var body: some Scene {
    WindowGroup {
      RootView()
        .environment(model)
        .tint(Palette.ink)
        .onOpenURL { url in
          Task { await model.pair(uri: url.absoluteString) }
        }
    }
  }
}
