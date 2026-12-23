import Foundation
import NoberroKit
import Observation

protocol AgentAlertClient {
  func status(for computer: PairedLink) async throws(PairingError) -> NotificationStatus
  func setToken(_ token: Data?, for computer: PairedLink) async throws(PairingError) -> NotificationStatus
}

extension NotificationService: AgentAlertClient {}

/// One setting per pairing. An APNs callback can arrive after a computer switch, or after the switch was turned off.
@Observable
final class AgentAlertSetting {
  let computer: PairedLink
  private let client: any AgentAlertClient
  private let authorize: (_ prompt: Bool) async throws -> Bool
  private let register: () -> Void
  private let remember: (Bool) -> Void
  private(set) var optedIn: Bool
  private(set) var saving = false
  private var waitingForToken = false
  private var status: NotificationStatus?
  private var problem: LocalizedStringResource?
  @ObservationIgnored private var readID = UUID()
  @ObservationIgnored private var newerToken: Data?

  init(
    computer: PairedLink, client: any AgentAlertClient, optedIn: Bool, remember: @escaping (Bool) -> Void,
    authorize: @escaping (_ prompt: Bool) async throws -> Bool, register: @escaping () -> Void
  ) {
    self.computer = computer
    self.client = client
    self.optedIn = optedIn
    self.remember = remember
    self.authorize = authorize
    self.register = register
  }

  var enabled: Bool { waitingForToken || optedIn || status?.enabled == true }
  var canChange: Bool { !saving && (enabled || status?.available == true) }

  var detail: LocalizedStringResource {
    if let problem { return problem }
    if waitingForToken { return "Waiting for Apple to register this iPhone. Turn off to cancel." }
    guard let status else { return "Checking the computer for notification support." }
    guard status.available else { return "Set up push notifications on the computer to receive alerts." }
    return "This computer sends agent updates to this iPhone through Apple."
  }

  func load() async {
    guard !saving, !waitingForToken else { return }
    let id = UUID()
    readID = id
    problem = nil
    status = nil
    do {
      let result = try await client.status(for: computer)
      let allowed = optedIn ? try await authorize(false) : true
      guard id == readID, !Task.isCancelled else { return }
      status = result
      if !allowed { problem = Self.denied }
    } catch {
      guard id == readID, !Task.isCancelled else { return }
      if case PairingError.rejected(status: 404, message: _) = error {
        problem = "Update Noberro on the computer to receive alerts."
      } else {
        problem = "Couldn't check notifications. Reopen Settings to try again."
      }
    }
  }

  func change(to value: Bool) async {
    guard canChange, value != enabled else { return }
    readID = UUID()
    problem = nil
    if !value {
      if waitingForToken {
        waitingForToken = false
        return
      }
      await save(nil)
      return
    }
    saving = true
    defer { saving = false }
    do {
      guard try await authorize(true) else {
        problem = Self.denied
        return
      }
      waitingForToken = true
      register()
    } catch {
      problem = Self.registrationFailure
    }
  }

  /// A computer reporting `enabled` isn't consent to send it a token. Only a local choice can grant that.
  func received(_ token: Data?) async {
    guard waitingForToken || optedIn else { return }
    guard !saving else {
      newerToken = token
      return
    }
    waitingForToken = false
    guard let token else {
      problem = Self.registrationFailure
      return
    }
    await save(token)
  }

  private func save(_ token: Data?) async {
    saving = true
    readID = UUID()
    // Even if the reply is lost, a later token refresh must not undo an explicit opt-out.
    if token == nil, optedIn {
      optedIn = false
      remember(false)
    }
    defer {
      newerToken = nil
      saving = false
    }
    var next = token
    repeat {
      newerToken = nil
      do {
        if next != nil {
          guard try await authorize(false) else {
            problem = Self.denied
            return
          }
          // Apple can invalidate an old token. An opted-in phone replaces it even if the host cleared it.
          if optedIn {
            status = try await client.status(for: computer)
            guard status?.available == true else { return }
          }
        }
        let result = try await client.setToken(next, for: computer)
        status = result
        guard result.enabled == (next != nil) else { throw PairingError.invalidResponse }
        if result.enabled, !optedIn {
          optedIn = true
          remember(true)
        }
        problem = nil
      } catch {
        problem = "Couldn't save notifications. Check the connection and try again."
      }
      next = newerToken
    } while next != nil && optedIn
  }

  func unregister() async {
    waitingForToken = false
    if optedIn || status?.enabled == true { await save(nil) }
  }

  private static let denied: LocalizedStringResource = "Allow notifications for Noberro in iPhone Settings."
  private static let registrationFailure: LocalizedStringResource = "Couldn't register with Apple. Try again later."
}
