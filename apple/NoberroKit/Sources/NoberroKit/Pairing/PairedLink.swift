import Foundation

/// A computer this device is paired with, readable without unlocking the device's identity.
public struct PairedLink: Codable, Equatable, Sendable, Identifiable {
  /// The computer's identity: the SHA-256 fingerprint of its CA as lowercase hex. Pairing again with the same
  /// computer keeps it.
  public let id: String
  /// The computer's name, for display.
  public var computerName: String
  /// Addresses or host names the listener answers on, in the order to try. Editable, for example to add a VPN address.
  public var hosts: [String]
  /// The listener's port.
  public var port: UInt16
  /// The id the computer gave this device.
  public let deviceID: String
  /// The host the last stream opened on; it is tried first.
  public internal(set) var lastHost: String?

  public init(
    id: String, computerName: String, hosts: [String], port: UInt16, deviceID: String, lastHost: String? = nil
  ) {
    self.id = id
    self.computerName = computerName
    self.hosts = hosts
    self.port = port
    self.deviceID = deviceID
    self.lastHost = lastHost
  }

  /// The id of the computer whose CA has this SHA-256 fingerprint.
  static func id(caFingerprint: Data) -> String {
    caFingerprint.map { String(format: "%02x", $0) }.joined()
  }

  /// The hosts in the order to try: the last one that worked first, then the rest in their order.
  public var orderedHosts: [String] {
    guard let lastHost, hosts.contains(lastHost) else { return hosts }
    return [lastHost] + hosts.filter { $0 != lastHost }
  }

  /// The URL of an API path on one of the hosts, or nil when the host cannot form a URL.
  func url(host: String, path: String) -> URL? {
    Self.url(host: host, port: port, path: path)
  }

  static func url(host: String, port: UInt16, path: String) -> URL? {
    let authority =
      if host.contains(":") {
        "[\(host.replacing("%", with: "%25"))]"
      } else {
        host
      }
    return URL(string: "https://\(authority):\(port)\(path)")
  }

  /// Trims, drops empty entries and duplicates, keeping the order.
  static func normalized(_ hosts: [String]) -> [String] {
    var seen = Set<String>()
    return hosts.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter {
      !$0.isEmpty && seen.insert($0).inserted
    }
  }
}
