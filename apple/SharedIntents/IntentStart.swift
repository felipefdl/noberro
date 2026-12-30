import AppIntents
import NoberroKit

/// Why an intent could not run. The iPhone app and the watch app word it for their own device.
nonisolated enum ConversationIntentError: Error, Equatable, CustomLocalizedStringResourceConvertible {
  case unavailable
  case buttonUnavailable
  case notPaired
  /// The computer named was unpaired or forgotten.
  case computerNotPaired(String)
  /// A conversation with another computer is open.
  case talkingWith(String)

  var localizedStringResource: LocalizedStringResource {
    #if os(watchOS)
      switch self {
      case .buttonUnavailable: "This button is no longer available on the active assistant."
      case .unavailable: "Open Noberro and try again."
      case .notPaired: "This watch is not paired with a computer yet. Open Noberro to pair."
      case .computerNotPaired(let name):
        "This watch is no longer paired with \(name). Pair it again through your iPhone."
      case .talkingWith(let name): "Noberro is talking with \(name). End that conversation first."
      }
    #else
      switch self {
      case .buttonUnavailable: "This button is no longer available on the active assistant."
      case .unavailable: "Open Noberro and try again."
      case .notPaired: "Noberro is not paired with a computer yet. Open Noberro to pair."
      case .computerNotPaired(let name): "Noberro is no longer paired with \(name). Open Noberro to pair again."
      case .talkingWith(let name): "Noberro is talking with \(name). End that conversation first."
      }
    #endif
  }
}

/// Which computer a start intent talks with, as a plain value.
nonisolated enum IntentStart: Equatable {
  /// Select this computer and start a conversation with it.
  case start(PairedLink)
  /// A conversation with that computer is already open: nothing to do.
  case alreadyLive
  /// No computer is paired: the app shows how to pair.
  case notPaired

  /// No computer named means the one last used. A named computer must still be paired, and a conversation that is
  /// already open must be with it.
  static func choose(
    _ requested: ComputerEntity?, computers: [PairedLink], selected: PairedLink?, live: PairedLink?
  ) throws(ConversationIntentError) -> IntentStart {
    guard let requested else {
      if live != nil { return .alreadyLive }
      guard let selected else { return .notPaired }
      return .start(selected)
    }
    guard let link = computers.first(where: { $0.id == requested.id }) else {
      throw .computerNotPaired(requested.name)
    }
    if let live {
      guard live.id == link.id else { throw .talkingWith(live.computerName) }
      return .alreadyLive
    }
    return .start(link)
  }
}
