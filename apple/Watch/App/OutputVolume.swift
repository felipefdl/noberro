import AVFAudio
import Observation

/// Counts changes of the audio session's output volume, which the Digital Crown changes through the system's volume
/// control, so the talk screen can show the control while the crown turns.
@MainActor
@Observable
final class OutputVolume {
  /// How many times the output volume has changed since observing began.
  private(set) var changes = 0

  @ObservationIgnored private var observation: NSKeyValueObservation?

  func observe() {
    guard observation == nil else { return }
    observation = AVAudioSession.sharedInstance().observe(\.outputVolume, options: [.new]) { [weak self] _, _ in
      Task { @MainActor in self?.changes += 1 }
    }
  }

  func stop() {
    observation?.invalidate()
    observation = nil
  }
}
