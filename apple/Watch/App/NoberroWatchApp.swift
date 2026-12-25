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
    #if DEBUG && targetEnvironment(simulator)
      TestLaunch.configure(audio)
    #endif
    let conversation = Conversation(transport: URLSessionTalkTransport(), audio: audio)
    // The microphone can also fail to come back after a restart, with the conversation open. The conversation owns
    // the audio, so the audio only refers back to it.
    audio.onMicrophoneFailure = { [weak conversation] error in
      conversation?.callAudioFailed(error)
    }
    let model = WatchModel(
      client: LivePairingClient(companion: companion),
      conversation: conversation,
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
