/// How the talk screen draws a status on the display as it is now: what moves, how strong the phase's tint is, and
/// what the orb's meter does with a level. Views only draw it.
///
/// Motion runs only while a conversation is open on a lit display with motion allowed. Always On keeps the layout
/// and dims it: no tint, no glow, no meter. Reduce Motion keeps the orb's size still and shows the level as
/// brightness instead.
struct TalkLook: Equatable {
  let status: TalkStatus
  /// Always On: the wrist is down and the display dimmed.
  let isLuminanceReduced: Bool
  let reduceMotion: Bool

  /// The phase color's strength at the top of the background, fading to black by the orb. Weak enough that the
  /// title in the same color keeps its contrast (see `Palette`).
  static let backgroundTint = 0.2
  /// The meter disc's size at rest, as a share of the orb.
  static let restScale = 0.62
  /// The ring's glow at rest while a conversation is open on a lit display.
  static let restGlow = 0.3

  /// The orb's meter disc for one level.
  struct Meter: Equatable {
    /// The disc's size, as a share of the orb.
    let scale: Double
    /// The phase color's opacity at the disc's center, fading toward its edge. Low enough that the glyph on it keeps
    /// its contrast at the loudest level.
    let fill: Double
    /// How strongly the ring glows, 0...1.
    let glow: Double
  }

  /// Animations run: the symbol's motion, the meter's swell, the glow.
  var animates: Bool { status.isLive && !isLuminanceReduced && !reduceMotion }

  /// What the symbol does now: its phase's motion while animating, still otherwise.
  var symbolMotion: TalkStatus.SymbolMotion { animates ? status.symbolMotion : .still }

  /// The tint at the top of the background; none in Always On, where the screen stays black.
  var backgroundTint: Double { isLuminanceReduced ? 0 : Self.backgroundTint }

  /// The strength of the phase color on the ring, the glyph, and the controls: dimmed in Always On.
  var emphasis: Double { isLuminanceReduced ? 0.6 : 1 }

  /// Catch me up shows while no conversation is open; while one is, its place stays empty.
  var showsCatchUp: Bool { !status.isLive }

  /// The volume control shows while a conversation is open and the crown is turning the volume, or always while
  /// VoiceOver runs so it can be reached; never in Always On. Hidden, it keeps its place and the crown.
  func showsVolume(isTurning: Bool, isVoiceOverRunning: Bool) -> Bool {
    status.isLive && !isLuminanceReduced && (isTurning || isVoiceOverRunning)
  }

  /// The volume control fades in and out; with Reduce Motion it shows and hides at once.
  var fadesVolume: Bool { !reduceMotion }

  /// End shows its red fill; in Always On only its glyph is red.
  var fillsEnd: Bool { !isLuminanceReduced }

  /// How much white fills Mute: none while the microphone is open; solid while muted, and dim in Always On, so the
  /// toggle still reads as on.
  func muteFill(isMuted: Bool) -> Double {
    guard isMuted else { return 0 }
    return isLuminanceReduced ? 0.25 : 1
  }

  /// The meter disc for a level, 0...1 (clamped).
  func meter(_ level: Double) -> Meter {
    let level = min(max(level, 0), 1)
    if isLuminanceReduced || !status.isLive {
      return Meter(scale: Self.restScale, fill: 0.12, glow: 0)
    }
    if reduceMotion {
      return Meter(scale: Self.restScale, fill: 0.12 + 0.22 * level, glow: Self.restGlow)
    }
    return Meter(
      scale: Self.restScale + (1 - Self.restScale) * level, fill: 0.22 + 0.12 * level,
      glow: Self.restGlow + (1 - Self.restGlow) * level)
  }
}
