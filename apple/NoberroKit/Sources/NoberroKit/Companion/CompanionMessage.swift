import Foundation

/// The WatchConnectivity messages of companion pairing. The watch, which has no camera, asks the iPhone which
/// computers it is paired with, then asks for a pairing offer from one of them; the iPhone gets the offer from that
/// computer (`POST /v1/pairings`) and replies with its URI.
///
/// Requests: `{"request":"computers"}` and `{"request":"pairing-offer","computer":"<id>"}`. Replies:
/// `{"computers":[{"id":"<id>","name":"<name>"}]}`, `{"uri":"noberro://pair?..."}`, or a failure,
/// `{"error":"<text>","code":"<code>"}` with an optional code.
enum CompanionMessage {
  /// A request the iPhone answers.
  enum Request: Equatable, Sendable {
    /// The computers the iPhone is paired with.
    case computers
    /// A pairing offer from one of them.
    case offer(PairedLink.ID)
  }

  /// The codes a failure reply carries next to its text, so the watch can say it from its own point of view.
  enum FailureCode: String {
    case notPaired = "not-paired"
    case unreachable
    case localNetworkDenied = "local-network-denied"
  }

  // MARK: Requests

  static func encode(_ request: Request) -> Data {
    let object: [String: String] =
      switch request {
      case .computers: ["request": "computers"]
      case .offer(let id): ["request": "pairing-offer", "computer": id]
      }
    return json(object)
  }

  /// The request in a message, or nil when it is not one.
  static func request(in data: Data) -> Request? {
    guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
    switch object["request"] as? String {
    case "computers":
      return .computers
    case "pairing-offer":
      guard let id = object["computer"] as? String, !id.isEmpty else { return nil }
      return .offer(id)
    default:
      return nil
    }
  }

  // MARK: Replies

  static func reply(computers: [CompanionComputer]) -> Data {
    json(["computers": computers.map { ["id": $0.id, "name": $0.name] }])
  }

  static func reply(uri: String) -> Data {
    json(["uri": uri])
  }

  static func reply(error: String, code: FailureCode? = nil) -> Data {
    var object = ["error": error]
    object["code"] = code?.rawValue
    return json(object)
  }

  /// The failure reply for an error the iPhone's pairing threw.
  static func reply(failure: PairingError) -> Data {
    let code: FailureCode? =
      switch failure {
      case .notPaired, .damagedPairing, .rejected(status: 401, _): .notPaired
      case .unreachable: .unreachable
      case .localNetworkDenied: .localNetworkDenied
      default: nil
      }
    return reply(error: failure.localizedDescription, code: code)
  }

  /// The computers in a reply, or the iPhone's error.
  static func parseComputers(_ data: Data) throws(CompanionPairingError) -> [CompanionComputer] {
    let object = try parse(data)
    guard let entries = object["computers"] as? [[String: Any]] else { throw failure(in: object) }
    return try entries.map { entry throws(CompanionPairingError) in
      guard let id = entry["id"] as? String, let name = entry["name"] as? String else { throw .invalidReply }
      return CompanionComputer(id: id, name: name)
    }
  }

  /// The offer's URI in a reply, or the iPhone's error.
  static func parseOffer(_ data: Data) throws(CompanionPairingError) -> String {
    let object = try parse(data)
    guard let uri = object["uri"] as? String else { throw failure(in: object) }
    return uri
  }

  // MARK: Answering (iPhone)

  /// The iPhone's reply to a message from the watch.
  static func answer(_ message: Data, with pairing: PairingService) async -> Data {
    do throws(PairingError) {
      switch request(in: message) {
      case .computers:
        return reply(computers: try pairing.pairedComputers().map(CompanionComputer.init))
      case .offer(let id):
        return reply(uri: try await pairing.companionOfferURI(for: id))
      case nil:
        return reply(error: "The request was not understood.")
      }
    } catch {
      return reply(failure: error)
    }
  }

  // MARK: Parsing

  private static func parse(_ data: Data) throws(CompanionPairingError) -> [String: Any] {
    guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw .invalidReply }
    return object
  }

  /// The error a reply that is not the expected answer carries.
  private static func failure(in object: [String: Any]) -> CompanionPairingError {
    guard let message = object["error"] as? String else { return .invalidReply }
    switch (object["code"] as? String).flatMap(FailureCode.init(rawValue:)) {
    case .notPaired: return .phoneNotPaired
    case .unreachable: return .computerUnreachable(message)
    case .localNetworkDenied: return .phoneLocalNetworkDenied
    case nil: return .phone(message)
    }
  }

  private static func json(_ object: Any) -> Data {
    (try? JSONSerialization.data(withJSONObject: object, options: .sortedKeys)) ?? Data()
  }
}
