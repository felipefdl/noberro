import Foundation
import Synchronization

/// One `POST /v1/talk` stream on URLSession: a streamed request body for the device's frames and a streaming
/// response for the computer's. URLSession negotiates HTTP/2 (the listener offers only `h2`), which carries both
/// directions at once. Each voice stream, including a resume, starts a fresh Opus encoder and decoder.
final class TalkStream: NSObject, TalkChannel, URLSessionDataDelegate, Sendable {
  let route: ConnectionRoute?
  let events: AsyncThrowingStream<TalkEvent, any Error>
  private let continuation: AsyncThrowingStream<TalkEvent, any Error>.Continuation
  private let challenges: TLSChallengeHandler
  private let writer: BodyWriter
  /// The read end of the request body, handed to URLSession once. Streams are not Sendable; this one is only
  /// touched in `urlSession(_:task:needNewBodyStream:)`, guarded by `bodyHandedOut`.
  private nonisolated(unsafe) let body: InputStream
  private let bodyHandedOut = Mutex(false)
  private let state: Mutex<State>

  private struct State {
    var phase = Phase.starting
    var frames = FrameDecoder()
    let audio: OpusDecoder?
    var connection: Connection?
  }

  private struct Connection {
    let task: URLSessionUploadTask
    let directSession: URLSession?
    let route: PairedRoute
  }

  private enum Phase {
    case starting
    case waiting(CheckedContinuation<Void, any Error>)
    case open
    /// An error status: the body is collected for its message while the opener keeps waiting.
    case rejected(status: Int, body: Data, waiter: CheckedContinuation<Void, any Error>)
    case closed(any Error)
  }

  private init(route: PairedRoute, hello: HelloStart) throws(OpusError) {
    self.route = route.kind
    (events, continuation) = AsyncThrowingStream.makeStream(of: TalkEvent.self, throwing: (any Error).self)
    challenges = TLSChallengeHandler(trust: .anchored(route.credentials))
    var input: InputStream?
    var output: OutputStream?
    // A small buffer, so little microphone audio waits where the writer cannot drop it.
    Stream.getBoundStreams(withBufferSize: BodyWriter.bufferSize, inputStream: &input, outputStream: &output)
    guard let input, let output else {
      fatalError("Foundation failed to create a bound stream pair")
    }
    body = input
    state = Mutex(State(audio: hello == .chat ? nil : try OpusDecoder()))
    writer = BodyWriter(output: output, encoder: hello == .chat ? nil : try OpusEncoder())
    super.init()
  }

  /// Opens the stream with `hello` as its first frame and returns once the computer answered `200`. The hello
  /// goes with the request, so neither side waits on the other before the response headers.
  static func open(
    url: URL, hello: HelloStart, surface: StreamSurface, timeout: Duration, route: PairedRoute
  ) async throws -> TalkStream {
    let stream = try TalkStream(route: route, hello: hello)
    stream.send(.hello(hello, surface: surface))
    try await stream.start(url: url, timeout: timeout, route: route)
    return stream
  }

