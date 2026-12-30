import Intents
import NoberroKit
import SwiftUI

@main
struct NoberroApp: App {
  @UIApplicationDelegateAdaptor(CallIntentDelegate.self) private var callDelegate
  private let model = AppModel.shared

  init() {
    // Intents can launch the app in the background; they find the conversation here.
    IntentHost.commands = model
    #if DEBUG
      // Simulators without the Simulator app cannot confirm a noberro:// link or tap: `-NoberroPairingURI <uri>`
      // pairs at launch when this iPhone is not paired, and `-NoberroStart talk|button:<id>` then starts a conversation.
      let defaults = UserDefaults.standard
      let uri = defaults.string(forKey: "NoberroPairingURI")
      let start = DeepLink.launchStart(defaults)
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
        .onContinueUserActivity(NSStringFromClass(INStartCallIntent.self)) { activity in
          guard let intent = activity.interaction?.intent as? INStartCallIntent, intent.isNoberroCall else { return }
          model.start(.talk)
        }
        .onContinueUserActivity("INStartAudioCallIntent") { activity in
          guard activity.interaction?.hasNoberroAudioContact == true else { return }
          model.start(.talk)
        }
        .onOpenURL { url in
          if let start = DeepLink.start(for: url) {
            model.start(start)
          } else if url.host() == "pair" {
            Task { await model.pair(uri: url.absoluteString) }
          }
        }
    }
  }
}

/// Phone asks for a call handler before it hands the request to the SwiftUI scene.
final class CallIntentDelegate: NSObject, UIApplicationDelegate {
  func application(_ application: UIApplication, handlerFor intent: INIntent) -> Any? {
    intent is INStartCallIntent ? RedialHandler() : nil
  }
}

private nonisolated final class RedialHandler: NSObject, INStartCallIntentHandling {
  func handle(intent: INStartCallIntent, completion: @escaping (INStartCallIntentResponse) -> Void) {
    guard intent.isNoberroCall else {
      completion(INStartCallIntentResponse(code: .failure, userActivity: nil))
      return
    }
    // iOS attaches the original interaction. Only the foreground scene starts the microphone.
    let activity = NSUserActivity(activityType: NSStringFromClass(INStartCallIntent.self))
    completion(INStartCallIntentResponse(code: .continueInApp, userActivity: activity))
  }
}

extension INInteraction {
  // Phone still sends an audio-only activity. Read its public contacts parameter without the deprecated intent class.
  var hasNoberroAudioContact: Bool {
    let contacts = INParameter(for: type(of: intent), keyPath: #keyPath(INStartCallIntent.contacts))
    return CallerIdentity.matches(parameterValue(for: contacts) as? [INPerson])
  }
}

extension INStartCallIntent {
  nonisolated var isNoberroCall: Bool {
    callCapability != .videoCall && destinationType != .emergency && destinationType != .voicemail
      && CallerIdentity.matches(contacts ?? callRecordToCallBack?.participants)
  }
}

extension CallerIdentity {
  /// Recents keeps the original handle even if the caller card has since been enabled or removed.
  fileprivate nonisolated static func matches(_ people: [INPerson]?) -> Bool {
    guard let people, people.count == 1,
      let handle = people.first?.personHandle, let value = handle.value, handle.type != .emailAddress
    else { return false }

    if value == name { return true }
    return value.lazy.filter { !" ()-.".contains($0) }.elementsEqual(phoneNumber)
  }
}
