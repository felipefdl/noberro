import Foundation
import Observation

@MainActor
public protocol AssistantClient {
  func assistant(on id: PairedLink.ID) async throws -> AssistantRoute
  func profiles(on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles?
  func selectProfile(_ profile: String, on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles
}

extension PairingService: AssistantClient {}

/// One selected computer's assistants. A new read supersedes earlier reads, never a write.
@MainActor
@Observable
public final class AssistantSelection {
  @ObservationIgnored private let client: any AssistantClient
  @ObservationIgnored private var request = UUID()
  private var list: AssistantProfiles?
  public private(set) var route: AssistantRoute?
  public private(set) var saving = false
  public private(set) var failure: String?

  public init(client: any AssistantClient) {
    self.client = client
  }

  public func picker(live: Bool, liveRoute: AssistantRoute?, disabled: Bool = false) -> AssistantPicker {
    AssistantPicker(
      list: list, route: live ? liveRoute ?? route : route, live: live, saving: saving || disabled, failure: failure)
  }

  public func reset() {
    request = UUID()
    list = nil
    route = nil
    saving = false
    failure = nil
  }

  /// A stream can announce a new route without a local choice.
  public func receive(_ route: AssistantRoute?) {
    guard !saving else { return }
    request = UUID()
    self.route = route
  }

  public func load(on computer: PairedLink.ID) async {
    guard !Task.isCancelled, !saving else { return }
    let read = UUID()
    request = read
    await reload(on: computer, request: read)
  }

  private func reload(on computer: PairedLink.ID, request: UUID) async {
    let profiles: AssistantProfiles?
    do {
      profiles = try await client.profiles(on: computer)
      if request == self.request, !Task.isCancelled, list == nil { failure = nil }
    } catch {
      guard request == self.request, !Task.isCancelled else { return }
      if list == nil { failure = error.localizedDescription }
      profiles = list
    }
    guard request == self.request, !Task.isCancelled else { return }
    let current = try? await client.assistant(on: computer)
    guard request == self.request, !Task.isCancelled else { return }
    list = profiles
    if let current {
      route = current
    } else if let profiles, profiles.active != route?.profile?.id {
      route = nil
    }
  }

  /// Returns true only after a confirmed write to the still-selected computer.
  @discardableResult
  public func choose(_ profile: String, on computer: PairedLink.ID) async -> Bool {
    guard !saving else { return false }
    let write = UUID()
    request = write
    saving = true
    failure = nil
    defer { if request == write { saving = false } }
    do {
      let confirmed = try await client.selectProfile(profile, on: computer)
      guard request == write else { return false }
      list = confirmed
      // Don't show the previous assistant's name or buttons while waiting for the new route.
      route = nil
      let current = try? await client.assistant(on: computer)
      guard request == write else { return false }
      route = current
      return true
    } catch {
      guard request == write else { return false }
      failure = error.localizedDescription
      if case .routeConflict("unknown_profile", _) = error { await reload(on: computer, request: write) }
      return false
    }
  }
}
