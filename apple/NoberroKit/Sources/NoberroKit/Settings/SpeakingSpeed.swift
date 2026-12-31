import Foundation

/// Both ids are echoed on a write so the computer can reject a stale choice.
public struct SpeedScope: Equatable, Sendable {
  public let profile: String
  public let provider: String

  public init(profile: String, provider: String) {
    self.profile = profile
    self.provider = provider
  }
}

/// A paired computer's speaking speed, as `GET /v1/speed` answers it: the computer's own setting for the voice
/// provider in use, the same for every device.
public struct SpeakingSpeed: Equatable, Sendable {
  public let scope: SpeedScope
  /// The multiplier in effect.
  public let speed: Double
  /// The speeds to offer, ascending.
  public let presets: [Double]
  /// False when the voice provider in use cannot change its speed.
  public let adjustable: Bool

  public init(scope: SpeedScope, speed: Double, presets: [Double], adjustable: Bool) {
    self.scope = scope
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
      let profile = object["profile"] as? String, let provider = object["provider"] as? String,
      let speed = (object["speed"] as? NSNumber)?.doubleValue, speed > 0,
      let presets = (object["presets"] as? [NSNumber])?.map(\.doubleValue),
      let adjustable = object["adjustable"] as? Bool
    else { throw .failed(.invalidResponse) }
    return SpeakingSpeed(
      scope: SpeedScope(profile: profile, provider: provider), speed: speed, presets: presets.sorted(),
      adjustable: adjustable)
  }
}

/// Why the speaking speed could not be read or saved.
public enum SpeedError: Error, Equatable, LocalizedError {
  /// Noberro on the computer is older and has no speaking speed to offer (`404`).
  case olderComputer
  case staleRoute
  case noAssistant
  case unavailable
  /// The voice provider in use cannot change its speed (`409`).
  case notAdjustable
  /// The request failed as other requests to the computer do: not paired, unreachable, local network access off,
  /// or an error the computer answered with.
  case failed(PairingError)

  public var errorDescription: String? {
    switch self {
    case .staleRoute: "The assistant or voice provider changed. Choose a speed again."
    case .noAssistant: "No assistant"
    case .unavailable: "Assistant unavailable"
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
  public func setSpeed(_ speed: Double, scope: SpeedScope, for computer: PairedLink.ID) async throws(SpeedError)
    -> SpeakingSpeed
  {
    let body = try? JSONSerialization.data(withJSONObject: [
      "profile": scope.profile, "provider": scope.provider, "speed": speed,
    ])
    guard let body else { throw .failed(.invalidResponse) }
    return try SpeakingSpeed.decode(try await send("PUT", body: body, to: computer))
  }

  private func send(_ method: String, body: Data?, to computer: PairedLink.ID) async throws(SpeedError) -> Data {
    do throws(PairingError) {
      guard let pairing = try store.pairing(computer) else { throw .notPaired }
      return try await pairing.send(
        method: method, path: "/v1/speed", body: body, store: store,
        requester: requester, localNetwork: localNetwork)
    } catch .rejected(status: 404, message: _) {
      throw .olderComputer
    } catch .routeConflict("stale_route", _) {
      throw .staleRoute
    } catch .routeConflict("no_assistant", _) {
      throw .noAssistant
    } catch .routeConflict("unavailable", _) {
      throw .unavailable
    } catch .rejected(status: 409, message: _) {
      throw .notAdjustable
    } catch {
      throw .failed(error)
    }
  }
}
