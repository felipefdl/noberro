import NoberroKit
import SwiftUI

/// The paired screen: the orb that starts a conversation and, in the top corner, Catch me up; while one is open,
/// what the session is doing, a meter, mute, end, and the volume control while the crown turns it. Three fixed rows
/// (title, orb, controls) keep their size through every state.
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
  /// The diameter of the round corner buttons, Settings and Catch me up.
  @ScaledMetric(relativeTo: .body) private var cornerButtonSize = 32.0
  @Environment(\.isLuminanceReduced) private var isLuminanceReduced
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.accessibilityVoiceOverEnabled) private var isVoiceOverRunning
  /// The crown turning the volume, seen as changes of the output volume.
  @State private var outputVolume = OutputVolume()
  @State private var reveal = VolumeReveal<ContinuousClock.Instant>()
  /// The volume control shows now, as `reveal` says; updated when the volume changes and when it is due to hide.
  @State private var isTurning = false

  var body: some View {
    let conversation = model.conversation
    let status = TalkStatus(conversation.state, isMuted: model.isMuted)
    let look = TalkLook(status: status, isLuminanceReduced: isLuminanceReduced, reduceMotion: reduceMotion)
    VStack(spacing: 4) {
      title(look)
      orb(look, level: status.meter == .none || isLuminanceReduced ? 0 : status.level(conversation.levels))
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
    .animation(isLuminanceReduced || reduceMotion ? nil : .smooth, value: status.tone)
    .navigationBarTitleDisplayMode(.inline)
    .toolbar {
      ToolbarItem(placement: .topBarLeading) {
        NavigationLink(value: Route.settings) {
          cornerLabel("Settings", systemImage: "gearshape")
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("settings")
      }
      // watchOS keeps the old button accessible if only the toolbar item's contents disappear.
      if look.showsCatchUp {
        ToolbarItem(placement: .topBarTrailing) {
          Button {
            model.start(.brief)
          } label: {
            cornerLabel("Catch me up", systemImage: "text.bubble")
          }
          .buttonStyle(.plain)
          .accessibilityHint("Starts a conversation that begins with what happened while you were away.")
          .accessibilityIdentifier("catch-up")
        }
      }
    }
    .onChange(of: outputVolume.changes) {
      reveal.volumeChanged(at: .now)
      isTurning = true
    }
    .task(id: reveal.hidesAt) {
      guard let hidesAt = reveal.hidesAt else { return }
      do { try await ContinuousClock().sleep(until: hidesAt) } catch { return }
      isTurning = reveal.isShown(at: .now)
    }
    .onChange(of: status.isLive, initial: true) { _, isLive in
      if isLive {
        outputVolume.observe()
      } else {
        outputVolume.stop()
        reveal = VolumeReveal()
        isTurning = false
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
  /// the conversation's volume. It shows only while the crown turns it (and under VoiceOver); at rest it is
  /// transparent but still there, so it keeps the crown. Absent while no conversation is open, so the crown does
  /// nothing.
  @ContentBuilder
  private func volume(_ look: TalkLook) -> some View {
    if look.status.isLive {
      let isShown = look.showsVolume(isTurning: isTurning, isVoiceOverRunning: isVoiceOverRunning)
      VolumeControl(tint: Palette.color(look.status.tone).opacity(look.emphasis))
        .frame(width: volumeSlot - 6, height: volumeSlot - 6)
        .padding(.trailing, 6)
        .opacity(isShown ? 1 : 0)
        .animation(look.fadesVolume ? .easeInOut(duration: 0.3) : nil, value: isShown)
        .accessibilityLabel("Volume")
        .accessibilityIdentifier("volume")
    }
  }

  private func cornerLabel(_ title: LocalizedStringKey, systemImage: String) -> some View {
    Label(title, systemImage: systemImage)
      .labelStyle(.iconOnly)
      .frame(width: cornerButtonSize, height: cornerButtonSize)
      .glassEffect(.regular.interactive(), in: .circle)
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

  /// The same slot holds the conversation's history link, a notice, or the live controls.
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
      HStack(spacing: 0) {
        ScrollView {
          Text(notice)
            .font(.footnote)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("endNotice")
        }
        .defaultScrollAnchor(.center, for: .alignment)
        .scrollBounceBehavior(.basedOnSize)
        .clipped()
        .padding(.leading, 16)
        Button(action: model.dismissEndNotice) {
          Label("Dismiss message", systemImage: "xmark.circle.fill")
            .labelStyle(.iconOnly)
            .symbolRenderingMode(.hierarchical)
            .font(.title3)
            .frame(width: 44, height: 44)
            .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityHint("Shows the conversation shortcut.")
        .accessibilityIdentifier("dismissNotice")
      }
      .padding(.trailing, 6)
      .opacity(look.emphasis)
    } else {
      HistoryLink(isDimmed: look.isLuminanceReduced)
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

/// The last answer can be news from an agent on the computer, even with no voice session on the watch.
private struct HistoryLink: View {
  @Environment(Chat.self) private var chat
  let isDimmed: Bool

  var body: some View {
    NavigationLink(value: Route.history) {
      if !isDimmed, chat.isReady, let answer = chat.lines.last(where: { $0.role == .assistant && !$0.text.isEmpty }) {
        AnswerPreview(source: answer.text)
      } else {
        Label("Conversation", systemImage: "text.bubble")
          .font(.footnote)
          .lineLimit(1)
      }
    }
    .buttonStyle(.plain)
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .accessibilityHint("Opens the conversation.")
    .accessibilityIdentifier("history")
  }
}

private struct AnswerPreview: View {
  let source: String

  var body: some View {
    let preview = AssistantReply(source).plainText
    Text(preview)
      .font(.footnote)
      .multilineTextAlignment(.center)
      .lineLimit(2)
      .privacySensitive()
      .accessibilityLabel("Noberro: \(preview)")
  }
}
