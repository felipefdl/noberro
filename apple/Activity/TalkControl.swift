import AppIntents
import SwiftUI
import WidgetKit

/// The control for Control Center, the Lock Screen, and the Action button: one tap starts a conversation.
struct TalkControl: ControlWidget {
  var body: some ControlWidgetConfiguration {
    StaticControlConfiguration(kind: "git.felipefdl.noberro.talk") {
      ControlWidgetButton(action: StartConversationIntent()) {
        Label("Talk", systemImage: "waveform")
      }
    }
    .displayName("Talk to your computer")
    .description("Starts a conversation with the computer Noberro is paired with.")
  }
}
