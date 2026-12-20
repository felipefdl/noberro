import Darwin
import Foundation
import Synchronization

/// A TCP relay on 127.0.0.1 that carries both directions through one shared budget of bytes a second, as a watch's
/// Bluetooth link to its phone does. It relays TLS untouched, so the device still verifies the listener.
final class ThrottledLink: Sendable {
  let port: UInt16
  private let listener: Int32
  private let bucket: TokenBucket
  private let sockets = Mutex<[Int32]>([])
  private let counters = Mutex<(up: Int, down: Int)>((0, 0))

  /// - Parameters:
  ///   - target: The port on 127.0.0.1 to relay to.
  ///   - bitsPerSecond: The budget both directions share.
  init(target: UInt16, bitsPerSecond: Double) throws {
    bucket = TokenBucket(bytesPerSecond: bitsPerSecond / 8, burst: 512)
    let listener = socket(AF_INET, SOCK_STREAM, 0)
    guard listener >= 0 else { throw POSIXError(.EIO) }
    var address = Self.loopback(port: 0)
    let bound = withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        bind(listener, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
      }
    }
    guard bound == 0, Darwin.listen(listener, 8) == 0 else { throw POSIXError(.EADDRINUSE) }
    var length = socklen_t(MemoryLayout<sockaddr_in>.size)
    _ = withUnsafeMutablePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(listener, $0, &length) }
    }
    self.listener = listener
    port = UInt16(bigEndian: address.sin_port)
    let thread = Thread { [self] in accept(target: target) }
    thread.start()
  }

  /// Bytes carried from the device and to it.
  var carried: (up: Int, down: Int) { counters.withLock { $0 } }

  func stop() {
    shutdown(listener, SHUT_RDWR)
    close(listener)
    for socket in sockets.withLock({ $0 }) { shutdown(socket, SHUT_RDWR) }
  }

  private func accept(target: UInt16) {
    while true {
      let client = Darwin.accept(listener, nil, nil)
      guard client >= 0 else { return }
      let server = socket(AF_INET, SOCK_STREAM, 0)
      var address = Self.loopback(port: target)
      let connected = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          connect(server, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
        }
      }
      guard connected == 0 else {
        close(client)
        close(server)
        continue
      }
      for socket in [client, server] {
        var enabled: Int32 = 1
        setsockopt(socket, IPPROTO_TCP, TCP_NODELAY, &enabled, socklen_t(MemoryLayout<Int32>.size))
      }
      sockets.withLock { $0 += [client, server] }
      Thread { [self] in pump(from: client, to: server, upward: true) }.start()
      Thread { [self] in pump(from: server, to: client, upward: false) }.start()
    }
  }

  private func pump(from source: Int32, to destination: Int32, upward: Bool) {
    var buffer = [UInt8](repeating: 0, count: 512)
    while true {
      let count = recv(source, &buffer, buffer.count, 0)
      guard count > 0 else { break }
      bucket.take(count)
      var offset = 0
      while offset < count {
        let sent = buffer.withUnsafeBytes { raw in
          raw.baseAddress.map { send(destination, $0 + offset, count - offset, 0) } ?? -1
        }
        guard sent > 0 else { return }
        offset += sent
      }
      counters.withLock {
        if upward { $0.up += count } else { $0.down += count }
      }
    }
    shutdown(destination, SHUT_WR)
  }

  private static func loopback(port: UInt16) -> sockaddr_in {
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_port = port.bigEndian
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    return address
  }
}

/// Bytes a second with a small burst, shared by whoever takes from it; takers block until their bytes are due.
final class TokenBucket: Sendable {
  private let rate: Double
  private let burst: Double
  private let state: Mutex<(available: Double, last: ContinuousClock.Instant)>

  init(bytesPerSecond: Double, burst: Double) {
    rate = bytesPerSecond
    self.burst = burst
    state = Mutex((burst, ContinuousClock.now))
  }

  func take(_ bytes: Int) {
    let wait = state.withLock { state -> Double in
      let now = ContinuousClock.now
      let elapsed = state.last.duration(to: now)
      state.last = now
      let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
      state.available = min(burst, state.available + seconds * rate) - Double(bytes)
      return state.available < 0 ? -state.available / rate : 0
    }
    if wait > 0 { Thread.sleep(forTimeInterval: wait) }
  }
}
