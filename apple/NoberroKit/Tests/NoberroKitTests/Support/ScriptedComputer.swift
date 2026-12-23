import Foundation
import Security
import Synchronization

@testable import NoberroKit

/// A computer behind scripted addresses, with no network: each request to a host takes that host's next answer,
/// the last one repeating.
final class ScriptedComputer: HostRequester {
  enum Answer: Sendable {
    /// Local network privacy keeps the request on this device.
    case heldBack
    /// Nothing listens at the address.
    case refused
    /// The address never answers: the request times out after the request timeout on the clock.
    case silent
    /// The fixture computer answers `/v1/pair` for the fixture key.
    case pair(PairingFixture.Computer)
    /// The computer answers `200` with an empty body, as to `DELETE /v1/device`.
    case accept
    /// The computer answers `/v1/pairings` with the offer URI `offer from <host>`.
    case offer
    /// The computer answers with this status and JSON body.
    case json(status: Int, body: String)
  }

  /// A request that reached the scripted computer: its method, path, and body.
  struct Request: Equatable {
    let method: String
    let path: String
    let body: String?
  }

  private let clock: ManualClock
  private let state: Mutex<State>

  private struct State {
    var script: [String: [Answer]]
    var attempts: [String] = []
    var delivered: [String] = []
    var requests: [Request] = []
  }

  init(clock: ManualClock, script: [String: [Answer]]) {
    self.clock = clock
    state = Mutex(State(script: script))
  }

  /// Every host a request was made to, in order, held back or not.
  var attempts: [String] { state.withLock { $0.attempts } }
  /// The hosts whose request reached the computer.
  var delivered: [String] { state.withLock { $0.delivered } }
  /// Every request an answer was taken for, held back or not.
  var requests: [Request] { state.withLock { $0.requests } }

  func send(
    _ request: URLRequest, trust: TrustRequirement, session: URLSession?
  ) async throws(HostRequestError) -> (Data, URLResponse) {
    guard let url = request.url, let host = url.host() else { throw .failed(URLError(.badURL)) }
    let answer = state.withLock { state -> Answer in
      state.attempts.append(host)
      state.requests.append(
        Request(
          method: request.httpMethod ?? "GET", path: url.path(),
          body: request.httpBody.map { String(decoding: $0, as: UTF8.self) }))
      var answers = state.script[host] ?? [.refused]
      let answer = answers.count > 1 ? answers.removeFirst() : answers.first ?? .refused
      state.script[host] = answers
      if case .pair = answer { state.delivered.append(host) }
      return answer
    }
    switch answer {
    case .heldBack:
      throw .failed(URLError(.notConnectedToInternet, userInfo: [NSURLErrorFailingURLErrorKey: url]))
    case .refused:
      throw .failed(URLError(.cannotConnectToHost, userInfo: [NSURLErrorFailingURLErrorKey: url]))
    case .silent:
      do {
        try await clock.sleep(for: .seconds(HTTPExchange.requestTimeout))
      } catch {
        throw .failed(URLError(.cancelled))
      }
      throw .failed(URLError(.timedOut, userInfo: [NSURLErrorFailingURLErrorKey: url]))
    case .pair(let computer):
      return (PairingFixture.response(from: computer), try Self.ok(url))
    case .accept:
      return (Data(), try Self.ok(url))
    case .offer:
      let body = try? JSONSerialization.data(withJSONObject: ["uri": "offer from \(host)"])
      return (body ?? Data(), try Self.ok(url))
    case .json(let status, let body):
      return (Data(body.utf8), try Self.response(url, status: status))
    }
  }

  private static func ok(_ url: URL) throws(HostRequestError) -> HTTPURLResponse {
    try response(url, status: 200)
  }

  private static func response(_ url: URL, status: Int) throws(HostRequestError) -> HTTPURLResponse {
    guard let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/2", headerFields: nil)
    else { throw .failed(URLError(.badServerResponse)) }
    return response
  }
}

/// A device key with a certificate for it and two computers' CAs, made with OpenSSL for these tests
/// (`CN=Studio device`, `CN=Studio CA`, `CN=Office CA`), so pairing completes without a listener. A store made with
/// `MemoryPairingStore(fixedKey: PairingFixture.key)` gives every new key this one, so the certificate belongs to it.
enum PairingFixture {
  /// A computer that answers `/v1/pair`: its name, the device id it hands out, and its CA.
  struct Computer: Sendable {
    let name: String
    let deviceID: String
    let ca: String

    static let studio = Computer(name: "Studio", deviceID: "device-1", ca: studioCA)
    static let office = Computer(name: "Office", deviceID: "device-2", ca: officeCA)

    /// The id a device gives this computer.
    var id: PairedLink.ID { PairedLink.id(caFingerprint: sha256(PairingFixture.data(ca))) }
  }

