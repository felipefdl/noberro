import ContactProvider
import Foundation
import Testing

@testable import Noberro

struct CallerPhotoTests {
  @Test nonisolated func `a card update waits for consent and retries only a failed refresh on launch`() async throws {
    let suite = "CallerPhotoTests.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    var enabled = false
    var requests = 0
    func launch() async throws {
      try await CallerPhoto.refreshIfNeeded(defaults: defaults) {
        guard enabled else { return false }
        requests += 1
        if requests == 1 { throw ContactProviderError.cannotEnumerate }
        return true
      }
    }

    try await launch()
    enabled = true
    await #expect(throws: ContactProviderError.cannotEnumerate) { try await launch() }
    try await launch()
    try await launch()
    #expect(requests == 2)
  }

  @Test func `declining or canceling the system prompt does not raise another alert`() {
    #expect(CallerPhoto.Failure(ContactProviderError.deniedByUser, enabling: true, isEnabled: false) == nil)
    #expect(CallerPhoto.Failure(CancellationError(), enabling: true, isEnabled: false) == nil)
  }

  @Test func `a failed refresh after consent keeps the option on, unlike a failed enable`() {
    let error = ContactProviderError.cannotEnumerate
    #expect(CallerPhoto.Failure(error, enabling: true, isEnabled: true) == .refresh)
    #expect(CallerPhoto.Failure(error, enabling: true, isEnabled: false) == .change)
  }

  @Test func `a failed opt-out is not reported as a card refresh failure`() {
    let error = ContactProviderError.extensionInvalidateTimeout
    #expect(CallerPhoto.Failure(error, enabling: false, isEnabled: true) == .change)
  }
}
