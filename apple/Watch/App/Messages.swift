import NoberroKit

/// The words the watch shows when something did not go as asked.
enum Messages {
  /// Why a conversation ended, or nil for a plain ending (a goodbye, or hanging up).
  static func ending(_ end: ConversationEnd, computer: String) -> String? {
    switch end.reason {
    case .ended, .hangup:
      nil
    case .replaced:
      "Another device took over the conversation."
    case .removed:
      "\(computer) unpaired this watch. Pair again through your iPhone."
    case .profileChanged:
      "The active assistant changed on \(computer)."
    case .noAssistant:
      "No assistant on \(computer). Add a profile there to start a conversation."
    case .unavailable:
      "The assistant on \(computer) is unavailable."
    case .buttonUnavailable:
      "This button is no longer available on the active assistant."
    case .gone:
      "The conversation had already ended on \(computer)."
    case .error:
      end.message ?? "\(computer) ended the conversation because of an error."
    case .unreachable:
      "Can't reach \(computer). Join the watch to the computer's network, or keep your iPhone nearby."
    case .connectionLost:
      "Lost the connection to \(computer)."
    case .microphoneDenied:
      "Noberro can't use the microphone. Allow it in Settings, Privacy & Security, Microphone."
    case .localNetworkDenied:
      "Noberro isn't allowed on the local network, so it can't reach \(computer)."
    case .audioFailed:
      end.message ?? "The watch's audio could not start."
    case .notPaired:
      "This watch is no longer paired with \(computer). Pair again through your iPhone."
    }
  }

  /// The conversation's computer is no longer paired with this watch, which forgets it.
  static func unpairs(_ end: ConversationEnd) -> Bool {
    end.reason == .removed || end.reason == .notPaired
  }

  /// Every computer the iPhone is paired with is already paired with this watch.
  static let allComputersPaired =
    "This watch already has every computer your iPhone is paired with. Pair the new computer on your iPhone first."

  /// Why pairing through the iPhone failed.
  ///
  /// - Parameters:
  ///   - error: What asking the iPhone, or `PairingService.pair`, threw.
  ///   - computer: The computer being paired, once it is known.
  ///   - phoneAppInstalled: Whether the iPhone has the Noberro app.
  static func pairingFailure(_ error: any Error, computer: String?, phoneAppInstalled: Bool) -> String {
    switch error {
    case CompanionPairingError.phoneUnreachable:
      phoneAppInstalled
        ? "Can't reach your iPhone. Open Noberro on it, keep it nearby, and try again."
        : "Install Noberro on your iPhone and pair it with your computer first."
    case CompanionPairingError.phoneNotPaired:
      if let computer {
        "Noberro on your iPhone is no longer paired with \(computer). Pair it there again, then try again."
      } else {
        "Noberro on your iPhone isn't paired with a computer. Pair it first, then try again."
      }
    case CompanionPairingError.computerUnreachable(let message):
      "Your iPhone can't reach your computer. \(message)"
    case CompanionPairingError.phoneLocalNetworkDenied:
      "Noberro on your iPhone can't reach your computer because it doesn't have local network access. Turn it on "
        + "in the iPhone's Settings, Privacy & Security, Local Network, then try again."
    case CompanionPairingError.phone(let message):
      "Your iPhone couldn't get a pairing code. \(message)"
    case CompanionPairingError.invalidReply, is PairingOfferError:
      "Your iPhone sent a pairing code this watch can't read. Update Noberro on both devices."
    case PairingError.unreachable:
      "This watch can't reach \(computer ?? "your computer"). Join the watch to the computer's network, "
        + "or keep your iPhone nearby."
    case PairingError.localNetworkDenied:
      "Noberro isn't allowed on the local network, so it can't reach \(computer ?? "your computer")."
    default:
      error.localizedDescription
    }
  }
}
