import Foundation
import Observation

/// One conversation with the computer, for the UI to bind to.
///
/// It owns the talk stream and the audio: it opens the stream with `hello`, sends the microphone while unmuted,
/// plays the assistant's voice, reports `played` and the audio setup, applies `flush`, and when the stream drops
/// without an end it resumes for up to 20 s. Everything it shows is observable on the main actor.
@MainActor
@Observable
public final class Conversation {
  /// Where the conversation is.
  public private(set) var state: ConversationState = .idle
  /// The ready voice stream's network route. A resume may take a different route.
  public private(set) var activeRoute: ConnectionRoute?
  public private(set) var assistant: AssistantRoute?
  /// The microphone's state: the device's last request, until the computer changes it from its side. A conversation
  /// starts unmuted.
  public private(set) var isMuted = false
  /// Microphone and speaker levels for meters.
  public private(set) var levels = AudioLevels.silent
  /// The outputs the voice can play on now, once the conversation's audio has started.
  public private(set) var outputs: [AudioOutput] = []
  /// The output the voice plays on, once the conversation's audio has started; it follows every route change.
  public private(set) var output: AudioOutput?
  /// A label for the tool call in progress, for a person.
  public private(set) var activeTool: String?
  /// The latest notice from the computer.
  public private(set) var notice: String?
  /// The lines of this conversation, oldest first; an assistant line updates in place while it streams.
  public private(set) var transcript: [TranscriptLine] = []
  /// The live voice line, up to the words heard so far. The transcript keeps the full text.
  public private(set) var caption: TranscriptLine?
  /// The computer's name: the link's until the computer names itself.
  public private(set) var computerName: String?
  /// The computer of the current or last conversation; nil before the first start.
  public private(set) var computerID: PairedLink.ID?
  /// When the conversation's session first came up on this device: its first phase past connecting.
  public private(set) var startedAt: Date?

  /// How long a dropped stream may take to resume.
  public static let resumeWindow: Duration = .seconds(20)
  /// A stream that brings nothing for this long is treated as dropped. The computer pings every 5 s.
  public static let silenceLimit: Duration = .seconds(15)
  static let retryDelay: Duration = .seconds(1)
  static let hangupTimeout: Duration = .seconds(3)
  static let meterInterval: Duration = .milliseconds(50)
  static let playedInterval: Duration = .milliseconds(100)

  @ObservationIgnored private let transport: any TalkTransport
  @ObservationIgnored private let audio: any ConversationAudio
  @ObservationIgnored private let call: (any ConversationCall)?
  @ObservationIgnored private let ticker: Ticker
  @ObservationIgnored private let wallClock: @Sendable () -> Date
  @ObservationIgnored private var task: Task<Void, Never>?
  @ObservationIgnored private var channel: (any TalkChannel)? {
    didSet { activeRoute = channel?.route }
  }
  @ObservationIgnored private var phase = SessionPhase.connecting
  @ObservationIgnored private var receivedSamples: UInt64 = 0
  @ObservationIgnored private var speech: SpokenCaption?
  @ObservationIgnored private var lastPlayedSent: UInt64 = 0
  @ObservationIgnored private var lastPlayedAt = Duration.zero
  /// How this device ended the conversation, set until the next start: a hang-up or a failure of the call's audio.
  @ObservationIgnored private var ending: ConversationEnd?
  private var isEnding: Bool { ending != nil }
  /// Whether audio can flow: at once without a system call, else once the system activated the call's audio.
  private var isAudioActive = false
  @ObservationIgnored private var lastSetupSent: AudioSetup?
  /// The mute states sent on this stream that the computer has not confirmed yet, oldest first: the computer confirms
  /// each in order, and what it reports until the last is an echo of an earlier request.
  @ObservationIgnored private var pendingMutes: [Bool] = []

  /// - Parameters:
  ///   - transport: Opens talk streams.
  ///   - audio: Captures and plays.
  ///   - call: The system call for voice, on devices where the system manages audio.
  ///   - clock: Drives the ping watchdog, the resume window, and the meters.
  ///   - now: The wall clock for `startedAt`.
  public init<C: Clock<Duration>>(
    transport: any TalkTransport, audio: any ConversationAudio, call: (any ConversationCall)? = nil,
    clock: C = ContinuousClock(),
    now: @escaping @Sendable () -> Date = { .now }
  ) {
    self.transport = transport
    self.audio = audio
    self.call = call
    self.ticker = Ticker(clock)
    self.wallClock = now
  }

