import Foundation

/// Something the computer sent on the talk stream.
public enum TalkEvent: Equatable, Sendable {
  /// The assistant's voice, decoded from one Opus packet: 16-bit little-endian mono PCM at 24,000 Hz.
  case audio(Data)
  /// An audio packet that did not decode. It is skipped, and its samples still count as played.
  case skippedAudio(samples: Int)
  case message(ServerMessage)
}

/// Opens `POST /v1/talk` streams. The conversation model talks to the computer only through this.
public protocol TalkTransport: Sendable {
  /// Opens a stream to one paired computer whose first frame is `hello` with `start`; it returns once the computer
  /// has answered `200`. `PairingError.notPaired` when that computer is not paired.
  func connect(_ start: HelloStart, surface: StreamSurface, to computer: PairedLink.ID) async throws -> any TalkChannel
}

/// The path actually carrying a stream, independent of the user's connection preference.
public enum ConnectionRoute: Sendable, Equatable {
  case direct
  case tailcat
}

/// One open talk stream.
public protocol TalkChannel: Sendable {
  var route: ConnectionRoute? { get }
  /// What the computer sends, in order. It finishes when the stream ends and throws when it fails.
  var events: AsyncThrowingStream<TalkEvent, any Error> { get }
  /// Queues a message frame to the computer.
  func send(_ message: DeviceMessage)
  /// Queues 20 ms of the microphone to the computer: 480 samples of 16-bit little-endian mono PCM at 24,000 Hz,
  /// sent as one Opus packet. Never blocks; on a slow link the oldest unsent audio is dropped.
  func sendAudio(_ pcm: Data)
  /// Ends the request body and the stream. `events` finishes.
  func close()
}

extension TalkChannel {
  public var route: ConnectionRoute? { nil }
}

/// Why a talk stream could not open or broke.
public enum TalkError: Error, Equatable, LocalizedError {
  /// The computer answered the stream with an error status.
  case rejected(status: Int, message: String?)
  /// No answer to the stream in time.
  case timedOut
  /// The computer sent something the protocol does not allow.
  case protocolViolation(String)
  /// None of the hosts could be reached.
  case unreachable(String)
  /// Local network privacy keeps this app from reaching the computer.
  case localNetworkDenied
  /// The listener did not prove it is the paired computer.
  case untrustedComputer

  public var errorDescription: String? {
    switch self {
    case .rejected(_, let message): message ?? "The computer refused the conversation."
    case .timedOut: "The computer did not answer in time."
    case .protocolViolation(let detail): "The computer sent something unexpected: \(detail)."
    case .unreachable(let message): message
    case .localNetworkDenied: PairingError.localNetworkHelp
    case .untrustedComputer: "The computer did not prove it is the one this device paired with."
    }
  }
}

/// The transport over URLSession: one bidirectional HTTP/2 stream per conversation, with the device's client
/// certificate and the stored CA as the only anchor. Automatic selects one destination before sending `hello`.
public struct URLSessionTalkTransport: TalkTransport {
  typealias Open = @Sendable (URL, HelloStart, StreamSurface, Duration, PairedRoute) async throws -> any TalkChannel

  private let store: any PairingStore
  private let connectTimeout: Duration
  private let localNetwork: LocalNetworkAccess
  private let requester: any HostRequester
  private let open: Open

  public init(keychain: DeviceKeychain = DeviceKeychain(), connectTimeout: Duration = .seconds(5)) {
    self.init(store: keychain, connectTimeout: connectTimeout)
  }

  init(
    store: any PairingStore, connectTimeout: Duration = .seconds(5), localNetwork: LocalNetworkAccess = .live,
    requester: any HostRequester = URLSessionHostRequester(),
    open: @escaping Open = { try await TalkStream.open(url: $0, hello: $1, surface: $2, timeout: $3, route: $4) }
  ) {
    self.store = store
    self.connectTimeout = connectTimeout
    self.localNetwork = localNetwork
    self.requester = requester
    self.open = open
  }

  public func connect(_ start: HelloStart, surface: StreamSurface, to computer: PairedLink.ID) async throws
    -> any TalkChannel
  {
    guard let pairing = try store.pairing(computer) else { throw PairingError.notPaired }
    let route: PairedRoute
    do {
      route = try await PairedRoute(pairing, store: store, requester: requester, forStream: true)
    } catch PairingError.untrustedComputer {
      throw TalkError.untrustedComputer
    } catch PairingError.rejected(let status, let message) {
      throw TalkError.rejected(status: status, message: message)
    } catch PairingError.unreachable(let message) {
      // Chat and voice can retry a failed route, but not a broken pairing.
      throw TalkError.unreachable(message)
    } catch PairingError.cancelled {
      throw CancellationError()
    }
    var failure: any Error = TalkError.unreachable("No address of the computer answered.")
    for host in route.hosts {
      guard let url = PairedLink.url(host: host, port: route.port, path: "/v1/talk") else { continue }
      try Task.checkCancellation()
      do {
        let stream = try await open(url, start, surface, connectTimeout, route)
        if route.kind == .direct { store.recordWorkingHost(host, for: computer) }
        return stream
      } catch let error as TalkError {
        // A computer that answered with an error status gives the same answer on any address.
        if case .rejected = error { throw error }
        // Another host may still be the computer. A host that failed trust is the failure to report otherwise,
        // then one that local network privacy held back.
        if error == .untrustedComputer || !Self.outranks(failure) { failure = error }
      } catch {
        try Task.checkCancellation()
        if await localNetwork.isHeldBack(error) {
          if failure as? TalkError != .untrustedComputer { failure = TalkError.localNetworkDenied }
        } else if !Self.outranks(failure) {
          failure = TalkError.unreachable(error.localizedDescription)
        }
      }
    }
    throw failure
  }

  /// Whether a host's failure says more than an unreachable host's would.
  private static func outranks(_ failure: any Error) -> Bool {
    failure as? TalkError == .untrustedComputer || failure as? TalkError == .localNetworkDenied
  }
}
