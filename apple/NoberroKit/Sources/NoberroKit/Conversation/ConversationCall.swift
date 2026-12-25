/// The system call that owns audio for one voice conversation, including any stream resumes.
@MainActor
public protocol ConversationCall: AnyObject {
  /// The microphone is allowed and the audio session is configured. Start the outgoing call before dialing.
  func start(muted: Bool) async throws
  /// The computer accepted the first stream.
  func connected()
  /// The microphone changed here or on the computer.
  func setMuted(_ muted: Bool)
  /// Release the call immediately on hang-up, or when the stream ends on its own.
  func end(_ reason: EndReason)
}
