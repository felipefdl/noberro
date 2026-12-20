import ActivityKit
import AppIntents
import NoberroKit
import SwiftUI
import WidgetKit

/// The conversation's Live Activity: Lock Screen, Dynamic Island, and the small family for a watch's Smart Stack
/// and CarPlay. Laid out like the system's call activity: the mark and the computer leading, the time, and round
/// Mute and End buttons trailing.
struct ConversationActivityWidget: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: ConversationActivityAttributes.self) { context in
      ActivityContentView(attributes: context.attributes, state: context.shownState)
        .activityBackgroundTint(nil)
        .activitySystemActionForegroundColor(Palette.ink)
    } dynamicIsland: { context in
      let state = context.shownState
      return DynamicIsland {
        DynamicIslandExpandedRegion(.leading) {
          HStack(spacing: 10) {
            ActivityMark(state: state)
              .frame(width: 30, height: 26)
            Text(context.attributes.computerName)
              .font(.headline)
              .lineLimit(1)
              .minimumScaleFactor(0.8)
          }
          .padding(.leading, 6)
          .frame(maxHeight: .infinity)
        }
        DynamicIslandExpandedRegion(.trailing) {
          ElapsedText(state: state)
            .font(.headline)
            .padding(.trailing, 6)
            .frame(maxHeight: .infinity)
        }
        DynamicIslandExpandedRegion(.bottom) {
          HStack(spacing: 12) {
            PhaseLabel(state: state)
              .font(.subheadline.weight(.medium))
              .foregroundStyle(.secondary)
              .frame(maxWidth: .infinity, alignment: .leading)
            ActivityButtons(state: state)
          }
          .padding(.horizontal, 6)
          .padding(.top, 4)
        }
      } compactLeading: {
        CompactMark(state: state)
      } compactTrailing: {
        CompactTime(state: state)
      } minimal: {
        CompactMark(state: state)
      }
      .keylineTint(Palette.pastureTop)
    }
    .supplementalActivityFamilies([.small, .medium])
  }
}

/// The Lock Screen and Smart Stack presentation, laid out for the activity family.
private struct ActivityContentView: View {
  let attributes: ConversationActivityAttributes
  let state: ConversationActivityAttributes.ContentState
  @Environment(\.activityFamily) private var family

  var body: some View {
    switch family {
    case .small:
      // The watch's Smart Stack and CarPlay's Dashboard. CarPlay turns buttons off, and the conversation is
      // run from its voice control there, so this shows status only.
      HStack(spacing: 8) {
        ActivityMark(state: state)
          .frame(width: 24, height: 20)
        VStack(alignment: .leading, spacing: 0) {
          PhaseLabel(state: state)
            .font(.caption.weight(.semibold))
          ElapsedText(state: state, alignment: .leading)
            .font(.caption2)
            .foregroundStyle(.secondary)
        }
        Spacer(minLength: 0)
      }
      .padding(8)
    default:
      // The system caps Dynamic Type in Live Activities short of the accessibility sizes, so one row holds; the
      // name and phase truncate before anything clips.
      HStack(spacing: 12) {
        ActivityMark(state: state)
          .frame(width: 34, height: 30)
        VStack(alignment: .leading, spacing: 1) {
          Text(attributes.computerName)
            .font(.headline)
            .lineLimit(1)
            .minimumScaleFactor(0.8)
          PhaseLabel(state: state)
            .font(.subheadline)
            .foregroundStyle(.secondary)
        }
        Spacer(minLength: 0)
        ElapsedText(state: state)
          .font(.title3.weight(.semibold))
        ActivityButtons(state: state)
      }
      .padding(14)
    }
  }
}

/// Mute and End as round buttons of one size, which run in the app without opening it. Once the conversation
/// ended, only a button that removes the activity.
private struct ActivityButtons: View {
  let state: ConversationActivityAttributes.ContentState

  var body: some View {
    HStack(spacing: 12) {
      if state.status == .ended {
        // `EndConversationIntent` removes the activity also when no conversation is open.
        Button(intent: EndConversationIntent()) {
          RoundButtonFace(symbol: "xmark", kind: .plain)
        }
        .accessibilityLabel("Dismiss")
      } else {
        // A toggle, so the system flips it at the tap rather than when the app's update arrives.
        Toggle(isOn: state.isMuted, intent: SetMutedIntent(value: !state.isMuted)) {
          Text("Mute")
        }
        .toggleStyle(MuteToggleStyle())
        .accessibilityLabel("Mute")

        Button(intent: EndConversationIntent()) {
          RoundButtonFace(symbol: "phone.down.fill", kind: .destructive)
        }
        .accessibilityLabel("End conversation")
      }
    }
    .buttonStyle(.plain)
  }
}

/// The Mute toggle as a round face: the symbol and the fill show whether the microphone is muted.
private struct MuteToggleStyle: ToggleStyle {
  func makeBody(configuration: Configuration) -> some View {
    RoundButtonFace(
      symbol: configuration.isOn ? "mic.slash.fill" : "mic.fill", kind: configuration.isOn ? .engaged : .plain
    )
    .accessibilityValue(configuration.isOn ? "On" : "Off")
  }
}

/// A round 44-point button face, drawn here rather than by a system button style so it renders the same on the
/// Lock Screen and in the Dynamic Island. A toggle that is on fills with the text color, as the system's call
/// controls do.
private struct RoundButtonFace: View {
  enum Kind {
    case plain
    case engaged
    case destructive
  }

