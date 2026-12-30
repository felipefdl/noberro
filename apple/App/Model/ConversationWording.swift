import Foundation
import NoberroKit

/// What the app says about a conversation: its phase, why it ended, and what VoiceOver announces.
enum ConversationWording {
  /// Chat and voice connect independently, so one may still be on the previous route after a network change.
  static func activeRoute(chat: ConnectionRoute?, voice: ConnectionRoute?) -> LocalizedStringResource {
    switch (chat, voice) {
    case (nil, nil): "Not connected"
    case (.direct, .tailcat): "Chat: Direct\nVoice: Tailcat"
    case (.tailcat, .direct): "Chat: Tailcat\nVoice: Direct"
    case (.direct, _), (nil, .direct): "Direct"
    case (.tailcat, _), (nil, .tailcat): "Tailcat"
    }
  }

  /// The Live Activity's status for a conversation state.
  static func status(_ state: ConversationState) -> ConversationActivityAttributes.Status {
    switch state {
    case .idle, .connecting, .active(.connecting): .connecting
    case .active(.listening): .listening
    case .active(.thinking): .thinking
    case .active(.speaking): .speaking
    case .active(.reconnecting), .reconnecting: .reconnecting
    case .ended: .ended
    }
  }

  /// The one-line phase under the control.
  static func phase(_ state: ConversationState, isMuted: Bool, tool: String?) -> String {
    state.isLive ? PhaseWording.text(status(state), isMuted: isMuted, tool: tool) : "Tap to talk"
  }

  /// Why a conversation ended, when it is worth saying: nil for an ordinary ending.
  static func endReason(_ end: ConversationEnd, computerName: String) -> String? {
    switch end.reason {
    case .ended, .hangup:
      nil
    case .replaced:
      "Another device took over the conversation."
    case .removed:
      "\(computerName) unpaired this iPhone."
    case .profileChanged:
      "The active assistant changed on \(computerName)."
    case .noAssistant:
      "No assistant on \(computerName). Add a profile there to start a conversation."
    case .unavailable:
      "The assistant on \(computerName) is unavailable."
    case .buttonUnavailable:
      "This button is no longer available on the active assistant."
    case .gone:
      "The conversation was already over on \(computerName)."
    case .error:
      end.message ?? "\(computerName) ended the conversation because of an error."
    case .unreachable:
      "Couldn't reach \(computerName). Check that it's awake and online, then check Connection in Settings."
    case .connectionLost:
      "The connection to \(computerName) was lost."
    case .microphoneDenied:
      "Noberro isn't allowed to use the microphone. Turn it on in Settings."
    case .localNetworkDenied:
      "To connect directly to \(computerName) over Wi-Fi, allow Noberro in Settings, Privacy & Security, Local Network."
    case .audioFailed:
      "Audio couldn't start." + (end.message.map { " \($0)" } ?? "")
    case .notPaired:
      "This iPhone isn't paired with a computer."
    }
  }

  /// What VoiceOver announces when the state changes, or nil to stay quiet. It never speaks while the assistant
  /// speaks, and says nothing for a change the person just caused by tapping.
  static func announcement(
    from old: ConversationState, to new: ConversationState, isMuted: Bool, tool: String?, computerName: String
  ) -> String? {
    guard old != new else { return nil }
    switch new {
    case .idle, .connecting, .active(.speaking):
      return nil
    case .active(.connecting):
      return old == .connecting ? nil : "Connecting"
    case .active(.listening), .active(.thinking), .active(.reconnecting), .reconnecting:
      return PhaseWording.text(status(new), isMuted: isMuted, tool: tool)
    case .ended(let end):
      return endReason(end, computerName: computerName) ?? "Conversation ended"
    }
  }
}
