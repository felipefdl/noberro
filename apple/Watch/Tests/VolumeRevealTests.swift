import Testing

@testable import NoberroWatch

struct VolumeRevealTests {
  private let start = ContinuousClock.now

  @Test func `the control is hidden until the volume changes`() {
    let reveal = VolumeReveal<ContinuousClock.Instant>()
    #expect(!reveal.isShown(at: start))
    #expect(reveal.hidesAt == nil)
  }

  @Test func `it shows for two seconds after a change`() {
    var reveal = VolumeReveal<ContinuousClock.Instant>()
    reveal.volumeChanged(at: start)
    #expect(reveal.isShown(at: start))
    #expect(reveal.isShown(at: start + .milliseconds(1_999)))
    #expect(!reveal.isShown(at: start + .seconds(2)))
    #expect(reveal.hidesAt == start + .seconds(2))
  }

  @Test func `each turn of the crown keeps it two seconds longer`() {
    var reveal = VolumeReveal<ContinuousClock.Instant>()
    reveal.volumeChanged(at: start)
    reveal.volumeChanged(at: start + .milliseconds(1_500))
    #expect(reveal.isShown(at: start + .seconds(3)))
    #expect(!reveal.isShown(at: start + .milliseconds(3_500)))
  }
}
