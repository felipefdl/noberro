#if os(iOS) || os(watchOS)
  import AVFAudio
  import Foundation
  import Synchronization

  /// Turns microphone buffers at the hardware's format into 20 ms frames of 24 kHz mono PCM16. Runs on the tap's
  /// thread.
  final class MicrophoneCapture: Sendable {
    static let frameSamples = 480

    private let output: AsyncStream<Data>.Continuation
    private let state: Mutex<State>

    #if os(watchOS)
      /// Yields once, when the microphone delivers its first whole frame, silent or not.
      let firstFrame: AsyncStream<Void>
      private let firstFrameArrived: AsyncStream<Void>.Continuation
      private let hasFrame = Atomic(false)
    #endif

    private struct State {
      var converter: AVAudioConverter
      var pending: [Int16] = []
      var level: Float = 0
    }

    /// 24 kHz mono PCM16, the wire format.
    static let wireFormat = AVAudioFormat(
      commonFormat: .pcmFormatInt16, sampleRate: Double(PlaybackQueue.sampleRate), channels: 1, interleaved: true)

    init(inputFormat: AVAudioFormat, output: AsyncStream<Data>.Continuation) throws(AudioError) {
      guard let wireFormat = Self.wireFormat, let converter = AVAudioConverter(from: inputFormat, to: wireFormat)
      else { throw .unsupportedFormat }
      converter.downmix = true
      self.output = output
      state = Mutex(State(converter: converter))
      #if os(watchOS)
        (firstFrame, firstFrameArrived) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingOldest(1))
      #endif
    }

    /// The microphone level of the last buffer, 0...1.
    var level: Float { state.withLock { $0.level } }

    func process(_ buffer: AVReadOnlyAudioPCMBuffer) {
      let input = AVAudioPCMBuffer(copying: buffer)
      let frames = state.withLock { state in
        guard let converted = Self.convert(input, with: state.converter) else { return [Data]() }
        state.pending.append(contentsOf: converted)
        state.level = AudioLevels.normalized(rms: Self.rms(converted))
        var frames: [Data] = []
        while state.pending.count >= Self.frameSamples {
          frames.append(Self.littleEndian(state.pending[0..<Self.frameSamples]))
          state.pending.removeFirst(Self.frameSamples)
        }
        return frames
      }
      for frame in frames {
        output.yield(frame)
      }
      #if os(watchOS)
        if !frames.isEmpty, !hasFrame.exchange(true, ordering: .relaxed) {
          firstFrameArrived.yield()
          firstFrameArrived.finish()
        }
      #endif
    }

    private static func convert(_ input: AVAudioPCMBuffer, with converter: AVAudioConverter) -> [Int16]? {
      let ratio = converter.outputFormat.sampleRate / input.format.sampleRate
      let capacity = AVAudioFrameCount((Double(input.frameLength) * ratio).rounded(.up)) + 32
      guard let converted = AVAudioPCMBuffer(pcmFormat: converter.outputFormat, frameCapacity: capacity) else {
        return nil
      }
      var supplied = false
      var error: NSError?
      let status = converter.convert(to: converted, error: &error) { _, status in
        defer { supplied = true }
        status.pointee = supplied ? .noDataNow : .haveData
        return supplied ? nil : input
      }
      guard status != .error, let channel = converted.int16ChannelData else { return nil }
      return Array(UnsafeBufferPointer(start: channel[0], count: Int(converted.frameLength)))
    }

    private static func rms(_ samples: [Int16]) -> Float {
      guard !samples.isEmpty else { return 0 }
      let sum = samples.reduce(Float(0)) { total, sample in
        let value = Float(sample) / 32_768
        return total + value * value
      }
      return (sum / Float(samples.count)).squareRoot()
    }

    private static func littleEndian(_ samples: ArraySlice<Int16>) -> Data {
      var data = Data(capacity: samples.count * 2)
      for sample in samples {
        withUnsafeBytes(of: sample.littleEndian) { data.append(contentsOf: $0) }
      }
      return data
    }
  }
#endif