  /// Opens a conversation with `computer`. Every stream of the conversation, resumes included, goes to that
  /// computer. Ignored while one is open or opening. It does not change the selection: the caller selects.
  public func start(_ mode: ConversationStart = .talk, with computer: PairedLink, surface: StreamSurface) {
    guard !state.isLive else { return }
    state = .connecting
    computerID = computer.id
    computerName = computer.computerName
    isMuted = false
    levels = .silent
    outputs = []
    output = nil
    activeTool = nil
    notice = nil
    assistant = nil
    transcript = []
    caption = nil
    receivedSamples = 0
    speech = nil
    startedAt = nil
    phase = .connecting
    ending = nil
    isAudioActive = call == nil
    task = Task { await run(mode, with: computer.id, surface: surface) }
  }

  /// Moves the voice to one of `outputs`. Ignored when no conversation is open.
  public func select(_ output: AudioOutput) {
    guard state.isLive else { return }
    audio.select(output)
    refreshOutputs()
  }

  private func refreshOutputs() {
    let available = audio.outputs
    if outputs != available { outputs = available }
    let current = audio.currentOutput
    if output != current { output = current }
  }

  /// Hangs up: the computer ends the conversation. Ignored when there is none.
  public func end() {
    end(with: ConversationEnd(reason: .hangup))
  }

  /// The system activated the call's audio, before or after the stream is ready.
  public func callAudioActivated() {
    isAudioActive = true
  }

  /// The call's audio could not run: hangs up, and the conversation ends with `error` whatever the computer answers,
  /// unless it unpaired this device. Ignored when there is no conversation or it is already ending.
  public func callAudioFailed(_ error: any Error) {
    end(with: ConversationEnd(reason: .audioFailed, message: error.localizedDescription))
  }

  /// Waits until the conversation just started is up: its first stream is ready and, with a system call, the call's
  /// audio is active. Returns nil then, or the end when the conversation ended first. Throws only when cancelled.
  public func waitForStartup() async throws -> ConversationEnd? {
    for await _ in Observations({ (self.state, self.isAudioActive) }) {
      // The state now, not the one observed: the conversation can end before this task runs.
      switch state {
      case .ended(let end): return end
      case .active, .reconnecting: if isAudioActive, !isEnding { return nil }
      case .idle, .connecting: break
      }
    }
    throw CancellationError()
  }

  private func end(with end: ConversationEnd) {
    guard state.isLive, !isEnding else { return }
    ending = end
    call?.end(end.reason)
    if let channel {
      channel.send(.end)
      // The computer answers `ended`; a stream that stays open past this is closed anyway.
      let deadline = ticker.now() + Self.hangupTimeout
      Task { [ticker] in
        try? await ticker.sleepUntil(deadline)
        channel.close()
      }
    } else {
      task?.cancel()
    }
  }

  /// Mutes or unmutes the microphone, at once on this device; the computer confirms with the state it applied. Before
  /// the stream is ready, the state goes once it is.
  public func setMuted(_ muted: Bool) {
    guard state.isLive, !isEnding, muted != isMuted else { return }
    isMuted = muted
    call?.setMuted(muted)
    guard let channel else { return }
    pendingMutes.append(muted)
    channel.send(.mute(muted))
  }

  // MARK: Run

  private func run(_ mode: ConversationStart, with computer: PairedLink.ID, surface: StreamSurface) async {
    guard await audio.requestPermission() else {
      await finish(ConversationEnd(reason: .microphoneDenied), stoppingAudio: false)
      return
    }
    if let ending {
      await finish(ending, stoppingAudio: false)
      return
    }
    let microphone: AsyncStream<Data>
    var audioStarted = false
    do {
      microphone = try await audio.start()
      audioStarted = true
      if !isEnding { try await call?.start(muted: isMuted) }
    } catch {
      let end = ending ?? ConversationEnd(reason: .audioFailed, message: error.localizedDescription)
      await finish(end, stoppingAudio: audioStarted)
      return
    }
    let forwarding = Task {
      for await frame in microphone { forward(frame) }
    }
    let metering = Task { await meter() }
    let end = await converse(start: mode.hello, with: computer, surface: surface)
    forwarding.cancel()
    metering.cancel()
    await finish(end, stoppingAudio: true)
  }

  private enum Outcome {
    case ended(ConversationEnd)
    case dropped(wasReady: Bool)
  }