  /// The P-256 private key in its X9.63 representation.
  static let key = data(
    "BHsHZfDzrA+zQPr5j0Lugh06RNPL5afbYOTS5xi0azec43Ji9OUwXDmyGk3apglMpgemD7MIy+1HjFj4SOC1k6lqN8lvao7jnQS/zoDblGxd/eks"
      + "bahEhvYIThnBVDuV1A==")
  static let certificate =
    "MIIBZjCCAQygAwIBAgIUT5xDdiJlB/gwLMnaHe6lrh293CIwCgYIKoZIzj0EAwIwGDEWMBQGA1UEAwwNU3R1ZGlvIGRldmljZTAgFw0yNjEy"
    + "MTcxNjI1MDlaGA8yMTI2MTEyMzE2MjUwOVowGDEWMBQGA1UEAwwNU3R1ZGlvIGRldmljZTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABHsH"
    + "ZfDzrA+zQPr5j0Lugh06RNPL5afbYOTS5xi0azec43Ji9OUwXDmyGk3apglMpgemD7MIy+1HjFj4SOC1k6mjMjAwMB0GA1UdDgQWBBSoivLD"
    + "HMcxgCWODI39ZseD8LH/yjAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0gAMEUCIQDc35yA+Vw7wifmJZuLfIn0NjCGYpVIyOjcU9qx"
    + "PDhtLwIgbLTeu2xMkbfwhHOq0qxYyf1/YzqR14jEluwaRzUqhR0="
  static let studioCA =
    "MIIBXTCCAQSgAwIBAgIUEUUbDkAYoDbG/pIKTBNYSyVKxV8wCgYIKoZIzj0EAwIwFDESMBAGA1UEAwwJU3R1ZGlvIENBMCAXDTI2MTIxNzE2"
    + "MjUwOVoYDzIxMjYxMTIzMTYyNTA5WjAUMRIwEAYDVQQDDAlTdHVkaW8gQ0EwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAT5ImgmX2c4MfTJ"
    + "oCfbxurAsna8jyVi+BEBwhF2dhE8nOzV026dQrYXwX3jrq4kNR7LVSioyxgLIs6yPhr03A4GozIwMDAdBgNVHQ4EFgQUBwu95EhyMFkO9IH5"
    + "mkVu9fbd980wDwYDVR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNHADBEAiAa29jsPBUldQ+8Xji/anFkIgLvv8xqnRNE7Uf+P/y0oAIgXK8I"
    + "jGotDOpWGp8hbGuz2AOUtZZO2A1nkvlss2+Hypo="
  static let officeCA =
    "MIIBXTCCAQSgAwIBAgIUPEVWvNkRccqzpQIGewgBfTOmefEwCgYIKoZIzj0EAwIwFDESMBAGA1UEAwwJT2ZmaWNlIENBMCAXDTI2MTIxOTE4"
    + "MDc1OVoYDzIxMjYxMTI1MTgwNzU5WjAUMRIwEAYDVQQDDAlPZmZpY2UgQ0EwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAASNc3xTJ/nrvK1v"
    + "wwmQ/M5kXUZq20qSEeINDBBOSJ/5zlbR6xgdvNJrFews2qifZZ8LKHeZ7J4Nsb2gXDATofb3ozIwMDAdBgNVHQ4EFgQU2ze290CxFG0+heHi"
    + "fKk8pQCDAZIwDwYDVR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNHADBEAiAErDCh3ZHQQe19hUBHp2aKfXiE7Aj7MM7gAr55diO3fgIgZfFZ"
    + "JyvaZRUN+R/BVWK7ZNv4rLjBk80yLp+SlNh/k28="

  /// A computer's answer to `/v1/pair`.
  static func response(from computer: Computer) -> Data {
    let object = [
      "device_id": computer.deviceID, "certificate": certificate, "ca": computer.ca, "server": computer.name,
    ]
    return (try? JSONSerialization.data(withJSONObject: object)) ?? Data()
  }

  /// An offer from a computer, with these hosts.
  static func offer(hosts: [String], from computer: Computer = .studio) throws -> PairingOffer {
    let fingerprint = sha256(data(computer.ca)).base64URLUnpadded
    let token = Data(repeating: 7, count: 32).base64URLUnpadded
    let hostItems = hosts.map { "h=\($0)" }.joined(separator: "&")
    let query = "v=\(remoteProtocolVersion)&n=\(computer.name)&p=3440&\(hostItems)&ca=\(fingerprint)&t=\(token)"
    return try PairingOffer(uri: "noberro://pair?\(query)")
  }

  static func data(_ base64: String) -> Data {
    Data(base64Encoded: base64) ?? Data()
  }
}
