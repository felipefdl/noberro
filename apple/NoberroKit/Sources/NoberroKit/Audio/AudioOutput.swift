/// An output a conversation can play on: the iPhone's speaker or receiver, or a device such as a Bluetooth headset,
/// a wired headset, or a car.
public struct AudioOutput: Identifiable, Equatable, Hashable, Sendable {
  /// `speaker` and `receiver` for the iPhone's own; the port's identifier for a device.
  public var id: String
  public var kind: AudioRoute
  /// The device's own name, or "Speaker" and "iPhone" for the iPhone's own.
  public var name: String

  public init(id: String, kind: AudioRoute, name: String) {
    self.id = id
    self.kind = kind
    self.name = name
  }

  /// The iPhone's speaker.
  public static let speaker = AudioOutput(id: "speaker", kind: .speaker, name: "Speaker")
  /// The iPhone's receiver, the earpiece.
  public static let receiver = AudioOutput(id: "receiver", kind: .receiver, name: "iPhone")

  /// The iPhone's own speaker or receiver.
  public var isBuiltIn: Bool { kind == .speaker || kind == .receiver }
}
