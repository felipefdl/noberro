import Foundation
import NoberroKit
import Testing

@testable import Noberro

struct AgentAlertSettingTests {
  private let studio = PairedLink(
    id: "studio", computerName: "Studio", hosts: ["studio.local"], port: 3440, deviceID: "first")
  private let office = PairedLink(
    id: "office", computerName: "Office", hosts: ["office.local"], port: 3440, deviceID: "second")

  @Test func `an unsupported host cannot prompt or register this phone`() async {
    let host = Host(available: false)
    let setting = host.setting(studio)
    await setting.load()
    #expect(!setting.canChange)
    await setting.change(to: true)
    #expect(host.prompts == 0 && host.registrations == 0 && host.writes.isEmpty)
  }

  @Test func `denied permission does not register or save an opt-in`() async {
    let host = Host()
    host.allowed = false
    let setting = host.setting(studio)
    await setting.load()
    #expect(host.prompts == 0 && setting.canChange)
    await setting.change(to: true)
    #expect(host.prompts == 1 && host.registrations == 0)
    #expect(!setting.enabled && !host.remembered && host.writes.isEmpty)
  }

  @Test func `a callback reaches only the pairing that requested it even if another reports enabled`() async {
    let host = Host()
    let other = Host(enabled: true)
    let first = host.setting(studio)
    let second = other.setting(office)
    await first.load()
    await first.change(to: true)
    await second.load()
    let token = Data([1, 2])
    await first.received(token)
    await second.received(token)
    #expect(host.registrations == 1 && host.remembered)
    #expect(host.writes == [Write(computer: studio, token: token)])
    #expect(other.writes.isEmpty)
    await first.change(to: false)
    await first.received(Data([3, 4]))
    #expect(!host.remembered && !first.enabled)
    #expect(host.writes.last == Write(computer: studio, token: nil))
  }

  @Test func `canceling while Apple registers ignores the late token`() async {
    let host = Host()
    let setting = host.setting(studio)
    await setting.load()
    await setting.change(to: true)
    await setting.change(to: false)
    await setting.received(Data([1]))
    #expect(!setting.enabled && !host.remembered && host.writes.isEmpty)
  }

  @Test func `a lost unsubscribe response does not register again on the next token refresh`() async {
    let host = Host(enabled: true)
    let setting = host.setting(studio, optedIn: true)
    await setting.load()
    host.failWrites = true
    await setting.change(to: false)
    host.failWrites = false
    await setting.received(Data([1]))
    #expect(!setting.optedIn && setting.canChange)
    #expect(host.writes == [Write(computer: studio, token: nil)])
  }

  @Test func `an opted-in phone replaces an expired token without a prompt and unregisters without permission`() async {
    let host = Host()
    let setting = host.setting(studio, optedIn: true)
    let replacement = Data([8, 9])
    await setting.received(replacement)
    host.allowed = false
    await setting.received(Data([10]))
    await setting.unregister()
    #expect(host.prompts == 0 && !host.remembered)
    #expect(host.writes == [Write(computer: studio, token: replacement), Write(computer: studio, token: nil)])
  }

  @Test func `a notification tap cannot redirect a live conversation or select a stale pairing`() {
    let links = ComputerList(links: [studio, office], selectedID: studio.id)
    #expect(PhoneNotifications.destination(for: "second", in: links, live: nil) == office)
    #expect(PhoneNotifications.destination(for: "first", in: links, live: studio.id) == studio)
    #expect(PhoneNotifications.destination(for: "second", in: links, live: studio.id) == nil)
    #expect(PhoneNotifications.destination(for: "removed", in: links, live: nil) == nil)
  }

  private struct Write: Equatable {
    let computer: PairedLink
    let token: Data?
  }

  private final class Host: AgentAlertClient {
    var allowed = true
    var failWrites = false
    var remembered = false
    var registrations = 0
    var prompts = 0
    var writes: [Write] = []
    var state: NotificationStatus

    init(available: Bool = true, enabled: Bool = false) {
      state = NotificationStatus(available: available, enabled: enabled)
    }

    func setting(_ computer: PairedLink, optedIn: Bool = false) -> AgentAlertSetting {
      AgentAlertSetting(
        computer: computer, client: self, optedIn: optedIn, remember: { self.remembered = $0 },
        authorize: { prompt in
          if prompt { self.prompts += 1 }
          return self.allowed
        }, register: { self.registrations += 1 })
    }

    func status(for computer: PairedLink) async throws(PairingError) -> NotificationStatus { state }

    func setToken(_ token: Data?, for computer: PairedLink) async throws(PairingError) -> NotificationStatus {
      writes.append(Write(computer: computer, token: token))
      if failWrites { throw .unreachable("No response") }
      state = NotificationStatus(available: state.available, enabled: token != nil)
      return state
    }
  }
}
