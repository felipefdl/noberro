import XCTest

/// Drives the conversation's Live Activity from SpringBoard against `noberro-remote`'s loopback listener: End on the
/// Lock Screen and in the Dynamic Island, Mute, the activity a killed app leaves, and its stale presentation.
///
/// Needs a paired app: the first test pairs with `NOBERRO_UI_LOOPBACK_URI` (an unused offer, passed as
/// `TEST_RUNNER_NOBERRO_UI_LOOPBACK_URI`) when the app is not paired yet; without either the tests are skipped.
/// `NOBERRO_UI_SCREENSHOTS` names a folder on the host for screenshots. The stale test waits over three minutes for
/// the system to mark the activity stale, so it runs only with `NOBERRO_UI_STALE` set.
@MainActor
final class LiveActivityUITests: XCTestCase {
  private let app = XCUIApplication()
  private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
  private let environment = ProcessInfo.processInfo.environment
  private var phase: XCUIElement { app.staticTexts["phase"] }
  private var end: XCUIElement { control("End conversation") }
  private var mute: XCUIElement { control("Mute") }

  override func setUp() async throws {
    continueAfterFailure = false
    XCUIDevice.shared.appearance = .light
  }

  override func tearDown() async throws {
    XCUIDevice.shared.appearance = .light
  }

  func testEndOnTheLockScreenEndsTheConversation() throws {
    try launchPaired()
    // A button speaks before it listens, so the activity has been updated before End.
    app.buttons["button-summary"].tap()
    allowMicrophoneIfAsked()
    poll(phase, label: "Listening", timeout: 30)
    XCUIDevice.shared.press(.home)
    openNotificationCenter()
    XCTAssertTrue(end.waitForExistence(timeout: 5), "the Lock Screen activity shows End")
    snap("lock-screen-light")
    end.tap()
    XCTAssertTrue(end.waitForNonExistence(timeout: 5), "End removes the activity")
    XCTAssertFalse(mute.exists)
    app.activate()
    assertReadyToTalk()
  }

  func testEndWhileStillListeningRemovesTheActivity() throws {
    try launchPaired()
    startTalking()
    XCUIDevice.shared.press(.home)
    sleep(1)
    snap("island-compact")
    expandIsland()
    XCTAssertTrue(end.waitForExistence(timeout: 5), "the expanded island shows End")
    snap("island-expanded")
    // Nothing the activity shows changes between Listening and the end.
    end.tap()
    XCTAssertTrue(end.waitForNonExistence(timeout: 5), "End removes the activity")
    openNotificationCenter()
    XCTAssertFalse(end.waitForExistence(timeout: 2), "no activity is left on the Lock Screen")
    app.activate()
    assertReadyToTalk()
  }

