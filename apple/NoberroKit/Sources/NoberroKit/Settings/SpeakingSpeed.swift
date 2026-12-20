import Foundation

/// A paired computer's speaking speed, as `GET /v1/speed` answers it: the computer's own setting for the voice
/// provider in use, the same for every device.
public struct SpeakingSpeed: Equatable, Sendable {
  /// The multiplier in effect.
  public let speed: Double
  /// The speeds to offer, ascending.
  public let presets: [Double]
  /// False when the voice provider in use cannot change its speed.
  public let adjustable: Bool

  public init(speed: Double, presets: [Double], adjustable: Bool) {
    self.speed = speed
    self.presets = presets
    self.adjustable = adjustable
  }

  /// The speeds to offer: the presets, and the speed in effect when it is not one of them, ascending.
  public var choices: [Double] {
    let current = Self.hundredths(speed)
    guard !presets.contains(where: { Self.hundredths($0) == current }) else { return presets }
    return (presets + [speed]).sorted()
  }

  /// Whether two speeds are the same one, as the computer stores them (in hundredths).
  public static func same(_ first: Double, _ second: Double) -> Bool {
    hundredths(first) == hundredths(second)
  }

  /// A speed as the Mac app labels it: `0.75x`, `1x`, `1.25x`, `1.5x`.
  public static func label(_ speed: Double) -> String {
    let hundredths = hundredths(speed)
    let whole = hundredths / 100
    let fraction = hundredths % 100
    return switch fraction {
    case 0: "\(whole)x"
    case let tenths where tenths % 10 == 0: "\(whole).\(tenths / 10)x"
    default: "\(whole).\(fraction < 10 ? "0" : "")\(fraction)x"
    }
  }

  private static func hundredths(_ speed: Double) -> Int {
    Int((speed * 100).rounded())
  }

  /// Decodes the answer to `GET` or `PUT /v1/speed`.
  static func decode(_ data: Data) throws(SpeedError) -> SpeakingSpeed {
    guard
      let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let speed = (object["speed"] as? NSNumber)?.doubleValue, speed > 0,
      let presets = (object["presets"] as? [NSNumber])?.map(\.doubleValue),
      let adjustable = object["adjustable"] as? Bool
    else { throw .failed(.invalidResponse) }
    return SpeakingSpeed(speed: speed, presets: presets.sorted(), adjustable: adjustable)
  }
}

/// Why the speaking speed could not be read or saved.
public enum SpeedError: Error, Equatable, LocalizedError {
  /// Noberro on the computer is older and has no speaking speed to offer (`404`).
  case olderComputer
  /// The voice provider in use cannot change its speed (`409`).
  case notAdjustable
  /// The request failed as other requests to the computer do: not paired, unreachable, local network access off,
  /// or an error the computer answered with.
  case failed(PairingError)

  public var errorDescription: String? {
    switch self {
    case .olderComputer: "Noberro on the computer is older. Update it to change the speed here."
    case .notAdjustable: "The computer's voice can't change its speed."
    case .failed(let error): error.errorDescription
    }
  }
}

/// Reads and changes a paired computer's speaking speed (`GET` and `PUT /v1/speed`), with the same trust, host
/// order, and local network handling as the other requests.
public struct SpeedService: Sendable {
  private let store: any PairingStore
  private let localNetwork: LocalNetworkAccess
  private let requester: any HostRequester

  public init(keychain: DeviceKeychain = DeviceKeychain()) {
    self.init(store: keychain)
  }

  init(
    store: any PairingStore, localNetwork: LocalNetworkAccess = .live,
    requester: any HostRequester = URLSessionHostRequester()
  ) {
    self.store = store
    self.localNetwork = localNetwork
    self.requester = requester
  }

  /// The speaking speed of one paired computer.
  public func speed(of computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed {
    try SpeakingSpeed.decode(try await send("GET", body: nil, to: computer))
  }

  /// Changes one paired computer's speaking speed and returns the speed now in effect: the computer clamps it to
  /// its range.
  public func setSpeed(_ speed: Double, for computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed {
    let body = (try? JSONSerialization.data(withJSONObject: ["speed": speed])) ?? Data()
    return try SpeakingSpeed.decode(try await send("PUT", body: body, to: computer))
  }

  private func send(_ method: String, body: Data?, to computer: PairedLink.ID) async throws(SpeedError) -> Data {
    do throws(PairingError) {
      guard let pairing = try store.pairing(computer) else { throw .notPaired }
      let credentials = try store.credentials(for: pairing)
      let (data, _) = try await HTTPExchange.send(
        method: method, path: "/v1/speed", body: body, hosts: pairing.link.orderedHosts, port: pairing.link.port,
        trust: .anchored(credentials), requester: requester, localNetwork: localNetwork)
      return data
    } catch .rejected(status: 404, message: _) {
      throw .olderComputer
    } catch .rejected(status: 409, message: _) {
      throw .notAdjustable
    } catch {
      throw .failed(error)
    }
  }
}
