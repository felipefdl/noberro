import NoberroKit
import SwiftUI

/// The talk screen's background: `Wave` drawn as a mesh gradient over the system background. It moves only while a
/// conversation is open and the scene is active, and never under Reduce Motion.
struct WaveBackground: View {
  @Environment(AppModel.self) private var model
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.colorScheme) private var colorScheme
  @Environment(\.colorSchemeContrast) private var contrast
  @Environment(\.scenePhase) private var scenePhase
  @State private var change = Wave.Change(from: .resting, to: .resting, start: 0)

  var body: some View {
    let conversation = model.conversation
    let mood = Wave.mood(conversation.state, isMuted: conversation.isMuted)
    let isMoving = Wave.isMoving(mood, reduceMotion: reduceMotion)
    TimelineView(.animation(minimumInterval: 1.0 / 20, paused: !isMoving || scenePhase != .active)) { context in
      let frame = Wave.frame(
        mood: mood, change: change, levels: conversation.levels, time: context.date.timeIntervalSinceReferenceDate,
        isDark: colorScheme == .dark, increaseContrast: contrast == .increased, reduceMotion: reduceMotion)
      MeshGradient(
        width: 3, height: 3, points: frame.points,
        colors: frame.colors.map { Color(.sRGB, red: $0.red, green: $0.green, blue: $0.blue, opacity: $0.opacity) })
    }
    // Ticks stop at rest, so the way back to it is animated here.
    .animation(reduceMotion ? nil : .smooth(duration: Wave.fade), value: isMoving)
    .background(Color(.systemBackground))
    .onChange(of: mood) { old, new in
      change = Wave.Change(from: old, to: new, start: Date.now.timeIntervalSinceReferenceDate)
    }
    .ignoresSafeArea()
    .accessibilityHidden(true)
  }
}
