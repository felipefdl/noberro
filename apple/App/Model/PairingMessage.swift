import NoberroKit

/// Pairing failures in plain words, and whether trying the same code again can help.
enum PairingMessage {
  static func text(for error: any Error) -> String {
    switch error {
    case PairingError.unreachable:
      "Couldn't reach the computer. Check that it's awake and on the same network as this iPhone, or on your VPN."
    case PairingError.localNetworkDenied:
      "Noberro needs local network access to reach your computer. Turn it on in Settings, Privacy & Security, "
        + "Local Network, then try again."
    case let error as PairingError:
      error.errorDescription ?? "Pairing failed."
    case let error as PairingOfferError:
      error.errorDescription ?? "This is not a Noberro pairing code."
    default:
      error.localizedDescription
    }
  }

  /// An unreachable computer may answer later, and local network access may be turned on; a used or expired code
  /// never works.
  static func canRetry(_ error: any Error) -> Bool {
    switch error {
    case PairingError.unreachable, PairingError.localNetworkDenied: true
    default: false
    }
  }

  /// Whether the fix is in Settings.
  static func needsSettings(_ error: any Error) -> Bool {
    if case PairingError.localNetworkDenied = error { true } else { false }
  }
}
