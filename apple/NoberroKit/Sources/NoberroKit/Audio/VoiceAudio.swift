#if os(iOS) || os(watchOS)
  import AVFAudio
  import Foundation
  import os

  #if os(iOS)
    import UIKit
  #endif

  /// Why the audio system could not start.
  public enum AudioError: Error, Equatable, LocalizedError {
    case unsupportedFormat
    case noMicrophone
    case engine(String)

    public var errorDescription: String? {
      switch self {
      case .unsupportedFormat: "The audio format is not supported on this device."
      case .noMicrophone:
        #if os(watchOS)
          "Mic didn't start. Keep Noberro open and try again."
        #else
          "No microphone is available."
        #endif
      case .engine(let message): "Audio could not start: \(message)"
      }
    }
  }

  /// The device's audio for a conversation: the microphone through the system's voice processing (echo
  /// cancellation, noise suppression, gain) and the assistant's voice through a small jitter cushion.
  ///
  /// The audio session is play-and-record, so it works on the built-in speaker, Bluetooth, and CarPlay: in video chat
  /// mode, the system's speakerphone mode, while an iPhone plays on its speaker, and in voice chat mode otherwise.
  /// On an iPhone the voice plays on the speaker unless the person chooses the receiver or a device from `outputs`, and
  /// moves to the receiver while the phone is held to the ear, where the system turns the screen off
  /// (`SpeakerPreference`). A route or configuration change rebuilds the engine and keeps the queued voice; an
  /// interruption pauses it and the end of the interruption resumes it; a media services reset sets everything up
  /// again. A watch waits for the first microphone frame before connecting, retrying without voice processing if
  /// needed. `setup` reports how the device plays and records after a start or a route change.
  @MainActor
  public final class VoiceAudio: ConversationAudio {
    private static let log = Logger(subsystem: "git.felipefdl.noberro", category: "audio")
    private static let playbackFormat = AVAudioFormat(
      standardFormatWithSampleRate: Double(PlaybackQueue.sampleRate), channels: 1)

    private let systemManaged: Bool
    private let playback = PlaybackBuffer()
    private var engine: AVAudioEngine?
    private var capture: MicrophoneCapture?
    private var frames: AsyncStream<Data>.Continuation?
    private var messageTokens: [NotificationCenter.ObservationToken] = []
    private var observers: [any NSObjectProtocol] = []
    private var restartTask: Task<Void, Never>?
    private var isRunning = false
    private var isInterrupted = false
    private var inputMode = AudioInputMode.none
    private var speaker = SpeakerPreference()
    /// The session's options include `.defaultToSpeaker`. Off while the voice is on the receiver for the ear: with it,
    /// removing the speaker override leaves the voice on the speaker.
    private var defaultsToSpeaker = true
    #if os(iOS)
      // AVAudioSession lists inputs but not available outputs. Only phone hardware has a receiver.
      private static let builtInOutputs: [AudioOutput] =
        UIDevice.current.userInterfaceIdiom == .phone ? [.speaker, .receiver] : [.speaker]
      /// Follows the proximity sensor while audio runs, and after it stops until the sensor reads far.
      private var proximityToken: NotificationCenter.ObservationToken?
    #endif
    public private(set) var setup: AudioSetup?
    public private(set) var outputs: [AudioOutput] = []
    public private(set) var currentOutput: AudioOutput?
    /// How much louder than the system volume the assistant's voice plays. Off by default, which leaves the voice
    /// untouched; a change applies at once, mid-conversation too. The meters are not affected.
    public var boost = VoiceBoost.off {
      didSet { playback.setBoost(boost) }
    }

    #if os(watchOS)
      /// A restart failed after the conversation had already connected.
      public var onMicrophoneFailure: (@MainActor (AudioError) -> Void)?

      #if targetEnvironment(simulator) && DEBUG
        /// The Watch simulator has no microphone for playback and navigation tests.
        public var allowPlaybackOnlyForTesting = false
      #endif

      public init() {
        systemManaged = false
      }
    #else
      /// With system-managed calls, `start()` prepares the session and only `setCallAudioActive(true)` starts audio.
      public init(systemManaged: Bool = false) {
        self.systemManaged = systemManaged
      }
    #endif

    public func requestPermission() async -> Bool {
      switch AVAudioApplication.shared.recordPermission {
      case .granted: true
      case .undetermined: await AVAudioApplication.requestRecordPermission()
      default: false
      }
    }

    public func start() async throws -> AsyncStream<Data> {
      let (stream, continuation) = AsyncStream.makeStream(of: Data.self, bufferingPolicy: .bufferingNewest(50))
      frames = continuation
      speaker = SpeakerPreference()
      do {
        try configureSession()
        if !systemManaged {
          try await AVAudioSession.sharedInstance().activate(options: [])
          try await startActivatedEngine()
          audioStarted()
        }
      } catch {
        await stop()
        throw (error as? AudioError) ?? .engine(error.localizedDescription)
      }
      return stream
    }

    #if os(iOS)
      /// Pausing a call keeps its microphone stream and queued voice until the system grants audio again.
      public func setCallAudioActive(_ active: Bool) throws {
        guard systemManaged, frames != nil, active != isRunning else { return }
        guard active else {
          pauseAudio()
          return
        }
        // Media services may have reset while the call was inactive.
        try configureSession()
        try startEngine()
        audioStarted()
      }
    #endif

    private func audioStarted() {
      isRunning = true
      refreshOutputs()
      routeOutput(after: .start)
      observe()
      #if os(iOS)
        watchProximity()
      #endif
      refreshSetup()
      refreshOutputs()
    }

    private func pauseAudio() {
      isRunning = false
      isInterrupted = false
      restartTask?.cancel()
      restartTask = nil
      tearDownEngine()
      for token in messageTokens { NotificationCenter.default.removeObserver(token) }
      messageTokens.removeAll()
      for observer in observers { NotificationCenter.default.removeObserver(observer) }
      observers.removeAll()
      #if os(iOS)
        stopWatchingProximity()
      #endif
      setup = nil
      outputs = []
      currentOutput = nil
    }

    public func stop() async {
      pauseAudio()
      defaultsToSpeaker = true
      frames?.finish()
      frames = nil
      playback.reset()
      guard !systemManaged else { return }
      do {
        try await AVAudioSession.sharedInstance().deactivate(options: [.notifyOthersOnDeactivation])
      } catch {
        Self.log.error("deactivating the audio session failed: \(error.localizedDescription)")
      }
    }

    public func enqueue(_ pcm: Data) { playback.enqueue(pcm) }
    public func skip(_ samples: Int) { playback.skip(samples) }
    public func flush() { playback.flush() }
    public func resetPlayback() { playback.reset() }
    public var playedSamples: UInt64 { playback.position }
    public var isPlaybackDrained: Bool { playback.isDrained }
    public var levels: AudioLevels {
      AudioLevels(input: isRunning ? capture?.level ?? 0 : 0, output: isRunning ? playback.level : 0)
    }

    // MARK: Session

    private func configureSession() throws {
      let session = AVAudioSession.sharedInstance()
      // On iPhone the mode owns the route: video chat is the system's speakerphone mode, with voice processing
      // tuned for the speaker, and voice chat is its receiver mode.
      #if os(iOS)
        let mode: AVAudioSession.Mode = defaultsToSpeaker ? .videoChat : .voiceChat
        let options: AVAudioSession.CategoryOptions =
          defaultsToSpeaker ? [.allowBluetoothHFP, .defaultToSpeaker] : [.allowBluetoothHFP]
      #else
        let mode = AVAudioSession.Mode.voiceChat
        let options: AVAudioSession.CategoryOptions = [.allowBluetoothHFP]
      #endif
      guard session.category != .playAndRecord || session.mode != mode || session.categoryOptions != options
      else { return }
      try session.setCategory(.playAndRecord, mode: mode, options: options)
    }

    /// Reads the route and formats, and logs a change.
    private func refreshSetup() {
      guard isRunning, let engine else { return }
      let session = AVAudioSession.sharedInstance()
      let current = AudioSetup(
        route: Self.route(session.currentRoute), hardwareRate: session.sampleRate,
        outputRate: engine.outputNode.outputFormat(forBus: 0).sampleRate, input: inputMode)
      guard current != setup else { return }
      setup = current
      let route = current.route.rawValue
      let input = current.input.rawValue
      // The ports with their channel counts and the engine's own channel count tell a voice that plays on one
      // speaker of a pair from one on the wrong route.
      let ports = session.currentRoute.outputs
        .map { "\($0.portType.rawValue) x\($0.channels?.count ?? 0)" }
        .joined(separator: ", ")
      let channels = engine.outputNode.outputFormat(forBus: 0).channelCount
      Self.log.notice(
        """
        audio \(route, privacy: .public), \(current.hardwareRate)/\(current.outputRate) Hz, \(input, privacy: .public), \
        mode \(session.mode.rawValue, privacy: .public), ports \(ports, privacy: .public), \
        engine channels \(channels)
        """
      )
    }

    private static func route(_ route: AVAudioSessionRouteDescription) -> AudioRoute {
      switch route.outputs.first?.portType {
      case .builtInSpeaker: .speaker
      case .builtInReceiver: .receiver
      case .bluetoothHFP: .bluetoothHFP
      case .bluetoothA2DP: .bluetoothA2DP
      case .headphones: .wired
      case .carAudio: .carPlay
      default: .other
      }
    }

    public func select(_ output: AudioOutput) {
      #if os(iOS)
        guard isRunning else { return }
        Self.log.notice("choosing \(output.kind.rawValue, privacy: .public)")
        let session = AVAudioSession.sharedInstance()
        let inputs = session.availableInputs ?? []
        // A call's route follows its input: the built-in microphone for the iPhone's own outputs, the device's own
        // for a device.
        let input =
          output.isBuiltIn
          ? inputs.first { $0.portType == .builtInMic } : inputs.first { $0.uid == output.id }
        switch output.kind {
        case .speaker: speaker.choice = .speaker
        case .receiver: speaker.choice = .receiver
        default: speaker.choice = .external
        }
        do {
          if !output.isBuiltIn {
            // A speaker override would keep the voice on the speaker whatever the input.
            defaultsToSpeaker = true
            try configureSession()
            try session.overrideOutputAudioPort(.none)
          }
          try session.setPreferredInput(input)
        } catch {
          Self.log.error("choosing \(output.kind.rawValue, privacy: .public) failed: \(error.localizedDescription)")
        }
        refreshOutputs()
        routeOutput(after: .choice)
        refreshOutputs()
      #endif
    }

    /// Reads the outputs to choose from and the one in use.
    private func refreshOutputs() {
      #if os(iOS)
        guard isRunning else { return }
        let session = AVAudioSession.sharedInstance()
        let devices = (session.availableInputs ?? []).compactMap(Self.device)
        let route = session.currentRoute
        let current: AudioOutput
        switch Self.route(route) {
        case .speaker: current = .speaker
        case .receiver: current = .receiver
        case let kind:
          let ports = Set(route.inputs.map(\.uid) + route.outputs.map(\.uid))
          current =
            devices.first { ports.contains($0.id) }
            ?? AudioOutput(
              id: route.outputs.first?.uid ?? kind.rawValue, kind: kind, name: route.outputs.first?.portName ?? "")
        }
        var available = Self.builtInOutputs + devices
        if !available.contains(current) { available.append(current) }
        speaker.hasDevices = !devices.isEmpty
        if outputs != available { outputs = available }
        if currentOutput != current { currentOutput = current }
      #endif
    }

    #if os(iOS)
      /// A device a conversation can choose by its input port; nil for the iPhone's own microphone.
      private static func device(_ port: AVAudioSessionPortDescription) -> AudioOutput? {
        let kind: AudioRoute
        switch port.portType {
        case .builtInMic: return nil
        case .bluetoothHFP: kind = .bluetoothHFP
        case .headsetMic: kind = .wired
        case .carAudio: kind = .carPlay
        default: kind = .other
        }
        return AudioOutput(id: port.uid, kind: kind, name: port.portName)
      }
    #endif

    /// Moves the voice between the speaker and the receiver where `SpeakerPreference` says so. iPhone only: a watch
    /// has no receiver.
    /// - Parameter reason: The route change's reason, for the log.
    private func routeOutput(after event: SpeakerPreference.Event, reason: UInt? = nil) {
      #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        let output = Self.route(session.currentRoute)
        guard let move = speaker.move(on: output, after: event) else {
          if let wanted = speaker.wanted(on: output) {
            Self.log.notice(
              """
              leaving the voice on the \(output.rawValue, privacy: .public) after \
              \(String(describing: event), privacy: .public) (reason \(reason.map(String.init) ?? "none", privacy: .public)): \
              moves to the \(wanted == .speaker ? "speaker" : "receiver", privacy: .public) did not hold
              """)
          }
          return
        }
        defaultsToSpeaker = move == .speaker
        do {
          try configureSession()
          try session.overrideOutputAudioPort(move == .speaker ? .speaker : .none)
        } catch {
          let target = move == .speaker ? "speaker" : "receiver"
          Self.log.error("moving the voice to the \(target, privacy: .public) failed: \(error.localizedDescription)")
        }
      #endif
    }

    #if os(iOS)
      /// Turns the proximity sensor on: the phone at the ear moves the voice to the receiver.
      private func watchProximity() {
        let device = UIDevice.current
        device.isProximityMonitoringEnabled = true
        if proximityToken == nil {
          proximityToken = NotificationCenter.default.addObserver(of: device, for: .proximityStateDidChange) {
            [weak self] _ in
            self?.proximityChanged()
          }
        }
        if device.proximityState != speaker.isNear { proximityChanged() }
      }

      private func proximityChanged() {
        let isNear = UIDevice.current.proximityState
        if isRunning {
          routeOutput(after: isNear ? .near : .far)
        } else if !isNear {
          stopWatchingProximity()
        }
      }

      /// Turns the proximity sensor off, once it reads far: turned off while near, its state stays near.
      private func stopWatchingProximity() {
        let device = UIDevice.current
        guard !device.proximityState else { return }
        device.isProximityMonitoringEnabled = false
        if let proximityToken { NotificationCenter.default.removeObserver(proximityToken) }
        proximityToken = nil
      }
    #endif

    /// Why the route changed, from a route change's reason.
    private nonisolated static func cause(_ reason: UInt?) -> SpeakerPreference.Event {
      switch reason.flatMap(AVAudioSession.RouteChangeReason.init(rawValue:)) {
      case .newDeviceAvailable, .oldDeviceUnavailable: .deviceChange
      default: .routeChange
      }
    }

    private func observe() {
      let center = NotificationCenter.default
      let session = AVAudioSession.sharedInstance()
      messageTokens = [
        center.addObserver(of: session, for: .didBecomeInactive) { [weak self] message in
          if case .systemInterruption = message.deactivationResult { self?.interrupted() }
        },
        center.addObserver(of: session, for: .resumptionRecommendation) { [weak self] _ in
          self?.resume()
        },
      ]
      observers = [
        center.addObserver(forName: .AVAudioEngineConfigurationChange, object: nil, queue: .main) { [weak self] _ in
          MainActor.assumeIsolated { self?.configurationChanged() }
        },
        center.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) {
          [weak self] notification in
          let reason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
          MainActor.assumeIsolated {
            guard let self, self.isRunning else { return }
            self.refreshOutputs()
            self.routeOutput(after: Self.cause(reason), reason: reason)
            self.refreshSetup()
          }
        },
        center.addObserver(forName: AVAudioSession.mediaServicesWereLostNotification, object: nil, queue: .main) {
          [weak self] _ in
          MainActor.assumeIsolated {
            self?.restartTask?.cancel()
            self?.tearDownEngine()
          }
        },
        center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main) {
          [weak self] _ in
          MainActor.assumeIsolated { self?.mediaServicesReset() }
        },
      ]
    }

    private func interrupted() {
      guard isRunning else { return }
      if systemManaged {
        pauseAudio()
        return
      }
      restartTask?.cancel()
      isInterrupted = true
      tearDownEngine()
    }

    /// Standalone audio resumes regardless of the recommendation. Calls wait for the next system activation.
    private func resume() {
      guard isRunning, isInterrupted else { return }
      scheduleRestart(configuringSession: false)
    }

    /// The engine stops itself when the hardware configuration changes, such as on a new route. A notice while it
    /// still runs comes from its own setup and needs nothing.
    private func configurationChanged() {
      guard isRunning, !isInterrupted, let engine, !engine.isRunning else { return }
      #if os(watchOS)
        // Changing input modes can post this notification during the first-frame wait.
        guard restartTask == nil else { return }
      #endif
      scheduleRestart(configuringSession: false)
    }

    private func mediaServicesReset() {
      guard isRunning else { return }
      scheduleRestart(configuringSession: true)
    }

    private func scheduleRestart(configuringSession: Bool) {
      restartTask?.cancel()
      restartTask = Task {
        await restart(configuringSession: configuringSession)
        if !Task.isCancelled { restartTask = nil }
      }
    }

    private func restart(configuringSession: Bool) async {
      guard isRunning, !Task.isCancelled else { return }
      tearDownEngine()
      do {
        if configuringSession { try configureSession() }
        if !systemManaged {
          try await AVAudioSession.sharedInstance().activate(options: [])
          guard isRunning, !Task.isCancelled else { return }
        }
        try await startActivatedEngine()
        guard isRunning, !Task.isCancelled else { return }
        isInterrupted = false
        refreshOutputs()
        routeOutput(after: .rebuild)
        refreshSetup()
        refreshOutputs()
      } catch {
        guard !Task.isCancelled else { return }
        Self.log.error("restarting audio failed: \(error.localizedDescription)")
        #if os(watchOS)
          pauseAudio()
          onMicrophoneFailure?((error as? AudioError) ?? .engine(error.localizedDescription))
        #endif
      }
    }

    // MARK: Engine

    private func startActivatedEngine() async throws {
      #if os(watchOS)
        guard let frames else { throw CancellationError() }
        do {
          let mode = try await MicrophoneStartup.start(
            begin: { mode in
              // Voice chat restricts available routes. A plain tap can use the default recording mode.
              let session = AVAudioSession.sharedInstance()
              let desired: AVAudioSession.Mode = mode == .voiceProcessing ? .voiceChat : .default
              if session.mode != desired { try session.setMode(desired) }
              try self.buildEngine(frames: frames, input: mode)
              guard let capture = self.capture else { throw AudioError.noMicrophone }
              return capture.firstFrame
            },
            tearDown: tearDownEngine)
          try Task.checkCancellation()
          guard engine?.isRunning == true else { throw AudioError.noMicrophone }
          inputMode = mode
        } catch {
          try Task.checkCancellation()
          #if targetEnvironment(simulator) && DEBUG
            if allowPlaybackOnlyForTesting {
              tearDownEngine()
              try buildEngine(frames: frames, input: .none)
              inputMode = .none
              return
            }
          #endif
          Self.log.error("watch microphone failed: \(error.localizedDescription)")
          throw AudioError.noMicrophone
        }
      #else
        try startEngine()
      #endif
    }

    #if os(iOS)
      private func startEngine() throws {
        guard let frames else { return }
        var mode = AudioInputMode.voiceProcessing
        while true {
          do {
            try buildEngine(frames: frames, input: mode)
            inputMode = mode
            return
          } catch {
            tearDownEngine()
            guard let fallback = mode.fallback else { throw error }
            Self.log.notice(
              "audio input \(mode.rawValue) failed, trying \(fallback.rawValue): \(error.localizedDescription)")
            mode = fallback
          }
        }
      }
    #endif

    private func buildEngine(frames: AsyncStream<Data>.Continuation, input mode: AudioInputMode) throws {
      guard let playbackFormat = Self.playbackFormat else { throw AudioError.unsupportedFormat }
      let engine = AVAudioEngine()
      self.engine = engine
      if mode != .none {
        // Voice processing raises an exception rather than an error on a missing input, so check first.
        guard AVAudioSession.sharedInstance().isInputAvailable else { throw AudioError.noMicrophone }
        let input = engine.inputNode
        guard Self.isUsable(input.inputFormat(forBus: 0)) else { throw AudioError.noMicrophone }
        if mode == .voiceProcessing {
          try input.setVoiceProcessingEnabled(true)
        }
        let inputFormat = input.outputFormat(forBus: 0)
        guard Self.isUsable(inputFormat) else { throw AudioError.noMicrophone }
        let capture = try MicrophoneCapture(inputFormat: inputFormat, output: frames)
        try input.installAudioTap(onBus: 0, bufferSize: 1_024, format: inputFormat) { buffer, _ in
          capture.process(buffer)
        }
        self.capture = capture
      }
      let source = AVAudioSourceNode(format: playbackFormat, renderBlock: Self.renderBlock(playback))
      engine.attach(source)
      try engine.connectNode(source, to: engine.mainMixerNode, format: playbackFormat)
      engine.prepare()
      try engine.start()
    }

    private static func isUsable(_ format: AVAudioFormat) -> Bool {
      format.sampleRate > 0 && format.channelCount > 0
    }

    private func tearDownEngine() {
      guard let engine else { return }
      if capture != nil {
        engine.inputNode.removeTap(onBus: 0)
      }
      engine.stop()
      self.engine = nil
      capture = nil
    }

    /// Built outside the main actor: the render thread calls it.
    private nonisolated static func renderBlock(_ playback: PlaybackBuffer) -> AVAudioSourceNodeRenderBlock {
      { isSilence, _, frameCount, audioBufferList in
        let buffers = UnsafeMutableAudioBufferListPointer(audioBufferList)
        guard let first = buffers.first, let data = first.mData else { return noErr }
        let samples = UnsafeMutableBufferPointer(
          start: data.assumingMemoryBound(to: Float.self), count: Int(frameCount))
        playback.render(into: samples)
        isSilence.pointee = false
        return noErr
      }
    }
  }
#endif
