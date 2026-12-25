import Synchronization
import Testing

@testable import NoberroKit

struct CompanionWaitTests {
  private let clock = ManualClock()
  private let activation = CompanionActivation()
  private let phone = SilentPhone()

  @Test(arguments: [CompanionWait.computers, CompanionWait.offer])
  func `a request nobody answers ends at its deadline, and a late reply does not answer the next one`(
    timeout: Duration
  ) async {
    let first = request(within: timeout)
    await settle()
    clock.advance(by: timeout - .seconds(1))
    await settle()
    #expect(!phone.hasEnded(0))
    clock.advance(by: .seconds(1))
    #expect(await first.value == nil)

    let second = request(within: timeout)
    await settle()
    phone.reply("late", to: 0)
    phone.reply("fresh", to: 1)
    #expect(await second.value == "fresh")
  }

  @Test func `cancelling a request ends it without the clock, and a retry succeeds`() async {
    let first = request(within: CompanionWait.offer)
    await settle()
    first.cancel()
    #expect(await first.value == nil)
    phone.reply("late", to: 0)
    phone.fail(0)

    let second = request(within: CompanionWait.offer)
    await settle()
    phone.reply("fresh", to: 1)
    #expect(await second.value == "fresh")
  }

  @Test func `a failed request ends without the clock, and a reply after it is ignored`() async {
    let failed = request(within: CompanionWait.offer)
    await settle()
    phone.fail(0)
    phone.reply("late", to: 0)
    #expect(await failed.value == nil)
  }

  @Test func `an activation that never completes ends at its deadline, and a retry succeeds`() async {
    let first = activate()
    await settle()
    #expect(activation.hasWaiters)
    clock.advance(by: CompanionWait.activation)
    #expect(await first.value == false)
    #expect(!activation.hasWaiters)
    activation.complete()

    let second = activate()
    await settle()
    #expect(activation.hasWaiters)
    activation.complete()
    #expect(await second.value)
  }

  @Test func `cancelling one activation wait leaves the others waiting`() async {
    let cancelled = activate()
    let waiting = activate()
    await settle()
    cancelled.cancel()
    #expect(await cancelled.value == false)
    #expect(activation.hasWaiters)
    activation.complete()
    #expect(await waiting.value)
    #expect(!activation.hasWaiters)
  }

  @Test func `an activation that completes as it starts is not missed`() async {
    let completed = await activation.wait(clock: clock) { activation.complete() }
    #expect(completed)
  }

  @Test func `cancelling during activation sends no request`() async {
    let task = Task { [activation, clock, phone] in
      _ = await activation.wait(clock: clock) {}
      return await CompanionWait.answer(within: CompanionWait.computers, clock: clock) { phone.receive($0) }
    }
    await settle()
    task.cancel()
    #expect(await task.value == nil)
    activation.complete()
    #expect(phone.requestCount == 0)
    #expect(!activation.hasWaiters)
  }

  private func request(within timeout: Duration) -> Task<String?, Never> {
    Task { [clock, phone] in
      await CompanionWait.answer(within: timeout, clock: clock) { phone.receive($0) }
    }
  }

  private func activate() -> Task<Bool, Never> {
    Task { [activation, clock] in
      await activation.wait(clock: clock) {}
    }
  }
}

/// An iPhone that answers a request only when the test says so.
private final class SilentPhone: Sendable {
  private struct State {
    var callbacks: [AsyncStream<String>.Continuation] = []
    var ended: Set<Int> = []
  }

  private let state = Mutex(State())

  var requestCount: Int { state.withLock { $0.callbacks.count } }

  func hasEnded(_ index: Int) -> Bool { state.withLock { $0.ended.contains(index) } }

  func receive(_ callback: AsyncStream<String>.Continuation) {
    let index = state.withLock { state in
      state.callbacks.append(callback)
      return state.callbacks.count - 1
    }
    callback.onTermination = { [weak self] _ in
      self?.state.withLock { _ = $0.ended.insert(index) }
    }
  }

  func reply(_ value: String, to index: Int) {
    state.withLock { $0.callbacks[index] }.yield(value)
  }

  func fail(_ index: Int) {
    state.withLock { $0.callbacks[index] }.finish()
  }
}