  private func start(url: URL, timeout: Duration, route: PairedRoute) async throws {
    // The server pings every 5 s, so a stream idle this long is gone; the conversation's own watchdog acts sooner.
    var request = URLRequest(url: url, timeoutInterval: 30)
    request.httpMethod = "POST"
    request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
    let connection: Connection
    if let session = route.session {
      let task = session.uploadTask(withStreamedRequest: request)
      task.delegate = self
      connection = Connection(task: task, directSession: nil, route: route)
    } else {
      let session = URLSession(
        configuration: .noberro(requestTimeout: request.timeoutInterval), delegate: self, delegateQueue: nil)
      let task = session.uploadTask(withStreamedRequest: request)
      connection = Connection(task: task, directSession: session, route: route)
    }
    state.withLock { $0.connection = connection }

    let timer = Task { [weak self] in
      try await Task.sleep(for: timeout)
      self?.shutdown(TalkError.timedOut, invalidateRoute: true)
    }
    defer { timer.cancel() }

    try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { (waiter: CheckedContinuation<Void, any Error>) in
        let failure: (any Error)? = state.withLock {
          if case .closed(let error) = $0.phase { return error }
          $0.phase = .waiting(waiter)
          return nil
        }
        if let failure {
          waiter.resume(throwing: failure)
        } else {
          connection.task.resume()
        }
      }
    } onCancel: {
      shutdown(CancellationError())
    }
  }

  // MARK: TalkChannel

  func send(_ message: DeviceMessage) {
    writer.write(Frame.message(message.payload).encoded)
  }

  func sendAudio(_ pcm: Data) {
    writer.writeAudio(pcm)
  }

  /// What happened to the microphone audio so far.
  var uplink: UplinkStatistics { writer.statistics }

  func close() {
    shutdown(nil)
  }

  /// Ends everything once: the waiting opener, the event stream, the body writer, and the URLSession task.
  private func shutdown(_ error: (any Error)?, invalidateRoute: Bool = false) {
    let failure = error ?? TalkError.unreachable("The stream closed.")
    let closing = state.withLock { state -> (Phase, Connection)? in
      guard let connection = state.connection else { return nil }
      // The opening timer can race the response that resumed the opener.
      if case .open = state.phase, error as? TalkError == .timedOut { return nil }
      let phase = state.phase
      state.phase = .closed(failure)
      state.connection = nil
      return (phase, connection)
    }
    guard let (phase, connection) = closing else { return }
    if case .rejected(_, _, let waiter) = phase {
      connection.route.clearMiss()
      waiter.resume(throwing: failure)
    } else {
      if invalidateRoute { connection.route.invalidate() }
      if case .waiting(let waiter) = phase { waiter.resume(throwing: failure) }
    }
    continuation.finish(throwing: error)
    writer.finish()
    withExtendedLifetime(connection.route) {
      connection.task.cancel()
      connection.directSession?.invalidateAndCancel()
    }
  }

  // MARK: URLSession delegate

  func urlSession(
    _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
    newRequest request: URLRequest
  ) async -> URLRequest? {
    nil
  }

  func urlSession(
    _ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge
  ) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
    let answer = challenges.respond(to: challenge)
    if answer.0 == .cancelAuthenticationChallenge {
      // Cancelling the challenge alone leaves the stream waiting for its timeout.
      shutdown(TalkError.untrustedComputer, invalidateRoute: true)
    }
    return answer
  }

  func urlSession(
    _ session: URLSession, task: URLSessionTask,
    needNewBodyStream completionHandler: @escaping @Sendable (InputStream?) -> Void
  ) {
    let first = bodyHandedOut.withLock { handedOut in
      defer { handedOut = true }
      return !handedOut
    }
    // A stream that already started cannot be replayed; a retry fails the task instead.
    completionHandler(first ? body : nil)
  }

  func urlSession(
    _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
    completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void
  ) {
    let status = (response as? HTTPURLResponse)?.statusCode ?? 0
    let waiter = state.withLock { state -> CheckedContinuation<Void, any Error>? in
      guard case .waiting(let waiter) = state.phase else { return nil }
      if status == 200 {
        state.phase = .open
        return waiter
      }
      state.phase = .rejected(status: status, body: Data(), waiter: waiter)
      return nil
    }
    waiter?.resume()
    completionHandler(.allow)
  }

  func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
    let outcome = state.withLock { state -> Result<[TalkEvent], FrameError>? in
      switch state.phase {
      case .open:
        do throws(FrameError) {
          return .success(try state.frames.push(data).compactMap { Self.event(for: $0, decoder: state.audio) })
        } catch {
          return .failure(error)
        }
      case .rejected(let status, var body, let waiter):
        body.append(data)
        state.phase = .rejected(status: status, body: body, waiter: waiter)
        return nil
      default:
        return nil
      }
    }
    switch outcome {
    case .success(let events):
      for event in events { continuation.yield(event) }
    case .failure(let error):
      shutdown(TalkError.protocolViolation(String(describing: error)))
    case nil:
      break
    }
  }

  /// An audio frame decoded, or skipped when it does not decode; a message, or nothing for an unknown one.
  static func event(for frame: Frame, decoder: OpusDecoder?) -> TalkEvent? {
    switch frame {
    case .audio(let packet):
      guard let decoder else { return nil }
      if let pcm = decoder.decode(packet) {
        return .audio(pcm)
      }
      return .skippedAudio(samples: OpusFormat.frameSamples)
    case .message(let payload):
      let message = ServerMessage(payload: payload)
      return message == .unknown ? nil : .message(message)
    }
  }

  func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
    let phase = state.withLock { $0.phase }
    switch phase {
    case .rejected(let status, let body, _):
      shutdown(TalkError.rejected(status: status, message: HTTPExchange.errorMessage(body)))
    case .open where error == nil:
      shutdown(nil)
    default:
      // URLSession's own error, so the transport can tell a request local network privacy held back.
      let cancelled = error is CancellationError || (error as? URLError)?.code == .cancelled
      shutdown(error ?? TalkError.unreachable("The computer closed the stream."), invalidateRoute: !cancelled)
    }
  }
}
