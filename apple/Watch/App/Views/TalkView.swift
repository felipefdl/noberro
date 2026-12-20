import NoberroKit
import SwiftUI

/// The paired screen: one control that starts a conversation; while one is open, what the session is doing, a
/// meter, mute, and end. Three fixed rows (title, orb, controls) keep their size through every state.
struct TalkView: View {
  @Bindable var model: WatchModel

  /// Mute's and End's glyph area; their glass adds a few points around it.
  @ScaledMetric(relativeTo: .title3) private var scaledControlSize = 40.0
  /// The glyph area, kept to what the smallest watch fits under the orb at the largest text sizes.
  private var controlSize: Double { min(scaledControlSize, 44) }
  /// The room the orb row keeps on both sides for the volume control, so the orb stays centered and the same size
  /// whether the control is there or not. The system draws the control at its own size, about 38 points, whatever
  /// frame it gets; the slot is that plus a margin from the display's rounded edge.
  private let volumeSlot = 44.0
  @Environment(\.isLuminanceReduced) private var isLuminanceReduced
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let conversation = model.conversation
    let status = TalkStatus(conversation.state)
    let look = TalkLook(status: status, isLuminanceReduced: isLuminanceReduced, reduceMotion: reduceMotion)
    VStack(spacing: 4) {
      title(look)
      orb(look, level: status.level(conversation.levels))
        .padding(.horizontal, volumeSlot)
        // Beside the orb, on its centerline, in room kept for it: nothing moves when it appears.
        .overlay(alignment: .trailing) { volume(look) }
      controls(look)
        .frame(height: controlSize + 8)
        .padding(.bottom, 8)
    }
    .fontDesign(.rounded)
    // The bottom inset is the display's rounded corners; the round controls fit between them, so the orb gets the
    // room.
    .ignoresSafeArea(.container, edges: .bottom)
    .containerBackground(for: .navigation) { background(look) }
    .animation(look.isLuminanceReduced ? nil : .smooth, value: status.tone)
    .navigationBarTitleDisplayMode(.inline)
    .toolbar {
      ToolbarItem(placement: .topBarLeading) {
        NavigationLink(value: Route.settings) {
          Label("Settings", systemImage: "gearshape")
        }
        .accessibilityIdentifier("settings")
      }
    }
  }

  /// The computer's name while ready; the phase while a conversation is open.
  private func title(_ look: TalkLook) -> some View {
    let status = look.status
    return Text(status.isLive ? status.title : model.computerName)
      .font(.headline)
      .foregroundStyle(status.isLive ? Palette.color(status.tone).opacity(look.emphasis) : .primary)
      .lineLimit(1)
      .minimumScaleFactor(0.6)
      .accessibilityLabel(status.isLive ? "\(status.title) with \(model.computerName)" : model.computerName)
      .accessibilityIdentifier("status")
      .accessibilityAddTraits(.updatesFrequently)
  }

  /// The phase's color at the top, fading into black before the orb: where the screen is, without lighting it.
  private func background(_ look: TalkLook) -> some View {
    LinearGradient(
      colors: [Palette.color(look.status.tone).opacity(look.backgroundTint), .black],
      startPoint: .top, endPoint: .center)
  }

  /// The system's volume control while a conversation is open, when the audio session is active: the crown turns
  /// the conversation's volume. Absent otherwise, so the crown does nothing.
  @ContentBuilder
  private func volume(_ look: TalkLook) -> some View {
    if look.status.isLive {
      VolumeControl(tint: Palette.color(look.status.tone).opacity(look.emphasis))
        .frame(width: volumeSlot - 6, height: volumeSlot - 6)
        .padding(.trailing, 6)
        .accessibilityLabel("Volume")
        .accessibilityIdentifier("volume")
    }
  }

  @ContentBuilder
  private func orb(_ look: TalkLook, level: Double) -> some View {
    if look.status.isLive {
      TalkOrb(look: look, level: level)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    } else {
      Button {
        model.primaryAction()
      } label: {
        TalkOrb(look: look, level: 0)
          .frame(maxWidth: .infinity, maxHeight: .infinity)
          .contentShape(.circle)
      }
      .buttonStyle(.plain)
      .accessibilityLabel("Talk to \(model.computerName)")
      .accessibilityHint("Starts a conversation.")
      .accessibilityIdentifier("talk")
      .handGestureShortcut(.primaryAction)
    }
  }

  /// Mute and end while a conversation is open, two equal round buttons centered under the orb; why the last one
  /// ended, otherwise.
  @ContentBuilder
  private func controls(_ look: TalkLook) -> some View {
    if look.status.isLive {
      HStack(spacing: 16) {
        mute(look)
        end(look)
      }
      // The buttons stop growing at the largest sizes, so their glyphs do too.
      .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
    } else if let notice = model.endNotice {
      Text(notice)
        .font(.footnote)
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
        .lineLimit(3)
        .minimumScaleFactor(0.7)
        .padding(.horizontal, 10)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityIdentifier("endNotice")
    } else {
      Color.clear
    }
  }

  /// Mute as a toggle: Liquid Glass while the microphone is open, filled white with a slashed microphone while
  /// muted, as the system's call controls are.
  private func mute(_ look: TalkLook) -> some View {
    let fill = look.muteFill(isMuted: model.isMuted)
    return Toggle(isOn: $model.isMuted) {
      Label(model.isMuted ? "Unmute" : "Mute", systemImage: model.isMuted ? "mic.slash.fill" : "mic.fill")
        .labelStyle(.iconOnly)
        .font(.title3)
        .foregroundStyle(fill == 1 ? Palette.onFill : Color.white.opacity(look.emphasis))
        .frame(width: controlSize, height: controlSize)
    }
    .toggleStyle(.button)
    .buttonStyle(.glassProminent)
    .tint(Color.white.opacity(fill))
    .buttonBorderShape(.circle)
    .accessibilityLabel("Mute")
    .accessibilityIdentifier("mute")
  }

  /// End, red as the system's end call; in Always On only its glyph is red.
  private func end(_ look: TalkLook) -> some View {
    Button(role: .destructive) {
      model.end()
    } label: {
      Label("End", systemImage: "phone.down.fill")
        .labelStyle(.iconOnly)
        .font(.title3)
        .foregroundStyle(look.fillsEnd ? Color.white : Palette.end.opacity(look.emphasis))
        .frame(width: controlSize, height: controlSize)
    }
    .buttonStyle(.glassProminent)
    .tint(look.fillsEnd ? Palette.end : Color.clear)
    .buttonBorderShape(.circle)
    .accessibilityLabel("End conversation")
    .accessibilityIdentifier("end")
    .handGestureShortcut(.primaryAction)
  }
}
