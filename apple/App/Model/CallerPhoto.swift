import ContactProvider
import Foundation

/// The provider belongs to this iPhone. Its setting can also change in the Settings app.
enum CallerPhoto {
  private nonisolated static let requestedGenerationKey = "NoberroCallerCardRequestedGeneration"

  static var isEnabled: Bool {
    (try? ContactProviderManager().isEnabled) ?? false
  }

  /// Ask for the new card once per update, without waiting for the next scheduled Contacts sync.
  nonisolated static func refreshIfNeeded(
    defaults: UserDefaults = .standard, requestIfEnabled: () async throws -> Bool = requestCardRefresh
  ) async throws {
    guard defaults.data(forKey: requestedGenerationKey) != CallerIdentity.generation else { return }
    if try await requestIfEnabled() {
      defaults.set(CallerIdentity.generation, forKey: requestedGenerationKey)
    }
  }

  private nonisolated static func requestCardRefresh() async throws -> Bool {
    let manager = try ContactProviderManager()
    guard manager.isEnabled else { return false }
    try await manager.signalEnumerator()
    return true
  }

  nonisolated static func setEnabled(_ enabled: Bool) async throws {
    let manager = try ContactProviderManager()
    if enabled {
      try await manager.enable()
      try await manager.signalEnumerator()
      UserDefaults.standard.set(CallerIdentity.generation, forKey: requestedGenerationKey)
    } else {
      try await manager.disable()
      UserDefaults.standard.removeObject(forKey: requestedGenerationKey)
    }
  }

  enum Failure {
    case unavailable
    case change
    case refresh

    init?(_ error: any Error, enabling: Bool, isEnabled: Bool) {
      switch error {
      case is CancellationError, ContactProviderError.deniedByUser:
        // Dismissing the consent prompt leaves the row off. Don't present a second prompt.
        return nil
      case ContactProviderError.featureNotAvailable, ContactProviderError.extensionNotFound:
        self = .unavailable
      default:
        // Enabling can succeed even if the subsequent request to refresh the card fails.
        self = enabling && isEnabled ? .refresh : .change
      }
    }

    var message: LocalizedStringResource {
      switch self {
      case .unavailable: "Noberro's card isn't available on this iPhone. You can still make calls."
      case .change:
        "Couldn't change the call logo here. In iPhone Settings, go to Apps > Contacts > Providers to change it."
      case .refresh: "The setting is on, but the card couldn't refresh. Turn it off and back on to try again."
      }
    }
  }
}
