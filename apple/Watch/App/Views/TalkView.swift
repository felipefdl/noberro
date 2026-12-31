import NoberroKit
import SwiftUI

/// Only the idle pages take the crown for navigation.
struct TalkView: View {
  let model: WatchModel

  @Environment(\.scenePhase) private var phase
  @Environment(\.isLuminanceReduced) private var isLuminanceReduced
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let conversation = model.conversation
    let status = TalkStatus(conversation.state, isMuted: model.isMuted)
    let look = TalkLook(status: status, isLuminanceReduced: isLuminanceReduced, reduceMotion: reduceMotion)
    Group {
      if look.showsButtons {
        TabView {
          ViewThatFits(in: .vertical) {
            talkPage(look)
            ScrollView { talkPage(look) }
          }
          .ignoresSafeArea(.container, edges: .bottom)
          ButtonsPage(model: model)
          HistoryLink(isDimmed: isLuminanceReduced)
        }
        .tabViewStyle(.verticalPage)
      } else {
        VStack(spacing: 12) {
          title(look)
          LiveVoice(model: model, look: look)
        }
      }
    }
    .fontDesign(.rounded)
    .containerBackground(for: .navigation) { background(look) }
    .animation(isLuminanceReduced || reduceMotion ? nil : .smooth, value: status.tone)
    .navigationBarTitleDisplayMode(.inline)
    .alert("Voice ended", item: endNotice) { _ in
      Button("OK", action: model.dismissEndNotice)
    } message: { notice in
      Text(notice)
    }
    .task(id: phase == .active && !status.isLive ? model.selected?.id : nil) {
      if phase == .active && !status.isLive { await model.refreshAssistant() }
    }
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
      .multilineTextAlignment(.center)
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

  private func talkButton(_ look: TalkLook) -> some View {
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
    .disabled(model.savingProfile || model.assistant == .noAssistant || model.assistant == .unavailable)
    .accessibilityIdentifier("talk")
    .handGestureShortcut(.primaryAction)
  }

  private var endNotice: Binding<String?> {
    Binding(get: { model.endNotice }, set: { _ in model.dismissEndNotice() })
  }

  private func talkPage(_ look: TalkLook) -> some View {
    VStack(spacing: 16) {
      VStack(spacing: -3) {
        title(look)
        AssistantName(model: model)
      }
      talkButton(look)
        .frame(minHeight: 64, idealHeight: 64, maxHeight: .infinity)
    }
    .multilineTextAlignment(.center)
    .scenePadding(.horizontal)
    .padding(.bottom, 17)
  }
}

/// The volume control owns the crown for the lifetime of this screen. There is no page or scroll view behind it.
private struct LiveVoice: View {
  @Bindable var model: WatchModel
  let look: TalkLook

  private let controlSize: CGFloat = 44
  /// The room the orb row keeps on both sides for the volume control, so the orb stays centered and the same size
  /// whether the control is there or not. The system draws the control at its own size, about 38 points, whatever
  /// frame it gets; the slot is that plus a margin from the display's rounded edge.
  private let volumeSlot = 44.0
  @Environment(\.accessibilityVoiceOverEnabled) private var isVoiceOverRunning
  /// The crown turning the volume, seen as changes of the output volume.
  @State private var outputVolume = OutputVolume()
  @State private var reveal = VolumeReveal<ContinuousClock.Instant>()
  /// The volume control shows now, as `reveal` says; updated when the volume changes and when it is due to hide.
  @State private var isTurning = false

