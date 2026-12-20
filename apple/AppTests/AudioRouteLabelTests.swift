import NoberroKit
import Testing

@testable import Noberro

struct AudioRouteLabelTests {
  @Test func `each route has its own symbol and name`() {
    #expect(AudioRouteLabel(.speaker) == AudioRouteLabel(symbol: "speaker.wave.2.fill", name: "Speaker"))
    #expect(AudioRouteLabel(.receiver) == AudioRouteLabel(symbol: "iphone", name: "iPhone"))
    #expect(AudioRouteLabel(.wired) == AudioRouteLabel(symbol: "headphones", name: "Headphones"))
    #expect(AudioRouteLabel(.carPlay) == AudioRouteLabel(symbol: "car.fill", name: "CarPlay"))
    #expect(AudioRouteLabel(.other) == AudioRouteLabel(symbol: "speaker.wave.2", name: "Other"))
  }

  @Test func `both bluetooth kinds read as bluetooth`() {
    #expect(AudioRouteLabel(.bluetoothHFP) == AudioRouteLabel(symbol: "airpods", name: "Bluetooth"))
    #expect(AudioRouteLabel(.bluetoothA2DP) == AudioRouteLabel(.bluetoothHFP))
  }

  @Test func `before the audio starts it names no route`() {
    #expect(AudioRouteLabel(nil).name.isEmpty)
  }
}