  /// Opens streams to `computer` until the conversation ends: the first with `start`, then `resume` after a drop,
  /// for up to the resume window.
  private func converse(start initial: HelloStart, with computer: PairedLink.ID, surface: StreamSurface) async
    -> ConversationEnd
  {
    var start = initial
    var deadline: Duration?
    while true {
      if let ending { return ending }
      let opened: any TalkChannel
      do {
        opened = try await transport.connect(start, surface: surface, to: computer)
      } catch {
        if let ending { return ending }
        let failure = Self.end(for: error)
        guard let deadline, failure.reason == .unreachable else { return failure }
        if ticker.now() >= deadline { return ConversationEnd(reason: .connectionLost) }
        try? await ticker.sleepUntil(min(ticker.now() + Self.retryDelay, deadline))
        continue
      }
      if let ending {
        opened.close()
        return ending
      }
      let outcome = await receive(on: opened)
      opened.close()
      channel = nil
      pendingMutes = []
      switch outcome {
      case .ended(let end):
        return end
      case .dropped(let wasReady):
        if let ending { return ending }
        if wasReady {
          deadline = ticker.now() + Self.resumeWindow
        } else if deadline == nil {
          return ConversationEnd(reason: .unreachable, message: "The computer closed the conversation as it opened.")
        }
        start = .resume
        state = .reconnecting
        activeTool = nil
        audio.resetPlayback()
        receivedSamples = 0
        speech = nil
        guard let deadline, ticker.now() < deadline else { return ConversationEnd(reason: .connectionLost) }
        if !wasReady {
          try? await ticker.sleepUntil(min(ticker.now() + Self.retryDelay, deadline))
        }
      }
    }
  }

  /// Handles one stream's events until it ends or drops.
  private func receive(on opened: any TalkChannel) async -> Outcome {
    let watchdog = StreamWatchdog(ticker)
    let timer = Task { await watchdog.watch(opened) }
    defer { timer.cancel() }
    var wasReady = false
    do {
      for try await event in opened.events {
        watchdog.heard()
        switch event {
        case .audio(let pcm):
          if wasReady {
            audio.enqueue(pcm)
            receivedSamples += UInt64(pcm.count / 2)
          }
        case .skippedAudio(let samples):
          if wasReady {
            audio.skip(samples)
            receivedSamples += UInt64(samples)
          }
        case .message(.ready) where isEnding:
          // The stream became ready just after this device gave up on it.
          break
        case .message(.ready(let version, let server, let route)):
          guard version == remoteProtocolVersion else {
            return .ended(
              ConversationEnd(
                reason: .error, message: "The computer speaks protocol \(version), not \(remoteProtocolVersion)."))
          }
          if let assistant, assistant.profile?.id != route.profile?.id {
            return .ended(ConversationEnd(reason: .profileChanged))
          }
          assistant = route
          wasReady = true
          becomeReady(opened, server: server)
        case .message(.muted) where !wasReady:
          // The computer's mute from before this device sent its own state.
          break
        case .message(let message):
          if let end = apply(message) { return .ended(end) }
        }
      }
    } catch {
      // A failed stream is a drop like a closed one.
    }
    return .dropped(wasReady: wasReady)
  }

  private func becomeReady(_ opened: any TalkChannel, server: String) {
    channel = opened
    computerName = server
    markStarted()
    lastPlayedSent = 0
    lastPlayedAt = ticker.now()
    if state == .connecting { call?.connected() }
    state = .active(phase)
    // The device's state wins: a new conversation starts unmuted whatever the computer's session last had, and a
    // resume keeps the device's.
    pendingMutes = [isMuted]
    opened.send(.mute(isMuted))
    lastSetupSent = nil
    reportSetup(on: opened)
  }

  /// Tells the computer how this device plays and records, when that changed since it was last told.
  private func reportSetup(on channel: any TalkChannel) {
    guard let setup = audio.setup, setup != lastSetupSent else { return }
    channel.send(.audioSetup(setup))
    lastSetupSent = setup
  }

  /// Starts the conversation's time once the session is up; a session still connecting has not started it.
  private func markStarted() {
    guard startedAt == nil, phase != .connecting, phase != .reconnecting else { return }
    startedAt = wallClock()
  }

