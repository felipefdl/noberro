#if !os(watchOS)
  import Network
  import Synchronization

  #if os(iOS)
    import Tailcat
    import UIKit

    /// Active Tailcat routes own the monitor. The weak slot only coordinates simultaneous opens.
    final class TailcatPathMonitor: Sendable {
      private struct Shared {
        weak var monitor: TailcatPathMonitor?
      }

      private static let shared = Mutex(Shared())
      private let monitor = NWPathMonitor(prohibitedInterfaceTypes: [.loopback])
      private let updates: Task<Void, Never>
      private let foreground: NotificationCenter.ObservationToken

      static func acquire() -> TailcatPathMonitor {
        shared.withLock { slot in
          if let monitor = slot.monitor { return monitor }
          let monitor = TailcatPathMonitor()
          slot.monitor = monitor
          return monitor
        }
      }

      private init() {
        foreground = NotificationCenter.default.addObserver(of: UIApplication.self, for: .willEnterForeground) { _ in
          Self.networkChanged()
        }
        updates = Task { [monitor] in
          var changes = TailcatPathChanges()
          var previous: NWPath?
          for await path in monitor {
            guard !Task.isCancelled else { return }
            // A VPN can change the path without changing the active interface or its gateway.
            if let previous, previous != path { TailcatPathChanges.generation.withLock { $0 += 1 } }
            previous = path
            let active = path.availableInterfaces.first { path.usesInterfaceType($0.type) }
            if changes.update(status: path.status, interface: active?.type, gateways: path.gateways) {
              TailcatClient.networkChanged()
            }
          }
        }
      }

      private static func networkChanged() {
        TailcatPathChanges.generation.withLock { $0 += 1 }
        TailcatClient.networkChanged()
      }

      deinit {
        NotificationCenter.default.removeObserver(foreground)
        updates.cancel()
        monitor.cancel()
      }
    }
  #endif

  struct TailcatPathChanges {
    static let generation = Mutex(0)

    private enum Route: Equatable {
      case offline
      case connected(NWInterface.InterfaceType?, [NWEndpoint])
    }

    private var previous: Route?

    mutating func update(status: NWPath.Status, interface: NWInterface.InterfaceType?, gateways: [NWEndpoint]) -> Bool {
      guard interface != .loopback else { return false }
      let route: Route = status == .satisfied ? .connected(interface, gateways) : .offline
      defer { previous = route }
      return previous != nil && previous != route
    }
  }
#endif
