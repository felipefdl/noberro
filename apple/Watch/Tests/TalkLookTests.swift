import NoberroKit
import Testing

@testable import NoberroWatch

struct TalkLookTests {
  private let live = TalkStatus(.active(.listening))

  private func look(
    _ status: TalkStatus, isLuminanceReduced: Bool = false, reduceMotion: Bool = false
  ) -> TalkLook {
    TalkLook(status: status, isLuminanceReduced: isLuminanceReduced, reduceMotion: reduceMotion)
  }

  @Test func `a symbol moves only in phases without a meter`() {
    #expect(TalkStatus(.connecting).symbolMotion == .progress)
    #expect(TalkStatus(.reconnecting).symbolMotion == .rotate)
    #expect(TalkStatus(.active(.thinking)).symbolMotion == .breathe)
    #expect(TalkStatus(.active(.listening)).symbolMotion == .still)
    #expect(TalkStatus(.active(.speaking)).symbolMotion == .still)
    #expect(TalkStatus(.idle).symbolMotion == .still)
  }

  @Test func `nothing moves while ready, in Always On, or with Reduce Motion`() {
    let thinking = TalkStatus(.active(.thinking))
    #expect(look(thinking).animates)
    #expect(look(thinking).symbolMotion == .breathe)
    for still in [
      look(TalkStatus(.idle)), look(thinking, isLuminanceReduced: true), look(thinking, reduceMotion: true),
    ] {
      #expect(!still.animates)
      #expect(still.symbolMotion == .still)
    }
  }

  @Test func `the meter swells with the level and stays inside the ring`() {
    let look = look(live)
    #expect(look.meter(0).scale == TalkLook.restScale)
    #expect(look.meter(1).scale == 1)
    #expect(look.meter(0.5).scale > look.meter(0.2).scale)
    #expect(look.meter(2) == look.meter(1))
    #expect(look.meter(-1) == look.meter(0))
    #expect(look.meter(1).glow > look.meter(0).glow)
  }

  @Test func `with Reduce Motion the level shows as brightness, not size`() {
    let look = look(live, reduceMotion: true)
    #expect(look.meter(0).scale == look.meter(1).scale)
    #expect(look.meter(1).fill > look.meter(0).fill)
    #expect(look.meter(1).glow == look.meter(0).glow)
  }

  @Test func `muting fills Mute solid while the display is lit`() {
    let look = look(live)
    #expect(look.muteFill(isMuted: true) == 1)
    #expect(look.muteFill(isMuted: false) == 0)
    #expect(look.fillsEnd)
  }

  @Test func `in Always On the screen stays black, dim, and still`() {
    let look = look(live, isLuminanceReduced: true)
    #expect(look.backgroundTint == 0)
    #expect(look.emphasis < 1)
    #expect(!look.fillsEnd)
    #expect(look.muteFill(isMuted: false) == 0)
    #expect(look.muteFill(isMuted: true) > 0 && look.muteFill(isMuted: true) < 1)
    #expect(look.meter(1) == look.meter(0))
    #expect(look.meter(1).glow == 0)
  }

  @Test func `the catch-up button shows only while no conversation is open`() {
    #expect(look(TalkStatus(.idle)).showsCatchUp)
    #expect(look(TalkStatus(.ended(ConversationEnd(reason: .gone)))).showsCatchUp)
    #expect(!look(TalkStatus(.connecting)).showsCatchUp)
    #expect(!look(live).showsCatchUp)
  }

  @Test func `the volume control shows while the crown turns, or under VoiceOver, never in Always On`() {
    let open = look(live)
    #expect(!open.showsVolume(isTurning: false, isVoiceOverRunning: false))
    #expect(open.showsVolume(isTurning: true, isVoiceOverRunning: false))
    #expect(open.showsVolume(isTurning: false, isVoiceOverRunning: true))
    #expect(!look(live, isLuminanceReduced: true).showsVolume(isTurning: true, isVoiceOverRunning: true))
    #expect(!look(TalkStatus(.idle)).showsVolume(isTurning: true, isVoiceOverRunning: true))
    #expect(open.fadesVolume)
    #expect(!look(live, reduceMotion: true).fadesVolume)
  }

  @Test(arguments: TalkStatus.Tone.allCases)
  func `each tone stays above 7 to 1 on black and under its own tint`(tone: TalkStatus.Tone) {
    let color = Palette.rgb(tone)
    #expect(color.contrast(with: .black) > 7)
    #expect(color.contrast(with: color.overBlack(TalkLook.backgroundTint)) > 7)
  }

  @Test(arguments: [TalkStatus.Tone.waiting, .listening, .thinking, .speaking])
  func `the glyph stays above 4.5 to 1 on the fullest disc`(tone: TalkStatus.Tone) {
    let color = Palette.rgb(tone)
    for drawn in [look(live), look(live, reduceMotion: true)] {
      #expect(color.contrast(with: color.overBlack(drawn.meter(1).fill)) > 4.5)
    }
  }
}
