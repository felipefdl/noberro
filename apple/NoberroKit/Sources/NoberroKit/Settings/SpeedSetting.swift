import Observation

/// Reads and saves a paired computer's speaking speed: `SpeedService`, or a fake in tests.
@MainActor
public protocol SpeedClient {
  func speed(of computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed
  func setSpeed(_ speed: Double, scope: SpeedScope, for computer: PairedLink.ID) async throws(SpeedError)
    -> SpeakingSpeed
}

extension SpeedService: SpeedClient {}

/// The selected computer's speaking speed as a Settings row shows it, for both apps: loading it when Settings opens
/// and when the selected computer changes, saving a pick, and why it is unavailable or a save failed. Each app
/// draws its own row from `row`, `choices`, `saving`, and `saveFailure`.
///
/// An answer for a computer that is no longer the one shown is dropped. A failure is shown in the row, never raised.
@MainActor
@Observable
public final class SpeedSetting {
  /// Where the speed is.
  public enum State: Equatable, Sendable {
    case loading
    /// The computer answered; it may still not be adjustable.
    case loaded(SpeakingSpeed)
    case unavailable(Unavailable)
  }

  /// Why the speed cannot be changed from this device.
  public enum Unavailable: Equatable, Sendable {
    case unreachable
    case noLocalNetwork
    case olderComputer
    case noAssistant
    case unavailable
    case notAdjustable
    case failed

    public init(_ error: SpeedError) {
      self =
        switch error {
        case .staleRoute: .failed
        case .noAssistant: .noAssistant
        case .unavailable: .unavailable
        case .olderComputer: .olderComputer
        case .notAdjustable: .notAdjustable
        case .failed(.unreachable), .failed(.untrustedComputer): .unreachable
        case .failed(.localNetworkDenied): .noLocalNetwork
        case .failed: .failed
        }
    }
  }

  /// What the row shows: the speed, or why there is none, and whether it offers the choices.
  public struct Row: Equatable, Sendable {
    public let detail: String
    public let canChoose: Bool

    public init(_ state: State) {
      switch state {
      case .loading:
        self.init(detail: "Loading", canChoose: false)
      case .loaded(let speed) where speed.adjustable:
        self.init(detail: SpeakingSpeed.label(speed.speed), canChoose: true)
      case .loaded:
        self.init(detail: Row.text(.notAdjustable), canChoose: false)
      case .unavailable(let reason):
        self.init(detail: Row.text(reason), canChoose: false)
      }
    }

    private init(detail: String, canChoose: Bool) {
      self.detail = detail
      self.canChoose = canChoose
    }

    public static func text(_ reason: Unavailable) -> String {
      switch reason {
      case .unreachable: "Can't reach the computer"
      case .noLocalNetwork: "No local network access"
      case .noAssistant: "No assistant"
      case .unavailable: "Assistant unavailable"
      case .olderComputer: "Update Noberro on the computer"
      case .notAdjustable: "Its voice has one speed"
      case .failed: "Not available right now"
      }
    }
  }

  /// What the setting is, under the row in both apps.
  public static let footer = "Set on the computer, for every device."

  public private(set) var state = State.loading
  /// The speed being saved, while the computer has not answered.
  public private(set) var saving: Double?
  /// Why the last save failed; the speed shown stays as the computer has it.
  public private(set) var saveFailure: String?

  @ObservationIgnored private let client: any SpeedClient
  /// The computer shown; answers for another are dropped.
  @ObservationIgnored private var computer: PairedLink?
  @ObservationIgnored private var revision = 0

  public init(client: any SpeedClient) {
    self.client = client
  }

  public var row: Row { Row(state) }

  /// The speed in effect, when the computer answered.
  public var current: SpeakingSpeed? {
    if case .loaded(let speed) = state { speed } else { nil }
  }

  /// The speeds to offer, empty until the computer answers.
  public var choices: [Double] { current?.choices ?? [] }

  /// The one of `choices` that is the speed in effect.
  public var currentChoice: Double? {
    choices.first(where: isCurrent)
  }

  public func isCurrent(_ value: Double) -> Bool {
    current.map { SpeakingSpeed.same($0.speed, value) } ?? false
  }

  /// Reads `computer`'s speed: when Settings opens, and again when the selected computer changes.
  public func load(_ computer: PairedLink?) async {
    revision += 1
    let request = revision
    self.computer = computer
    state = .loading
    saveFailure = nil
    guard let computer else { return }
    let read: State
    do throws(SpeedError) {
      read = .loaded(try await client.speed(of: computer.id))
    } catch {
      read = .unavailable(Unavailable(error))
    }
    guard !Task.isCancelled, request == revision else { return }
    state = read
  }

  /// Saves a speed to the computer shown. True once the computer has it; otherwise `saveFailure` says why and the
  /// speed shown stays as the computer has it.
  @discardableResult
  public func save(_ value: Double) async -> Bool {
    guard let computer, let current, current.adjustable, saving == nil else { return false }
    let request = revision
    saving = value
    saveFailure = nil
    defer { saving = nil }
    do throws(SpeedError) {
      let saved = try await client.setSpeed(value, scope: current.scope, for: computer.id)
      guard request == revision else { return false }
      state = .loaded(saved)
      return true
    } catch {
      guard request == revision else { return false }
      if error == .staleRoute {
        await load(computer)
        guard revision == request + 1, !Task.isCancelled else { return false }
      }
      saveFailure = Self.saveFailure(error, computer: computer.computerName)
      if error == .notAdjustable || error == .noAssistant || error == .unavailable {
        state = .unavailable(Unavailable(error))
      }
      return false
    }
  }

  /// Why a save failed, naming the computer.
  public static func saveFailure(_ error: SpeedError, computer: String) -> String {
    switch error {
    case .staleRoute, .noAssistant, .unavailable: error.localizedDescription
    case .olderComputer: "Noberro on \(computer) is older. Update it to change the speed here."
    case .notAdjustable: "\(computer)'s voice can't change its speed."
    case .failed(.unreachable), .failed(.untrustedComputer): "Can't reach \(computer). The speed didn't change."
    case .failed(.localNetworkDenied):
      "Noberro isn't allowed on the local network, so it can't reach \(computer)."
    case .failed(let error): "\(computer) didn't save the speed. \(error.localizedDescription)"
    }
  }
}
