import Foundation

/// The protocol version this kit speaks.
public let remoteProtocolVersion = 5

/// The computer owns the profile. Only its stable id and display name cross the wire.
public struct AssistantProfile: Codable, Equatable, Sendable, Identifiable {
  public let id: String
  public let name: String

  public init(id: String, name: String) {
    self.id = id
    self.name = name
  }

  static func decode(_ value: Any?) -> Self? {
    guard let fields = value as? [String: String], let id = fields["id"], let name = fields["name"] else { return nil }
    return Self(id: id, name: name)
  }
}

/// The computer's assistants in display order. An empty list has no active id.
public struct AssistantProfiles: Codable, Equatable, Sendable {
  public let active: String?
  public let profiles: [AssistantProfile]

  public init(active: String?, profiles: [AssistantProfile]) {
    self.active = active
    self.profiles = profiles
  }
}

struct ProfileChoice: Codable, Sendable {
  let profile: String
}

/// Only the stable id and label are public to paired devices. Instructions stay on the computer.
public struct AssistantButton: Equatable, Sendable, Identifiable {
  public let id: String
  public let name: String

  public init(id: String, name: String) {
    self.id = id
    self.name = name
  }
}

/// Assistant availability, independent of the network route and of microphone ownership.
public enum AssistantRoute: Equatable, Sendable {
  case available(AssistantProfile, buttons: [AssistantButton])
  case noAssistant
  case unavailable

  public var profile: AssistantProfile? {
    if case .available(let profile, _) = self { profile } else { nil }
  }

  public var buttons: [AssistantButton] {
    if case .available(_, let buttons) = self { buttons } else { [] }
  }

  public var title: String {
    switch self {
    case .available(let profile, _): profile.name
    case .noAssistant: "No assistant"
    case .unavailable: "Assistant unavailable"
    }
  }

  static func available(in object: [String: Any]) -> Self? {
    guard let profile = AssistantProfile.decode(object["profile"]),
      let entries = object["buttons"] as? [[String: String]], entries.count <= 3
    else { return nil }
    var buttons: [AssistantButton] = []
    for entry in entries {
      guard let id = entry["id"], let name = entry["name"], !buttons.contains(where: { $0.id == id }) else {
        return nil
      }
      buttons.append(AssistantButton(id: id, name: name))
    }
    return .available(profile, buttons: buttons)
  }
}

/// Where the person started a stream, independent of the current audio route.
public enum StreamSurface: String, Sendable {
  case iPhone = "iphone"
  case iPad = "ipad"
  case watch
  case carPlay = "carplay"
}

/// How a `hello` opens the stream.
public enum HelloStart: Equatable, Sendable {
  /// Opens a conversation, or takes over the one open at the computer.
  case talk
  /// Like `talk`, and runs a button on the active assistant.
  case button(String)
  /// Continues the conversation this device held when its last stream dropped.
  case resume
  /// Observes the shared conversation and sends text without taking over the audio.
  case chat
}

/// What the session on the computer is doing.
public enum SessionPhase: String, Sendable, Codable {
  /// The session is connecting to its voice provider.
  case connecting
  /// The session lost its voice provider and is connecting again.
  case reconnecting
  case listening
  case thinking
  case speaking
}

/// Who said a transcript line.
public enum TranscriptRole: String, Sendable, Codable {
  case user
  case assistant
}

/// A line of the conversation. An assistant line streams: the same `id` comes again with more text until final.
public struct TranscriptLine: Identifiable, Equatable, Sendable {
  public let id: UInt64
  public let role: TranscriptRole
  public let text: String
  public let isFinal: Bool

  public init(id: UInt64, role: TranscriptRole, text: String, isFinal: Bool) {
    self.id = id
    self.role = role
    self.text = text
    self.isFinal = isFinal
  }
}

/// A message from the device to the computer.
public enum DeviceMessage: Equatable, Sendable {
  case hello(HelloStart, surface: StreamSurface)
  case text(String)
  case reset
  case mute(Bool)
  case played(UInt64)
  case end
  /// How the device plays and records, after its audio starts and after every change.
  case audioSetup(AudioSetup)

  /// The JSON payload of the message frame.
  public var payload: Data {
    var object: [String: Any] = [:]
    switch self {
    case .hello(let start, let surface):
      object = ["type": "hello", "protocol": remoteProtocolVersion, "surface": surface.rawValue]
      switch start {
      case .talk: object["start"] = "talk"
      case .resume: object["start"] = "resume"
      case .chat: object["start"] = "chat"
      case .button(let id):
        object["start"] = "button"
        object["button"] = id
      }
    case .text(let text):
      object = ["type": "text", "text": text]
    case .reset:
      object = ["type": "reset"]
    case .mute(let muted):
      object = ["type": "mute", "muted": muted]
    case .played(let position):
      object = ["type": "played", "position": position]
    case .end:
      object = ["type": "end"]
    case .audioSetup(let setup):
      object = [
        "type": "audio_setup", "route": setup.route.wireName, "hardware_rate": Int(setup.hardwareRate.rounded()),
        "output_rate": Int(setup.outputRate.rounded()), "input": setup.input.wireName,
      ]
    }
    // A dictionary of strings, numbers, and booleans always serializes.
    return (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])) ?? Data()
  }
}