  func testMuteOnTheActivityTogglesAndShowsIt() throws {
    try launchPaired()
    startTalking()
    XCUIDevice.shared.press(.home)
    expandIsland()
    XCTAssertTrue(mute.waitForExistence(timeout: 5))
    XCTAssertEqual(mute.value as? String, "Off")
    let muting = toggle(mute, to: "On")
    snap("island-expanded-muted")
    // A tap outside collapses the island; the Home button leaves it expanded.
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.75)).tap()
    sleep(1)
    snap("island-compact-muted")

    openNotificationCenter()
    XCTAssertTrue(mute.waitForExistence(timeout: 5))
    XCTAssertEqual(mute.value as? String, "On", "the Lock Screen shows the mute")
    snap("lock-screen-muted-light")
    let unmuting = toggle(mute, to: "Off")
    XCUIDevice.shared.appearance = .dark
    sleep(2)
    snap("lock-screen-dark")
    let mutingDark = toggle(mute, to: "On")
    sleep(1)
    snap("lock-screen-muted-dark")
    print("NOBERRO-TIMING mute: \(muting); unmute: \(unmuting); mute: \(mutingDark)")

    // Notification Center stays over an app activated under it.
    XCUIDevice.shared.press(.home)
    app.activate()
    poll(phase, label: "Muted", timeout: 5)
    XCTAssertEqual(app.buttons["mute"].value as? String, "On", "the app agrees")
    // A tap while the app is still coming forward lands on nothing.
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 5))
    sleep(1)
    // The app unmutes what the activity muted.
    app.buttons["mute"].tap()
    poll(phase, label: "Listening", timeout: 5)
    app.buttons["end"].tap()
    assertReadyToTalk()
  }

  func testEndOnAnOrphanRemovesIt() throws {
    try launchPaired()
    startTalking()
    // Killed without `willTerminate`, as a swipe in the app switcher kills a suspended app.
    app.terminate()
    openNotificationCenter()
    XCTAssertTrue(end.waitForExistence(timeout: 5), "the killed app leaves its activity")
    end.tap()
    XCTAssertTrue(end.waitForNonExistence(timeout: 10), "End removes the orphan")
  }

  func testRelaunchRemovesAnOrphan() throws {
    try launchPaired()
    startTalking()
    app.terminate()
    openNotificationCenter()
    XCTAssertTrue(end.waitForExistence(timeout: 5), "the killed app leaves its activity")
    XCUIDevice.shared.press(.home)
    app.launch()
    XCTAssertTrue(app.buttons["settings"].waitForExistence(timeout: 10))
    XCUIDevice.shared.press(.home)
    openNotificationCenter()
    XCTAssertTrue(end.waitForNonExistence(timeout: 5), "the launch removes the orphan")
  }

  func testAnOrphanTurnsStale() throws {
    guard environment["NOBERRO_UI_STALE"] != nil else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_STALE=1: the activity turns stale only after three minutes.")
    }
    try launchPaired()
    startTalking()
    app.terminate()
    // The stale date is three minutes after the last update; the system marks it a few seconds later.
    sleep(200)
    snap("stale-island-compact")
    expandIsland()
    let dismiss = control("Dismiss")
    XCTAssertTrue(dismiss.waitForExistence(timeout: 5), "the stale island offers Dismiss")
    XCTAssertFalse(end.exists)
    XCTAssertFalse(mute.exists)
    snap("stale-island-expanded")
    XCUIDevice.shared.press(.home)
    openNotificationCenter()
    XCTAssertTrue(dismiss.waitForExistence(timeout: 5))
    XCTAssertFalse(end.exists)
    XCTAssertFalse(mute.exists)
    snap("stale-lock-screen")
    dismiss.tap()
    XCTAssertTrue(dismiss.waitForNonExistence(timeout: 10), "Dismiss removes the activity")
  }

  // MARK: Helpers

  /// Launches the app, pairing it first when it is not paired.
  private func launchPaired() throws {
    app.launch()
    guard !app.buttons["settings"].waitForExistence(timeout: 3) else { return }
    guard let uri = environment["NOBERRO_UI_LOOPBACK_URI"], let link = URL(string: uri) else {
      throw XCTSkip("The app is not paired; set TEST_RUNNER_NOBERRO_UI_LOOPBACK_URI.")
    }
    app.open(link)
    let confirm = springboard.buttons["Open"]
    if confirm.waitForExistence(timeout: 3) { confirm.tap() }
    XCTAssertTrue(app.buttons["settings"].waitForExistence(timeout: 20), "paired with the loopback listener")
  }

  private func startTalking() {
    app.buttons["talk"].tap()
    allowMicrophoneIfAsked()
    poll(phase, label: "Listening", timeout: 30)
  }

  private func assertReadyToTalk(file: StaticString = #filePath, line: UInt = #line) {
    XCTAssertTrue(app.buttons["button-summary"].waitForExistence(timeout: 10), file: file, line: line)
    XCTAssertTrue(app.buttons["talk"].isEnabled, file: file, line: line)
  }

  /// A control of the activity by its accessibility label, whatever element type the system gives it.
  private func control(_ label: String) -> XCUIElement {
    springboard.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
  }

  /// Taps Mute and answers how long, in seconds, until the toggle reads the new value and until the activity's
  /// phase says it, which takes the app's update.
  private func toggle(_ element: XCUIElement, to value: String, file: StaticString = #filePath, line: UInt = #line)
    -> String
  {
    let phase = control(value == "On" ? "Muted" : "Listening")
    let start = Date.now
    element.tap()
    let deadline = start.addingTimeInterval(10)
    while element.value as? String != value, Date.now < deadline {}
    let shown = Date.now.timeIntervalSince(start)
    while !phase.exists, Date.now < deadline {}
    let updated = Date.now.timeIntervalSince(start)
    XCTAssertEqual(element.value as? String, value, "the toggle shows the mute", file: file, line: line)
    XCTAssertTrue(phase.exists, "the activity's phase follows the mute", file: file, line: line)
    let format = FloatingPointFormatStyle<Double>.number.precision(.fractionLength(2))
    return "toggle \(shown.formatted(format)) s, phase \(updated.formatted(format)) s"
  }

  private func expandIsland() {
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.025)).press(forDuration: 1.2)
  }

  /// Pulls down Notification Center, which shows the activity's Lock Screen presentation.
  private func openNotificationCenter() {
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.005))
      .press(forDuration: 0.1, thenDragTo: springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.7)))
  }

  private func allowMicrophoneIfAsked() {
    let allow = springboard.alerts.buttons["Allow"].firstMatch
    if allow.waitForExistence(timeout: 2) { allow.tap() }
  }

  private func snap(_ name: String) {
    guard let folder = environment["NOBERRO_UI_SCREENSHOTS"] else { return }
    let url = URL(fileURLWithPath: folder).appendingPathComponent("\(name).png")
    try? XCUIScreen.main.screenshot().pngRepresentation.write(to: url)
  }

  /// Waits for a label, checking more often than an expectation does.
  private func poll(
    _ element: XCUIElement, label: String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line
  ) {
    XCTAssertTrue(element.waitForExistence(timeout: timeout), file: file, line: line)
    let deadline = Date.now.addingTimeInterval(timeout)
    while element.label != label, Date.now < deadline {}
    XCTAssertEqual(element.label, label, file: file, line: line)
  }
}
