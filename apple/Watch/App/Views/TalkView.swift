import NoberroKit
import SwiftUI

/// The paired screen: one control that starts a conversation; while one is open, what the session is doing, a
/// meter, mute, and end. Three fixed rows (title, orb, controls) keep their size through every state.
struct TalkView: View {
  @Bindable var model: WatchModel

  @ScaledMetric(relativeTo: .footnote) private var controlRowHeight = 52.0
  /// The room the orb row keeps on both sides for the volume control, so the orb stays centered and the same size
  /// whether the control is there or not. The system draws the control at its own size, about 38 points, whatever
  /// frame it gets; the slot is that plus a margin from the display's rounded edge.
  private let volumeSlot = 44.0
  @Environment(\.isLuminanceReduced) private var isLuminanceReduced

  var body: some View {
    let conversation = model.conversation
    let status = TalkStatus(conversation.state)
    VStack(spacing: 6) {
      title(status)
      orb(status, level: status.level(conversation.levels))
        .padding(.horizontal, volumeSlot)
        // Beside the orb, on its centerline, in room kept for it: nothing moves when it appears.
        .overlay(alignment: .trailing) { volume(status) }
      controls(status)
        .frame(height: controlRowHeight)
        .padding(.bottom, 4)
    }
    // The bottom inset is the display's rounded corners; the pill controls fit them, so the orb gets the room.
    .ignoresSafeArea(.container, edges: .bottom)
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
  private func title(_ status: TalkStatus) -> some View {
    Text(status.isLive ? status.title : model.computerName)
      .font(.headline)
      .foregroundStyle(status.isLive ? Palette.color(status.tone) : .primary)
      .lineLimit(1)
      .minimumScaleFactor(0.6)
      .accessibilityLabel(status.isLive ? "\(status.title) with \(model.computerName)" : model.computerName)
      .accessibilityIdentifier("status")
      .accessibilityAddTraits(.updatesFrequently)
  }

  /// The system's volume control while a conversation is open, when the audio session is active: the crown turns
  /// the conversation's volume. Absent otherwise, so the crown does nothing.
  @ContentBuilder
  private func volume(_ status: TalkStatus) -> some View {
    if status.isLive {
      VolumeControl(tint: Palette.color(status.tone).opacity(isLuminanceReduced ? 0.6 : 1))
        .frame(width: volumeSlot - 6, height: volumeSlot - 6)
        .padding(.trailing, 6)
        .accessibilityLabel("Volume")
        .accessibilityIdentifier("volume")
    }
  }

  @ContentBuilder
  private func orb(_ status: TalkStatus, level: Double) -> some View {
    if status.isLive {
      TalkOrb(status: status, level: level)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    } else {
      Button {
        model.primaryAction()
      } label: {
        TalkOrb(status: status, level: 0)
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

  /// Mute and end while a conversation is open; why the last one ended, otherwise.
  @ContentBuilder
  private func controls(_ status: TalkStatus) -> some View {
    if status.isLive {
      HStack {
        Toggle(isOn: $model.isMuted) {
          Label(model.isMuted ? "Unmute" : "Mute", systemImage: model.isMuted ? "mic.slash.fill" : "mic.fill")
            .labelStyle(.iconOnly)
        }
        .toggleStyle(.button)
        .accessibilityLabel("Mute")
        .accessibilityIdentifier("mute")
        Button("End", systemImage: "phone.down.fill", role: .destructive) {
          model.end()
        }
        .labelStyle(.iconOnly)
        .tint(.red)
        .accessibilityLabel("End conversation")
        .accessibilityIdentifier("end")
        .handGestureShortcut(.primaryAction)
      }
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
}
