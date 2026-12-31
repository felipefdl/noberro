import Foundation
import NoberroKit

/// Pairing failures in plain words, and whether trying the same code again can help.
enum PairingMessage {
  static func text(for error: any Error) -> String {
    switch error {
    case PairingError.unreachable:
      "Couldn't reach the computer. Check that it's awake and online. For a direct connection, check Wi-Fi or VPN."
    case PairingError.localNetworkDenied:
      "To connect directly over Wi-Fi, allow Noberro in Settings, Privacy & Security, Local Network, then try again."
    case let error as PairingError:
      error.errorDescription ?? "Pairing failed."
    case let error as PairingOfferError:
      error.errorDescription ?? "This is not a Noberro pairing code."
    default:
      error.localizedDescription
    }
  }

  /// A setup response or transport diagnostic can contain private connection details.
  static func connectionFailure(_ error: PairingError) -> String {
    switch error {
    case .unreachable, .rejected(409, _):
      String(
        localized: """
          For first-time setup, turn on Tailcat in Noberro > Settings > Devices on your Mac. \
          Try again while connected directly over Wi-Fi or VPN.
          """)
    case .localNetworkDenied, .damagedPairing, .rejected(401, _), .cancelled, .noHosts:
      text(for: error)
    case .notPaired, .untrustedComputer:
      "Check that this is the right computer and pair again."
    case .keychain, .keyCreation:
      "This device couldn't save the connection. Unlock it and try again."
    case .rejected(503, _):
      "Tailcat isn't ready on your Mac. Wait a moment and try again."
    case .rejected(404, _), .invalidResponse:
      String(localized: "Update Noberro on your Mac and try again.")
    case .rejected, .routeConflict:
      String(localized: "Your Mac refused Tailcat setup. Try again later.")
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