  let symbol: String
  let kind: Kind
  @Environment(\.isLuminanceReduced) private var isLuminanceReduced

  var body: some View {
    Image(systemName: symbol)
      .font(.system(size: 18, weight: .semibold))
      .contentTransition(.symbolEffect(.replace))
      .foregroundStyle(glyph)
      .frame(width: 44, height: 44)
      .background(fill, in: .circle)
      .contentShape(.circle)
  }

  private var fill: AnyShapeStyle {
    switch kind {
    case .plain: AnyShapeStyle(.fill.secondary)
    // The always-on Lock Screen dims: a full-strength disc would be its brightest spot.
    case .engaged: AnyShapeStyle(.primary.opacity(isLuminanceReduced ? 0.6 : 1))
    case .destructive: AnyShapeStyle(Color.red.opacity(isLuminanceReduced ? 0.6 : 1))
    }
  }

  private var glyph: AnyShapeStyle {
    switch kind {
    case .plain: AnyShapeStyle(.primary)
    case .engaged: AnyShapeStyle(.background)
    case .destructive: AnyShapeStyle(Color.white)
    }
  }
}

/// The waveform bars without the icon's tile, in the brand's green, shaped by what the conversation is doing.
private struct ActivityMark: View {
  let state: ConversationActivityAttributes.ContentState

  var body: some View {
    BarsMark(StatusMark.heights(state))
      .fill(state.status == .ended ? AnyShapeStyle(.secondary) : AnyShapeStyle(Palette.ink))
      .accessibilityHidden(true)
  }
}

/// The compact and minimal leading view: the mark, or a crossed microphone while muted.
private struct CompactMark: View {
  let state: ConversationActivityAttributes.ContentState

  var body: some View {
    Group {
      if state.isMuted, state.status != .ended {
        Image(systemName: "mic.slash.fill")
          .font(.system(size: 14, weight: .semibold))
          .foregroundStyle(Palette.ink)
      } else {
        ActivityMark(state: state)
          .frame(width: 20, height: 17)
      }
    }
    .accessibilityElement()
    .accessibilityLabel(PhaseWording.text(state.status, isMuted: state.isMuted, tool: state.activeTool))
  }
}

/// The compact trailing view: the time, or Ended. It takes the width of its digits and shrinks to the island's,
/// which is narrower than the digits on a device whose compact island stands upright.
private struct CompactTime: View {
  let state: ConversationActivityAttributes.ContentState

  var body: some View {
    Group {
      if state.status == .ended {
        Text("Ended").lineLimit(1)
      } else {
        ElapsedText(state: state)
      }
    }
    .font(.subheadline.weight(.semibold))
    .foregroundStyle(Palette.ink)
    .minimumScaleFactor(0.5)
  }
}

/// The phase in words: the tool's label while thinking.
private struct PhaseLabel: View {
  let state: ConversationActivityAttributes.ContentState

  var body: some View {
    Text(PhaseWording.text(state.status, isMuted: state.isMuted, tool: state.activeTool))
      .lineLimit(1)
      .contentTransition(.opacity)
  }
}

/// Time since the conversation's session came up, counting up while the connection is healthy and standing still
/// while it is not; nothing before the session is up, and nothing once it ended, where the phase says so.
///
/// A timer text claims all the width it is offered, which squeezes its neighbors and drifts the digits on wide
/// presentations. It is drawn over a hidden template of its widest reading, so it takes only the width of its digits.
private struct ElapsedText: View {
  let state: ConversationActivityAttributes.ContentState
  var alignment: Alignment = .trailing

  /// The system redraws at each update, at most the refresh interval apart, so the wider template starts early.
  private func template(since startedAt: Date) -> String {
    let elapsed = Date.now.timeIntervalSince(startedAt) + 180
    return switch elapsed {
    case ..<600: "0:00"
    case ..<3600: "00:00"
    case ..<36000: "0:00:00"
    default: "00:00:00"
    }
  }

  /// The moment the timer stands still at: this drawing's, while the connection is down. The next update redraws.
  private var pauseTime: Date? {
    switch state.status {
    case .connecting, .reconnecting: .now
    case .listening, .thinking, .speaking, .ended: nil
    }
  }

  var body: some View {
    if state.status != .ended, let startedAt = state.startedAt {
      Text(verbatim: template(since: startedAt))
        .monospacedDigit()
        .lineLimit(1)
        .hidden()
        .overlay(alignment: alignment) {
          Text(timerInterval: startedAt...Date.distantFuture, pauseTime: pauseTime, countsDown: false)
            .monospacedDigit()
            .multilineTextAlignment(alignment == .leading ? .leading : .trailing)
            .lineLimit(1)
        }
    }
  }
}

extension ActivityViewContext<ConversationActivityAttributes> {
  /// The state to draw: ended once the activity is stale, because only a killed app stops pushing its stale date.
  fileprivate var shownState: ConversationActivityAttributes.ContentState {
    guard isStale else { return state }
    return ConversationActivityAttributes.ContentState(status: .ended, isMuted: false, activeTool: nil)
  }
}

/// The mark's bars for a status: still, since a Live Activity does not animate continuously.
private enum StatusMark {
  static func heights(_ state: ConversationActivityAttributes.ContentState) -> BarHeights {
    switch state.status {
    case .listening: state.isMuted ? .flat : .resting
    case .speaking: .resting
    case .thinking: .scaled(0.3)
    case .connecting, .reconnecting: .scaled(0.5)
    case .ended: .flat
    }
  }
}
