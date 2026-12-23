#if !os(watchOS)
  import Foundation

  /// Race only non-consuming, trusted probes. The caller sends its request once, to the winning host or the tunnel.
  enum DirectProbe {
    private enum Answer: Sendable {
      case reachable(String)
      case unavailable
      case failed(PairingError)
      case deadline
    }

    static func host(
      hosts: [String], port: UInt16, trust: TrustRequirement, requester: any HostRequester,
      ticker: Ticker = Ticker(ContinuousClock())
    ) async throws(PairingError) -> String? {
      guard !Task.isCancelled else { throw .cancelled }
      let deadline = ticker.now() + .milliseconds(1500)
      // QR codes and edited lists have no host count limit. Leave time for later addresses even if the first
      // batch is entirely silent, without starting an unbounded number of URLSessions.
      let width = 6
      var remaining = hosts[...]
      var untrusted = false
      while !remaining.isEmpty {
        let now = ticker.now()
        guard now < deadline else { break }
        let batches = (remaining.count + width - 1) / width
        let answer = await race(
          remaining.prefix(width), port: port, trust: trust, requester: requester, ticker: ticker,
          until: now + (deadline - now) / batches)
        guard !Task.isCancelled else { throw .cancelled }
        switch answer {
        case .reachable(let host): return host
        case .failed(.untrustedComputer): untrusted = true
        case .failed(let error): throw error
        case .unavailable, .deadline: break
        }
        remaining = remaining.dropFirst(width)
      }
      if untrusted { throw .untrustedComputer }
      return nil
    }

    private static func race(
      _ hosts: ArraySlice<String>, port: UInt16, trust: TrustRequirement, requester: any HostRequester,
      ticker: Ticker, until deadline: Duration
    ) async -> Answer {
      await withTaskGroup(of: Answer.self) { group in
        defer { group.cancelAll() }
        group.addTask {
          try? await ticker.sleepUntil(deadline)
          return .deadline
        }
        for host in hosts {
          group.addTask {
            await probe(host: host, port: port, trust: trust, requester: requester)
          }
        }
        var result = Answer.unavailable
        for _ in hosts {
          guard let answer = await group.next() else { break }
          switch answer {
          case .failed(.untrustedComputer):
            // A stale address may belong to someone else. Another direct host can still prove its identity.
            result = answer
          case .unavailable: continue
          case .deadline: return result
          case .reachable, .failed: return answer
          }
        }
        return result
      }
    }

    private static func probe(
      host: String, port: UInt16, trust: TrustRequirement, requester: any HostRequester
    ) async -> Answer {
      guard !Task.isCancelled else { return .failed(.cancelled) }
      guard let url = PairedLink.url(host: host, port: port, path: "/v1/pair") else { return .unavailable }
      var request = URLRequest(url: url)
      request.httpMethod = "HEAD"
      do throws(HostRequestError) {
        let (_, response) = try await requester.send(request, trust: trust, session: nil)
        guard let http = response as? HTTPURLResponse else { return .failed(.invalidResponse) }
        guard http.statusCode == 204 else {
          return .failed(.rejected(status: http.statusCode, message: nil))
        }
        return .reachable(host)
      } catch {
        guard case .failed(let cause) = error else { return .failed(.untrustedComputer) }
        if cause is CancellationError { return .failed(.cancelled) }
        switch (cause as? URLError)?.code {
        case .cancelled, .userCancelledAuthentication:
          return .failed(.cancelled)
        case .cannotFindHost, .cannotConnectToHost, .timedOut, .networkConnectionLost, .dnsLookupFailed,
          .notConnectedToInternet, .dataNotAllowed, .internationalRoamingOff, .callIsActive:
          return .unavailable
        case .secureConnectionFailed, .serverCertificateHasBadDate, .serverCertificateUntrusted,
          .serverCertificateHasUnknownRoot, .serverCertificateNotYetValid, .clientCertificateRejected,
          .clientCertificateRequired, .userAuthenticationRequired:
          return .failed(.untrustedComputer)
        default:
          return .failed(.invalidResponse)
        }
      }
    }
  }
#endif
