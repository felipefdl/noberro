import Foundation
import Testing

@testable import NoberroKit

struct FrameCodecTests {
  @Test func `encodes type, big-endian length, and payload`() {
    let encoded = Frame.audio(Data([1, 2, 3, 4])).encoded
    #expect(encoded == Data([0x01, 0, 0, 0, 4, 1, 2, 3, 4]))
    #expect(Frame.message(Data("{}".utf8)).encoded == Data([0x02, 0, 0, 0, 2, 0x7B, 0x7D]))
  }

  @Test func `decodes frames split at any byte`() throws {
    let frames: [Frame] = [.audio(Data(repeating: 7, count: 960)), .message(Data(#"{"type":"ping"}"#.utf8))]
    let wire = frames.reduce(into: Data()) { $0.append($1.encoded) }
    for split in 1..<wire.count {
      var decoder = FrameDecoder()
      let decoded = try decoder.push(wire.prefix(split)) + decoder.push(wire.dropFirst(split))
      #expect(decoded == frames)
    }
  }

  @Test func `decodes several frames in one chunk`() throws {
    var decoder = FrameDecoder()
    let wire = Frame.audio(Data([1, 0])).encoded + Frame.audio(Data([2, 0])).encoded
    #expect(try decoder.push(wire) == [.audio(Data([1, 0])), .audio(Data([2, 0]))])
  }

  @Test func `skips an unknown frame type`() throws {
    var decoder = FrameDecoder()
    let unknown = Data([0x09, 0, 0, 0, 3, 1, 2, 3])
    #expect(try decoder.push(unknown + Frame.audio(Data([5, 0])).encoded) == [.audio(Data([5, 0]))])
  }

  @Test func `accepts the largest payload and refuses one byte more`() throws {
    var decoder = FrameDecoder()
    let largest = Frame.audio(Data(count: Frame.maxPayload)).encoded
    #expect(try decoder.push(largest).count == 1)
    var refusing = FrameDecoder()
    #expect(throws: FrameError.payloadTooLarge(Frame.maxPayload + 1)) {
      try refusing.push(Data([0x02, 0, 1, 0, 1]))
    }
  }

  @Test func `audio payloads are opaque packets of any length`() throws {
    var decoder = FrameDecoder()
    #expect(try decoder.push(Data([0x01, 0, 0, 0, 3, 1, 2, 3])) == [.audio(Data([1, 2, 3]))])
  }
}

struct MessageTests {
  static func decode(_ json: String) -> ServerMessage { ServerMessage(payload: Data(json.utf8)) }

  @Test func `encodes device messages`() throws {
    func object(_ message: DeviceMessage) throws -> NSDictionary {
      try #require(try JSONSerialization.jsonObject(with: message.payload) as? NSDictionary)
    }
    #expect(
      try object(.hello(.button("summary"), surface: .iPhone)) == [
        "type": "hello", "protocol": 5, "start": "button", "button": "summary", "surface": "iphone",
      ])
    #expect(
      try object(.hello(.chat, surface: .iPad)) == [
        "type": "hello", "protocol": 5, "start": "chat", "surface": "ipad",
      ])
    #expect(
      try object(.hello(.resume, surface: .watch)) == [
        "type": "hello", "protocol": 5, "start": "resume", "surface": "watch",
      ])
    #expect(
      try object(.hello(.talk, surface: .carPlay)) == [
        "type": "hello", "protocol": 5, "start": "talk", "surface": "carplay",
      ])
    #expect(try object(.text("Check my agents")) == ["type": "text", "text": "Check my agents"])
    #expect(try object(.reset) == ["type": "reset"])
    #expect(try object(.mute(true)) == ["type": "mute", "muted": true])
    #expect(try object(.played(123_456)) == ["type": "played", "position": 123_456])
    #expect(try object(.end) == ["type": "end"])
    let setup = AudioSetup(route: .speaker, hardwareRate: 48_000, outputRate: 44_100, input: .voiceProcessing)
    #expect(
      try object(.audioSetup(setup)) == [
        "type": "audio_setup", "route": "speaker", "hardware_rate": 48_000, "output_rate": 44_100,
        "input": "voice_processing",
      ])
    let receiver = AudioSetup(route: .receiver, hardwareRate: 48_000, outputRate: 48_000, input: .voiceProcessing)
    #expect(try object(.audioSetup(receiver))["route"] as? String == "other")
  }

  @Test func `decodes every computer message`() {
    let fields = #""profile":{"id":"coding","name":"Coding"},"buttons":[{"id":"summary","name":"Summary"}]"#
    #expect(
      Self.decode(#"{"type":"ready","protocol":5,"server":"Studio",\#(fields)}"#)
        == .ready(protocolVersion: 5, server: "Studio", assistant: .coding))
    #expect(Self.decode(#"{"type":"clear","profile":{"id":"coding","name":"Coding"}}"#) == .clear(.coding))
    #expect(Self.decode(#"{"type":"route",\#(fields)}"#) == .route(.coding))
    for reason: EndReason in [.profileChanged, .noAssistant, .unavailable, .buttonUnavailable] {
      #expect(
        Self.decode(#"{"type":"ended","reason":"\#(reason.rawValue)"}"#) == .ended(ConversationEnd(reason: reason)))
    }
    #expect(Self.decode(#"{"type":"chat_state","busy":true}"#) == .chatState(busy: true, error: nil))
    #expect(
      Self.decode(#"{"type":"chat_state","busy":false,"error":"No provider"}"#)
        == .chatState(busy: false, error: "No provider"))
    #expect(Self.decode(#"{"type":"accepted"}"#) == .accepted)
    #expect(Self.decode(#"{"type":"rejected","message":"Busy"}"#) == .rejected("Busy"))
    #expect(Self.decode(#"{"type":"phase","phase":"thinking"}"#) == .phase(.thinking))
    #expect(Self.decode(#"{"type":"muted","muted":false}"#) == .muted(false))
    #expect(Self.decode(#"{"type":"flush"}"#) == .flush)
    #expect(
      Self.decode(#"{"type":"transcript","id":7,"role":"assistant","text":"Hi","final":false}"#)
        == .transcript(TranscriptLine(id: 7, role: .assistant, text: "Hi", isFinal: false)))
    #expect(
      Self.decode(#"{"type":"tool","name":"Checking agents","active":true}"#)
        == .tool(name: "Checking agents", active: true))
    #expect(Self.decode(#"{"type":"notice","text":"Provider reconnected"}"#) == .notice("Provider reconnected"))
    #expect(Self.decode(#"{"type":"ping"}"#) == .ping)
    #expect(
      Self.decode(#"{"type":"ended","reason":"error","message":"no provider"}"#)
        == .ended(ConversationEnd(reason: .error, message: "no provider")))
    #expect(Self.decode(#"{"type":"ended","reason":"replaced"}"#) == .ended(ConversationEnd(reason: .replaced)))
  }

  @Test func `unknown types and shapes are skipped`() {
    #expect(Self.decode(#"{"type":"weather"}"#) == .unknown)
    #expect(Self.decode(#"{"type":"phase","phase":"dreaming"}"#) == .unknown)
    #expect(Self.decode(#"{"type":"chat_state"}"#) == .unknown)
    #expect(Self.decode(#"{"type":"rejected"}"#) == .unknown)
    #expect(Self.decode("not json") == .unknown)
  }

  @Test func `an unknown end reason reads as an error`() {
    #expect(Self.decode(#"{"type":"ended","reason":"microphoneDenied"}"#) == .ended(ConversationEnd(reason: .error)))
  }
}
