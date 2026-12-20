import NoberroKit
import Testing

@testable import Noberro

struct AudioRouteLabelTests {
  @Test func `the iPhone's own outputs read as Speaker and iPhone`() {
    #expect(AudioRouteLabel(.speaker) == AudioRouteLabel(symbol: "speaker.wave.2.fill", name: "Speaker"))
    #expect(AudioRouteLabel(.receiver) == AudioRouteLabel(symbol: "iphone", name: "iPhone"))
  }

  @Test func `a device reads by its own name with a symbol for its kind`() {
    func label(_ kind: AudioRoute) -> AudioRouteLabel {
      AudioRouteLabel(AudioOutput(id: "port-1", kind: kind, name: "Jordan's Device"))
    }
    #expect(label(.bluetoothHFP) == AudioRouteLabel(symbol: "airpods", name: "Jordan's Device"))
    #expect(label(.bluetoothA2DP).symbol == "airpods")
    #expect(label(.wired).symbol == "headphones")
    #expect(label(.carPlay).symbol == "car.fill")
    #expect(label(.other).symbol == "speaker.wave.2")
  }

  @Test func `before the audio starts it names no output`() {
    #expect(AudioRouteLabel(nil) == AudioRouteLabel(symbol: "speaker.wave.2", name: ""))
  }
}
