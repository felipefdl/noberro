import CryptoKit
import Foundation
import Security
import Synchronization

/// How a connection decides to trust the listener.
enum TrustRequirement: Sendable {
  /// Pairing: the presented chain must contain a certificate whose SHA-256 is this fingerprint, and that
  /// certificate is the only anchor.
  case pinned(caFingerprint: Data)
  /// After pairing: the stored CA is the only anchor.
  case anchored(Credentials)
}

/// The TLS side of every request: server trust for the name `noberro` against one anchor, and the client
/// certificate when there is one.
struct TLSChallengeHandler: Sendable {
  let trust: TrustRequirement

  /// The SSL policy name every listener certificate carries, whatever address was dialed.
  static let serverName = "noberro"

  func respond(to challenge: URLAuthenticationChallenge) -> (URLSession.AuthChallengeDisposition, URLCredential?) {
    switch challenge.protectionSpace.authenticationMethod {
    case NSURLAuthenticationMethodServerTrust:
      guard let serverTrust = challenge.protectionSpace.serverTrust, evaluate(serverTrust) else {
        return (.cancelAuthenticationChallenge, nil)
      }
      return (.useCredential, URLCredential(trust: serverTrust))
    case NSURLAuthenticationMethodClientCertificate:
      guard case .anchored(let credentials) = trust else { return (.performDefaultHandling, nil) }
      return (
        .useCredential, URLCredential(identity: credentials.identity, certificates: nil, persistence: .forSession)
      )
    default:
      return (.performDefaultHandling, nil)
    }
  }

  private func evaluate(_ serverTrust: SecTrust) -> Bool {
    let anchor: SecCertificate? =
      switch trust {
      case .pinned(let fingerprint): Self.certificate(in: serverTrust, matching: fingerprint)
      case .anchored(let credentials): credentials.ca
      }
    guard let anchor else { return false }
    return Self.evaluate(serverTrust, anchor: anchor)
  }

  static func evaluate(_ serverTrust: SecTrust, anchor: SecCertificate) -> Bool {
    let policy = SecPolicyCreateSSL(true, serverName as CFString)
    guard
      SecTrustSetPolicies(serverTrust, policy) == errSecSuccess,
      SecTrustSetAnchorCertificates(serverTrust, [anchor] as CFArray) == errSecSuccess,
      SecTrustSetAnchorCertificatesOnly(serverTrust, true) == errSecSuccess,
      SecTrustSetNetworkFetchAllowed(serverTrust, false) == errSecSuccess
    else { return false }
    return SecTrustEvaluateWithError(serverTrust, nil)
  }

  static func certificate(in serverTrust: SecTrust, matching fingerprint: Data) -> SecCertificate? {
    let chain = (SecTrustCopyCertificateChain(serverTrust) as? [SecCertificate]) ?? []
    return chain.first { sha256(SecCertificateCopyData($0) as Data) == fingerprint }
  }
}

func sha256(_ data: Data) -> Data {
  Data(SHA256.hash(data: data))
}

/// A task delegate that answers TLS challenges for one request.
final class TLSTaskDelegate: NSObject, URLSessionTaskDelegate, Sendable {
  private let handler: TLSChallengeHandler
  private let rejected = Mutex(false)

  init(_ trust: TrustRequirement) {
    handler = TLSChallengeHandler(trust: trust)
  }

  /// The listener failed trust evaluation and the request was cancelled for it.
  var rejectedServer: Bool { rejected.withLock { $0 } }

  // An HTTP redirect must never move a pinned request off its selected route.
  func urlSession(
    _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
    newRequest request: URLRequest
  ) async -> URLRequest? {
    nil
  }

  func urlSession(
    _ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge
  ) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
    let answer = handler.respond(to: challenge)
    if answer.0 == .cancelAuthenticationChallenge {
      rejected.withLock { $0 = true }
      // Cancelling the challenge alone leaves the request waiting for its timeout.
      task.cancel()
    }
    return answer
  }
}

extension URLSessionConfiguration {
  /// An ephemeral configuration for the listener: TLS 1.3, no cache, no cookies, no waiting for a network.
  static func noberro(requestTimeout: TimeInterval) -> URLSessionConfiguration {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.tlsMinimumSupportedProtocolVersion = .TLSv13
    configuration.timeoutIntervalForRequest = requestTimeout
    configuration.waitsForConnectivity = false
    configuration.urlCache = nil
    configuration.httpCookieStorage = nil
    configuration.httpShouldSetCookies = false
    configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
    return configuration
  }
}