  var body: some View {
    let status = look.status
    let level = status.meter == .none || look.isLuminanceReduced ? 0 : status.level(model.conversation.levels)
    VStack(spacing: 8) {
      TalkOrb(look: look, level: level)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.horizontal, volumeSlot)
        .overlay(alignment: .trailing) { volume }
      HStack(spacing: 16) {
        mute(look)
        end(look)
      }
      .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
      .frame(height: controlSize)
      .padding(.bottom, 10)
    }
    .ignoresSafeArea(.container, edges: .bottom)
    .onAppear { outputVolume.observe() }
    .onDisappear { outputVolume.stop() }
    .onChange(of: outputVolume.changes) {
      reveal.volumeChanged(at: .now)
      isTurning = true
    }
    .task(id: reveal.hidesAt) {
      guard let hidesAt = reveal.hidesAt else { return }
      do { try await ContinuousClock().sleep(until: hidesAt) } catch { return }
      isTurning = reveal.isShown(at: .now)
    }
  }

  /// Keep the control focused even at rest, when its indicator is transparent.
  private var volume: some View {
    let isShown = look.showsVolume(isTurning: isTurning, isVoiceOverRunning: isVoiceOverRunning)
    return VolumeControl(tint: Palette.color(look.status.tone).opacity(look.emphasis))
      .aspectRatio(1, contentMode: .fit)
      .frame(height: volumeSlot - 6)
      .padding(.trailing, 6)
      .opacity(isShown ? 1 : 0)
      .animation(look.fadesVolume ? .easeInOut(duration: 0.3) : nil, value: isShown)
      .accessibilityLabel("Volume")
      .accessibilityIdentifier("volume")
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
        .background(Color.white.opacity(fill), in: .circle)
        .glassEffect(.regular.interactive(), in: .circle)
    }
    .toggleStyle(.button)
    .buttonStyle(.plain)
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
        .background(look.fillsEnd ? Palette.end : Color.clear, in: .circle)
        .glassEffect(.regular.interactive(), in: .circle)
    }
    .buttonStyle(.plain)
    .accessibilityLabel("End conversation")
    .accessibilityIdentifier("end")
    .handGestureShortcut(.primaryAction)
  }
}

private struct ButtonsPage: View {
  let model: WatchModel

  var body: some View {
    let buttons = model.assistant?.buttons ?? []
    ScrollView {
      VStack(spacing: 4) {
        ForEach(0..<3) { slot in
          if buttons.indices.contains(slot) {
            let button = buttons[slot]
            Button {
              model.start(.button(button.id))
            } label: {
              Label(button.name, systemImage: "play.fill")
                .font(.footnote.weight(.medium))
                .frame(maxWidth: .infinity)
            }
            .buttonStyle(.glass)
            .accessibilityIdentifier("button-\(button.id)")
            .disabled(model.savingProfile)
            .frame(minHeight: 44)
          } else if slot == 1 && buttons.isEmpty {
            Text("No buttons")
              .font(.footnote)
              .foregroundStyle(.secondary)
              .frame(minHeight: 44)
          } else {
            Color.clear.frame(height: 44)
          }
        }
      }
      .scenePadding(.horizontal)
      .padding(.bottom, 6)
    }
    .ignoresSafeArea(.container, edges: .bottom)
    .scrollBounceBehavior(.basedOnSize)
  }
}

/// The last answer can be news from an agent on the computer, even with no voice session on the watch.
private struct HistoryLink: View {
  @Environment(Chat.self) private var chat
  let isDimmed: Bool

  var body: some View {
    NavigationLink(value: Route.history) {
      VStack(spacing: 8) {
        Text("Conversation")
          .font(.headline)
          .multilineTextAlignment(.center)
        if !isDimmed, chat.isReady, let answer = chat.lines.last(where: { $0.role == .assistant && !$0.text.isEmpty }) {
          AnswerPreview(source: answer.text)
        } else if !isDimmed {
          Text("Open history")
            .font(.footnote)
            .foregroundStyle(.secondary)
        }
      }
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
      .contentShape(.rect)
      .padding(.horizontal)
      .padding(.bottom)
    }
    .buttonStyle(.plain)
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
      .lineLimit(5)
      .privacySensitive()
      .accessibilityLabel("Noberro: \(preview)")
  }
}
