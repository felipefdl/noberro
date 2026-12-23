import Foundation

#if !os(watchOS)
  import Tailcat
#endif

/// A pairing offer: the `noberro://pair` URI shown as a QR code or handed over by a paired device.
public struct PairingOffer: Equatable, Sendable {
  /// The computer's name, for display.
  public let computerName: String
  /// The listener's port.
  public let port: UInt16
  /// Addresses or host names the listener answers on, in the order to try.
  public let hosts: [String]
  /// SHA-256 of the CA certificate (DER).
  public let caFingerprint: Data
  /// The one-time pairing token, as written in the offer.
  public let token: String
  #if !os(watchOS)
    /// One-use invitation. Only the address returned over pinned TLS may be saved.
    let tailcatInvitation: String?
  #endif

  /// Parses and validates an offer URI.
  public init(uri: String) throws(PairingOfferError) {
    guard let components = URLComponents(string: uri.trimmingCharacters(in: .whitespacesAndNewlines)) else {
      throw .notAPairingOffer
    }
    try self.init(components: components)
  }

  /// Parses and validates an offer URL, such as one the app was opened with.
  public init(url: URL) throws(PairingOfferError) {
    guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
      throw .notAPairingOffer
    }
    try self.init(components: components)
  }

  private init(components: URLComponents) throws(PairingOfferError) {
    guard components.scheme?.lowercased() == "noberro", components.host?.lowercased() == "pair" else {
      throw .notAPairingOffer
    }
    let items = components.queryItems ?? []
    var seen = Set<String>()
    for item in items where ["v", "n", "p", "ca", "t", "tc"].contains(item.name) {
      guard seen.insert(item.name).inserted else { throw .notAPairingOffer }
    }
    func value(_ name: String) throws(PairingOfferError) -> String {
      guard let value = items.first(where: { $0.name == name })?.value, !value.isEmpty else {
        throw .missingField(name)
      }
      return value
    }

    let version = try value("v")
    guard version == String(remoteProtocolVersion) else { throw .unsupportedVersion(version) }

    computerName = try value("n")

    guard let port = UInt16(try value("p")), port > 0 else { throw .invalidPort }
    self.port = port

    hosts = PairedLink.normalized(items.compactMap { $0.name == "h" ? $0.value : nil })
    guard !hosts.isEmpty else { throw .missingField("h") }

    guard let fingerprint = Data(base64URLUnpadded: try value("ca")), fingerprint.count == 32 else {
      throw .invalidFingerprint
    }
    caFingerprint = fingerprint

    let token = try value("t")
    guard let tokenBytes = Data(base64URLUnpadded: token), tokenBytes.count == 32 else { throw .invalidToken }
    self.token = token

    #if !os(watchOS)
      if let item = items.first(where: { $0.name == "tc" }) {
        guard let invitation = item.value, (try? TailcatClient.validate(invitation)) != nil else {
          throw .notAPairingOffer
        }
        tailcatInvitation = invitation
      } else {
        tailcatInvitation = nil
      }
    #endif
  }
}

/// Why a URI is not a usable pairing offer.
public enum PairingOfferError: Error, Equatable, LocalizedError {
  case notAPairingOffer
  case unsupportedVersion(String)
  case missingField(String)
  case invalidPort
  case invalidFingerprint
  case invalidToken

  public var errorDescription: String? {
    switch self {
    case .notAPairingOffer: "This is not a Noberro pairing code."
    case .unsupportedVersion: "This pairing code is for another version of Noberro."
    case .missingField, .invalidPort, .invalidFingerprint, .invalidToken: "This pairing code is incomplete or damaged."
    }
  }
}
