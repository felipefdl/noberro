import XCTest

/// Drives the app in the simulator against `noberro-remote`'s loopback listener: pairs through a `noberro://pair`
/// link, starts with a catch-up, mutes and ends from the app and from the Live Activity, unpairs, and then shows the
/// error for the used code. `LiveActivityUITests` covers the activity in depth.
///
/// Skipped unless `NOBERRO_UI_LOOPBACK_URI` holds an unused offer from the listener (pass it to `xcodebuild test`
/// as `TEST_RUNNER_NOBERRO_UI_LOOPBACK_URI`). The loopback's offers are single use, so it is not the
/// `NOBERRO_LOOPBACK_URI` the loopback tests consume. With `NOBERRO_UI_SCREENSHOTS` set to a folder on the host,
/// the test saves a screenshot of each step there.
@MainActor
final class NoberroUITests: XCTestCase {
  private let app = XCUIApplication()
  private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
  private let screenshots = ProcessInfo.processInfo.environment["NOBERRO_UI_SCREENSHOTS"]

  override func setUp() async throws {
    continueAfterFailure = false
  }

  func testPairsByLinkTalksMutesEndsAndUnpairs() throws {
    let environment = ProcessInfo.processInfo.environment
    guard let uri = environment["NOBERRO_UI_LOOPBACK_URI"], let link = URL(string: uri) else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_LOOPBACK_URI to an unused offer from the loopback listener.")
    }
    app.launch()
    // Unpairs every computer a run before left.
    while app.buttons["settings"].waitForExistence(timeout: 3) {
      unpair()
      // A computer left from an earlier run may no longer listen: forget it here.
      let forget = app.buttons["Forget on This iPhone"]
      if forget.waitForExistence(timeout: 5) { forget.tap() }
      XCTAssertTrue(app.buttons["unpair"].waitForNonExistence(timeout: 10), "the settings sheet closes")
    }
    XCTAssertTrue(app.staticTexts["Pair with your computer"].waitForExistence(timeout: 5))
    snap("pairing")

    // Pairing through the link the Camera app would open.
    open(link)
    let computer = app.buttons["computer"]
    XCTAssertTrue(computer.waitForExistence(timeout: 20), "paired")
    XCTAssertEqual(computer.label, "Talking with Studio", "paired with the loopback's Studio")
    let phase = app.staticTexts["phase"]
    XCTAssertEqual(phase.label, "Tap to talk")
    snap("paired")

    // A catch-up speaks at once, then listens. Speaking lasts about a second, shorter than the app takes to settle
    // for a query while the meter moves, so the caption is the proof it spoke.
    app.buttons["catch-up"].tap()
    allowMicrophoneIfAsked()
    poll(phase, label: "Listening", timeout: 30)
    XCTAssertNotEqual(app.staticTexts["caption"].label, "", "the catch-up's last line shows as a caption")
    snap("listening")

    app.buttons["mute"].tap()
    wait(for: phase, label: "Muted", timeout: 10)
    XCTAssertEqual(app.buttons["mute"].value as? String, "On")
    snap("muted")

    // The Live Activity, with the app in the background: its Mute and End work without opening the app.
    XCUIDevice.shared.press(.home)
    sleep(2)
    snap("island-compact")
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.025)).press(forDuration: 1.2)
    let unmute = springboard.descendants(matching: .any).matching(NSPredicate(format: "label == 'Mute'")).firstMatch
    XCTAssertTrue(unmute.waitForExistence(timeout: 5), "the expanded Dynamic Island shows Mute")
    snap("island-expanded")
    unmute.tap()
    XCTAssertTrue(
      springboard.descendants(matching: .any).matching(NSPredicate(format: "label == 'Mute' AND value == 'Off'"))
        .firstMatch.waitForExistence(timeout: 10), "unmuted from the Live Activity")

    // The Lock Screen presentation, in Notification Center.
    openNotificationCenter()
    let end = springboard.buttons["End conversation"].firstMatch
    XCTAssertTrue(end.waitForExistence(timeout: 5), "the Lock Screen activity shows End")
    snap("lock-screen")
    end.tap()
    XCTAssertTrue(end.waitForNonExistence(timeout: 5), "End removes the Live Activity")
    app.activate()
    wait(for: phase, label: "Tap to talk", timeout: 10)
    XCTAssertTrue(app.buttons["catch-up"].isHittable)
    snap("ended")

    unpair()
    XCTAssertTrue(app.staticTexts["Pair with your computer"].waitForExistence(timeout: 10))

    // The offer was used: pairing with it again explains why it fails.
    open(link)
    let used = app.staticTexts["The pairing code has expired or was already used. Make a new one."]
    XCTAssertTrue(used.waitForExistence(timeout: 20))
    snap("pairing-used-code")
    app.buttons["Dismiss"].tap()
    XCTAssertFalse(used.exists)
  }

  /// Pulls down Notification Center, which shows the Live Activity's Lock Screen presentation.
  private func openNotificationCenter() {
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.005))
      .press(forDuration: 0.1, thenDragTo: springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.7)))
  }

  /// Opens a link as the system does, confirming SpringBoard's "Open in Noberro?" when it asks.
  private func open(_ link: URL) {
    app.open(link)
    let confirm = springboard.buttons["Open"]
    if confirm.waitForExistence(timeout: 3) {
      confirm.tap()
    }
  }

  private func unpair() {
    app.buttons["settings"].tap()
    let unpair = app.buttons["unpair"]
    XCTAssertTrue(unpair.waitForExistence(timeout: 5))
    snap("settings")
    unpair.tap()
    let confirm = app.buttons.matching(NSPredicate(format: "label == 'Unpair' AND identifier != 'unpair'")).firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    confirm.tap()
  }

  private func allowMicrophoneIfAsked() {
    let allow = springboard.alerts.buttons["Allow"]
    if allow.waitForExistence(timeout: 2) {
      allow.tap()
    }
  }

  private func snap(_ name: String) {
    guard let screenshots else { return }
    let url = URL(fileURLWithPath: screenshots).appendingPathComponent("\(name).png")
    try? XCUIScreen.main.screenshot().pngRepresentation.write(to: url)
  }

  /// Waits for a label, checking more often than an expectation does, and says which labels went by.
  /// With `allowingMicrophone`, it also answers the microphone permission alert if one comes up.
  private func poll(
    _ element: XCUIElement, label: String, timeout: TimeInterval, allowingMicrophone: Bool = false,
    file: StaticString = #filePath, line: UInt = #line
  ) {
    let deadline = Date.now.addingTimeInterval(timeout)
    let allow = springboard.alerts.buttons["Allow"]
    var seen = [element.label]
    while seen.last != label, Date.now < deadline {
      if allowingMicrophone, seen.count == 1, allow.exists { allow.tap() }
      let current = element.label
      if current != seen.last { seen.append(current) }
    }
    XCTAssertEqual(seen.last, label, "saw \(seen)", file: file, line: line)
  }

  private func wait(
    for element: XCUIElement, label: String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line
  ) {
    let expectation = XCTNSPredicateExpectation(
      predicate: NSPredicate(format: "label == %@", label), object: element)
    let result = XCTWaiter().wait(for: [expectation], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(label), saw \(element.label)", file: file, line: line)
  }
}
