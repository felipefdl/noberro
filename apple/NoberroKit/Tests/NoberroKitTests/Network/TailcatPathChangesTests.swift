#if !os(watchOS)
  import Network
  import Testing

  @testable import NoberroKit

  struct TailcatPathChangesTests {
    @Test func `a handoff signals once despite duplicate and loopback updates`() {
      var changes = TailcatPathChanges()
      let interfaces: [NWInterface.InterfaceType] = [.wifi, .wifi, .loopback, .wifi, .cellular, .cellular, .wifi]
      let signals = interfaces.filter { changes.update(status: .satisfied, interface: $0, gateways: []) }
      #expect(signals == [.cellular, .wifi])
    }

    @Test func `losing and recovering the same connection both signal recovery`() {
      var changes = TailcatPathChanges()
      let statuses: [NWPath.Status] = [.satisfied, .unsatisfied, .requiresConnection, .unsatisfied, .satisfied]
      let signals = statuses.filter {
        changes.update(status: $0, interface: $0 == .satisfied ? .wifi : nil, gateways: [])
      }
      #expect(signals == [.unsatisfied, .satisfied])
    }
  }
#endif
