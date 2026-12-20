import AppIntents
import NoberroKit
import SwiftUI

@main
struct NoberroWatchApp: App {
  @State private var model: WatchModel

  init() {
    let companion = CompanionLink()
    companion.activate()
    // The model sets the boost on the audio the conversation plays through.
    let audio = VoiceAudio()
    let model = WatchModel(
      client: LivePairingClient(companion: companion),
      conversation: Conversation(transport: URLSessionTalkTransport(), audio: audio),
      applyBoost: { audio.boost = $0 })
    self.model = model
    AppDependencyManager.shared.add(dependency: model)
  }

  var body: some Scene {
    WindowGroup {
      RootView(model: model)
        .onOpenURL { url in
          if let start = DeepLink.start(for: url) { model.start(start) }
        }
        #if DEBUG
          .task { await TestLaunch.apply(to: model) }
        #endif
    }
  }
}
