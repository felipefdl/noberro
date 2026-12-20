import Testing

@testable import Noberro

struct HostListTests {
  @Test func `normalizing trims, drops blanks, and removes duplicates in order`() {
    #expect(
      HostList.normalized([" studio.local ", "", "100.64.0.7", "Studio.local", "  "])
        == ["studio.local", "100.64.0.7"])
  }

  @Test func `names and addresses pass`() {
    for host in [
      "studio.local", "studio", "192.168.1.20", "100.64.0.7", "fe80::1", "[fd7a:115c:a1e0::1]", "my-mac.tail.ts.net",
    ] {
      #expect(HostList.isHost(host), "\(host)")
    }
  }

  @Test func `schemes, ports, paths, and spaces fail`() {
    for host in ["http://studio.local", "studio.local:8443", "studio.local/", "my mac", "-studio", "studio..local"] {
      #expect(!HostList.isHost(host), "\(host)")
    }
  }

  @Test func `an empty list or a bad address is a problem`() {
    #expect(HostList.problem(in: ["", " "]) == .empty)
    #expect(HostList.problem(in: ["studio.local", "http://studio.local"]) == .invalid("http://studio.local"))
    #expect(HostList.problem(in: ["studio.local", "100.64.0.7"]) == nil)
  }
}