/// Why a conversation ended, from the computer or from this device.
public enum EndReason: String, Sendable, Codable {
  /// A spoken farewell, or the conversation was stopped at the computer.
  case ended
  /// The answer to this device hanging up.
  case hangup
  /// Another device took the conversation.
  case replaced
  /// This device was unpaired.
  case removed
  /// A resume found no conversation to continue.
  case gone
  case profileChanged = "profile_changed"
  case noAssistant = "no_assistant"
  case unavailable
  case buttonUnavailable = "button_unavailable"
  /// The session failed or refused the stream; the message says why.
  case error
  /// The computer could not be reached to open the conversation.
  case unreachable
  /// The stream dropped and could not be resumed in time.
  case connectionLost
  /// The microphone is not allowed for this app.
  case microphoneDenied
  /// Local network privacy keeps this app from reaching the computer.
  case localNetworkDenied
  /// The audio system could not start.
  case audioFailed
  /// This device is not paired with a computer.
  case notPaired
}

extension EndReason {
  /// The reasons the computer sends in `ended`; the others are this device's own.
  static let fromComputer: Set<EndReason> = [
    .ended, .hangup, .replaced, .removed, .gone, .error, .profileChanged, .noAssistant, .unavailable,
    .buttonUnavailable,
  ]
}

/// The end of a conversation: its reason and, when there is one, a readable message.
public struct ConversationEnd: Equatable, Sendable {
  public let reason: EndReason
  public let message: String?

  public init(reason: EndReason, message: String? = nil) {
    self.reason = reason
    self.message = message
  }
}

/// A message from the computer to the device. Unknown types decode as `unknown` and are skipped.
public enum ServerMessage: Equatable, Sendable {
  case ready(protocolVersion: Int, server: String, assistant: AssistantRoute)
  case route(AssistantRoute)
  case phase(SessionPhase)
  case muted(Bool)
  case flush
  case transcript(TranscriptLine)
  case clear(AssistantProfile)
  case chatState(busy: Bool, error: String?)
  case accepted
  case rejected(String)
  case tool(name: String, active: Bool)
  case notice(String)
  case ping
  case ended(ConversationEnd)
  case unknown

  /// Decodes a message frame's payload. A payload that is not a JSON object with a known shape is `unknown`.
  public init(payload: Data) {
    guard
      let object = try? JSONSerialization.jsonObject(with: payload) as? [String: Any],
      let type = object["type"] as? String
    else {
      self = .unknown
      return
    }
    self = Self.decode(type: type, object) ?? .unknown
  }

  private static func decode(type: String, _ object: [String: Any]) -> ServerMessage? {
    switch type {
    case "ready":
      guard let version = object["protocol"] as? Int, let server = object["server"] as? String else { return nil }
      guard let assistant = AssistantRoute.available(in: object) else { return nil }
      return .ready(protocolVersion: version, server: server, assistant: assistant)
    case "route":
      return AssistantRoute.available(in: object).map(ServerMessage.route)
    case "phase":
      return (object["phase"] as? String).flatMap(SessionPhase.init(rawValue:)).map(ServerMessage.phase)
    case "muted":
      return (object["muted"] as? Bool).map(ServerMessage.muted)
    case "flush":
      return .flush
    case "transcript":
      guard
        let id = (object["id"] as? NSNumber)?.uint64Value,
        let role = (object["role"] as? String).flatMap(TranscriptRole.init(rawValue:)),
        let text = object["text"] as? String,
        let isFinal = object["final"] as? Bool
      else { return nil }
      return .transcript(TranscriptLine(id: id, role: role, text: text, isFinal: isFinal))
    case "clear":
      return AssistantProfile.decode(object["profile"]).map(ServerMessage.clear)
    case "chat_state":
      guard let busy = object["busy"] as? Bool else { return nil }
      return .chatState(busy: busy, error: object["error"] as? String)
    case "accepted":
      return .accepted
    case "rejected":
      return (object["message"] as? String).map(ServerMessage.rejected)
    case "tool":
      guard let name = object["name"] as? String, let active = object["active"] as? Bool else { return nil }
      return .tool(name: name, active: active)
    case "notice":
      return (object["text"] as? String).map(ServerMessage.notice)
    case "ping":
      return .ping
    case "ended":
      let sent = (object["reason"] as? String).flatMap(EndReason.init(rawValue:))
      let reason = sent.flatMap { EndReason.fromComputer.contains($0) ? $0 : nil } ?? .error
      return .ended(ConversationEnd(reason: reason, message: object["message"] as? String))
    default:
      return nil
    }
  }
}
