import Foundation

/// Where the assistant's voice plays.
public enum AudioRoute: String, Sendable, Equatable {
  /// The device's own speaker.
  case speaker
  /// Bluetooth hands-free (headset) audio.
  case bluetoothHFP = "bluetooth_hfp"
  /// Bluetooth stereo audio, played while the device's own microphone records.
  case bluetoothA2DP = "bluetooth_a2dp"
  /// Wired headphones.
  case wired
  /// A car through CarPlay.
  case carPlay = "carplay"
  /// Anything else: the iPhone's receiver, line out, USB, HDMI, Bluetooth LE.
  case other
}

/// How the engine takes the microphone. Each mode falls back to the next when it cannot start.
public enum AudioInputMode: String, Sendable, Equatable {
  /// Echo cancellation, noise suppression, and gain from the system.
  case voiceProcessing
  /// The microphone as it is, where voice processing is unavailable.
  case plain
  /// Playback only, where there is no microphone, as in a simulator without audio input.
  case none

  var fallback: AudioInputMode? {
    switch self {
    case .voiceProcessing: .plain
    case .plain: AudioInputMode.none
    case .none: nil
    }
  }

  /// Its name in `audio_setup`.
  var wireName: String {
    switch self {
    case .voiceProcessing: "voice_processing"
    case .plain: "plain"
    case .none: "none"
    }
  }
}

/// How the device plays and records, as it reports it to the computer.
public struct AudioSetup: Equatable, Sendable {
  public var route: AudioRoute
  /// The audio hardware's sample rate, in Hz.
  public var hardwareRate: Double
  /// The output node's sample rate, in Hz.
  public var outputRate: Double
  public var input: AudioInputMode

  public init(route: AudioRoute, hardwareRate: Double, outputRate: Double, input: AudioInputMode) {
    self.route = route
    self.hardwareRate = hardwareRate
    self.outputRate = outputRate
    self.input = input
  }
}