  private func apply(_ message: ServerMessage) -> ConversationEnd? {
    switch message {
    case .phase(let phase):
      if phase == .speaking, speech == nil {
        speech = SpokenCaption(start: audio.playedSamples)
      }
      self.phase = phase
      if case .active = state {
        updatePlayback(at: audio.playedSamples)
        markStarted()
      }
    case .muted(let muted):
      if let first = pendingMutes.first {
        if first == muted { pendingMutes.removeFirst() }
      } else if !isEnding, muted != isMuted {
        isMuted = muted
        call?.setMuted(muted)
      }
    case .flush:
      // A flush counts discarded samples as played. Stop the caption before that jump.
      stopCaption()
      audio.flush()
    case .transcript(let line):
      let newLine = transcript.last?.id != line.id
      transcript.record(line)
      if line.role == .user {
        // Words that arrive after a later line belong only in the transcript.
        guard transcript.last?.id == line.id else { break }
        // Speech without words yet can be the answer to this line. Keep its start for the caption.
        if speech?.line != nil { stopCaption() }
        caption = line
      } else if newLine || speech != nil {
        // The first words can arrive before the speaking phase. A final update to a cut line
        // belongs only in the transcript, not on the speaker's caption.
        if speech == nil, !line.isFinal {
          speech = SpokenCaption(start: audio.playedSamples)
        }
        if speech != nil {
          speech?.record(line)
          if newLine { caption = nil }
        } else {
          caption = line
        }
      }
    case .route(let route):
      guard route.profile?.id == assistant?.profile?.id else { return ConversationEnd(reason: .profileChanged) }
      assistant = route
    case .clear:
      transcript = []
      stopCaption()
      caption = nil
    case .tool(let name, let active):
      if active {
        activeTool = name
      } else if activeTool == name {
        activeTool = nil
      }
    case .notice(let text):
      notice = text
    case .ended(let end):
      return end
    case .ready, .ping, .chatState, .accepted, .rejected, .unknown:
      break
    }
    return nil
  }

  private func stopCaption() {
    speech = nil
    if case .active(.speaking) = state, phase != .speaking { state = .active(phase) }
  }

  /// Generation can finish seconds before the speaker does. Keep the meter on the speaker until the
  /// last sample plays, even if there are no more messages from the computer.
  private func updatePlayback(at position: UInt64) {
    let playing = speech != nil && position < receivedSamples
    let visible = phase == .listening && playing ? SessionPhase.speaking : phase
    if state != .active(visible) { state = .active(visible) }
    guard speech != nil else { return }
    if !playing, phase != .speaking, speech?.line?.isFinal != false {
      if let line = speech?.line { caption = line }
      speech = nil
    } else if let heard = speech?.advance(to: position, received: receivedSamples) {
      caption = heard
    }
  }

  private func forward(_ frame: Data) {
    guard let channel, !isMuted, !isEnding else { return }
    channel.sendAudio(frame)
  }

  /// Updates the meters and the outputs, reports a changed audio setup, and reports `played` at least every 100 ms while it changes,
  /// and once everything played.
  private func meter() async {
    while !Task.isCancelled {
      do {
        try await ticker.sleepUntil(ticker.now() + Self.meterInterval)
      } catch {
        return
      }
      let current = audio.levels
      if levels != current { levels = current }
      refreshOutputs()
      guard let channel else { continue }
      reportSetup(on: channel)
      let position = audio.playedSamples
      if speech != nil { updatePlayback(at: position) }
      let now = ticker.now()
      if position != lastPlayedSent, now - lastPlayedAt >= Self.playedInterval || audio.isPlaybackDrained {
        channel.send(.played(position))
        lastPlayedSent = position
        lastPlayedAt = now
      }
    }
  }

  private func finish(_ outcome: ConversationEnd, stoppingAudio: Bool) async {
    // The computer answers a local audio failure like a hang-up, which must not hide it. An unpairing still counts.
    let end = if let ending, ending.reason == .audioFailed, outcome.reason != .removed { ending } else { outcome }
    channel?.close()
    channel = nil
    pendingMutes = []
    activeTool = nil
    levels = .silent
    outputs = []
    output = nil
    if !isEnding {
      // Nothing may end the call again while the audio stops.
      ending = end
      call?.end(end.reason)
    }
    if stoppingAudio { await audio.stop() }
    ending = nil
    task = nil
    state = .ended(end)
  }

  /// The end a failed open leads to.
  static func end(for error: any Error) -> ConversationEnd {
    switch error {
    case PairingError.notPaired:
      ConversationEnd(reason: .notPaired)
    case let error as PairingError:
      ConversationEnd(reason: .notPaired, message: error.localizedDescription)
    case TalkError.localNetworkDenied:
      ConversationEnd(reason: .localNetworkDenied)
    case TalkError.rejected(status: 401, _):
      ConversationEnd(reason: .removed)
    case TalkError.rejected(_, let message):
      ConversationEnd(reason: .error, message: message)
    default:
      ConversationEnd(reason: .unreachable, message: error.localizedDescription)
    }
  }
}
