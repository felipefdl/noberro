import XCTest

/// The speaking speed and the boost in Settings, against `noberro-remote`'s loopback listener, which keeps its speed
/// in memory (starting at 1x). Skipped unless `NOBERRO_UI_SETTINGS_URI` holds an unused offer (pass it as
/// `TEST_RUNNER_NOBERRO_UI_SETTINGS_URI`). With `NOBERRO_UI_SCREENSHOTS` naming a folder on the host, each step saves
/// a screenshot there.
final class SettingsUITests: XCTestCase {
  private let environment = ProcessInfo.processInfo.environment

  override func setUpWithError() throws {
    continueAfterFailure = false
  }

  @MainActor
  func testSpeedIsTheComputersAndBoostIsKept() throws {
    let uri = environment["NOBERRO_UI_SETTINGS_URI"] ?? ""
    try XCTSkipIf(uri.isEmpty, "Set TEST_RUNNER_NOBERRO_UI_SETTINGS_URI to an unused offer from the loopback listener.")
    let app = XCUIApplication()
    // `-NoberroBoost off` starts this launch with the boost off, whatever an earlier run kept.
    app.launchArguments = ["-NoberroForget", "YES", "-NoberroPairingURI", uri, "-NoberroBoost", "off"]
    app.launch()
    XCTAssertTrue(app.buttons["talk"].waitForExistence(timeout: 20), "the watch did not pair")

    // The computer's speed, in a row that keeps its frame while it loads.
    openSettings(app)
    let speed = app.buttons["speed"]
    let loadingFrame = speed.frame
    let pairAnotherFrame = app.buttons["pairAnother"].frame
    snap("settings-1-opened")
    wait(for: speed, toMatch: ".*[0-9]x", timeout: 15)
    XCTAssertEqual(speed.frame, loadingFrame, "the speed row keeps its frame as the speed loads")
    XCTAssertEqual(app.buttons["pairAnother"].frame, pairAnotherFrame, "the rows above stay put")
    // The row in full, with the footer under it.
    reveal(app.staticTexts["Set on the computer, for every device."], in: app)
    snap("settings-2-speed")
    // The listener starts at 1x; pick another one either way.
    let pick = speed.label.hasSuffix(" 1.25x") ? "1.5x" : "1.25x"

    // Pick another speed: it is saved and shown.
    speed.tap()
    let faster = app.buttons.matching(NSPredicate(format: "identifier == 'speedChoice' AND label == %@", pick))
      .firstMatch
    XCTAssertTrue(faster.waitForExistence(timeout: 5))
    XCTAssertEqual(app.buttons.matching(identifier: "speedChoice").count, 4)
    snap("settings-3-speeds")
    faster.tap()
    XCTAssertTrue(speed.waitForExistence(timeout: 10), "a saved speed returns to Settings")
    wait(for: speed, toMatch: ".* \(pick)", timeout: 10)
    reveal(app.staticTexts["Set on the computer, for every device."], in: app)
    snap("settings-4-saved")

    // Leaving and opening Settings again reads it from the computer.
    goBack(app)
    openSettings(app)
    wait(for: speed, toMatch: ".* \(pick)", timeout: 15)

    // The boost, on this watch.
    let boost = reveal(app.descendants(matching: .any)["boost"], in: app)
    wait(for: boost, toContain: "Off", timeout: 5)
    let boostFrame = boost.frame
    boost.tap()
    let louder = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Louder")).firstMatch
    XCTAssertTrue(louder.waitForExistence(timeout: 5))
    snap("settings-5-boosts")
    louder.tap()
    XCTAssertTrue(boost.waitForExistence(timeout: 5))
    wait(for: boost, toContain: "Louder", timeout: 5)
    XCTAssertEqual(boost.frame.height, boostFrame.height, "the boost row keeps its height")
    snap("settings-6-louder")

    // After a relaunch: the computer's speed and this watch's boost, as they were left.
    app.terminate()
    app.launchArguments = []
    app.launch()
    XCTAssertTrue(app.buttons["talk"].waitForExistence(timeout: 15))
    openSettings(app)
    wait(for: speed, toMatch: ".* \(pick)", timeout: 15)
    wait(for: reveal(app.descendants(matching: .any)["boost"], in: app), toContain: "Louder", timeout: 5)
    snap("settings-7-relaunched")

    // Leave the boost off and the speed at 1x for whatever runs next.
    app.descendants(matching: .any)["boost"].tap()
    let off = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Off")).firstMatch
    XCTAssertTrue(off.waitForExistence(timeout: 5))
    off.tap()
    wait(for: app.descendants(matching: .any)["boost"], toContain: "Off", timeout: 5)
    goBack(app)
    openSettings(app)
    speed.tap()
    let normal = app.buttons.matching(NSPredicate(format: "identifier == 'speedChoice' AND label == '1x'")).firstMatch
    XCTAssertTrue(normal.waitForExistence(timeout: 5))
    normal.tap()
    wait(for: speed, toMatch: ".* 1x", timeout: 10)
  }

  // MARK: Helpers

  @MainActor
  private func openSettings(_ app: XCUIApplication) {
    let settings = app.buttons["settings"].firstMatch
    XCTAssertTrue(settings.waitForExistence(timeout: 10))
    settings.tap()
    XCTAssertTrue(app.buttons["pairAnother"].waitForExistence(timeout: 5))
    reveal(app.buttons["speed"], in: app)
  }

  @MainActor
  private func goBack(_ app: XCUIApplication) {
    let back = app.navigationBars.buttons.firstMatch
    XCTAssertTrue(back.waitForExistence(timeout: 5))
    back.tap()
    XCTAssertTrue(app.buttons["settings"].firstMatch.waitForExistence(timeout: 5))
  }

  /// Scrolls the list with short drags until `element` is on screen: a swipe scrolls a screen at a time, past a row
  /// that shows only as it comes near.
  @MainActor
  @discardableResult
  private func reveal(_ element: XCUIElement, in app: XCUIApplication) -> XCUIElement {
    let screen = app.frame
    func onScreen() -> Bool { element.exists && screen.contains(element.frame) && element.isHittable }
    for _ in 0..<12 where !onScreen() {
      // Past it already: drag the other way.
      let past = element.exists && element.frame.minY < screen.midY
      let from = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: past ? 0.4 : 0.7))
      let to = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: past ? 0.7 : 0.4))
      from.press(forDuration: 0.05, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.2)
    }
    XCTAssertTrue(onScreen(), "\(element) is not on screen: \(element.frame) in \(screen)")
    return element
  }

  @MainActor
  private func snap(_ name: String) {
    let screenshot = XCUIScreen.main.screenshot()
    let attachment = XCTAttachment(screenshot: screenshot)
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
    guard let folder = environment["NOBERRO_UI_SCREENSHOTS"] else { return }
    try? screenshot.pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
  }

  /// Waits for the whole label to match a regular expression.
  @MainActor
  private func wait(
    for element: XCUIElement, toMatch pattern: String, timeout: TimeInterval, file: StaticString = #filePath,
    line: UInt = #line
  ) {
    let predicate = NSPredicate(format: "label MATCHES %@", pattern)
    let result = XCTWaiter().wait(
      for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(pattern), saw \(element.label)", file: file, line: line)
  }

  @MainActor
  private func wait(
    for element: XCUIElement, toContain text: String, timeout: TimeInterval, file: StaticString = #filePath,
    line: UInt = #line
  ) {
    let predicate = NSPredicate(format: "label CONTAINS %@", text)
    let result = XCTWaiter().wait(
      for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(text) in \(element.label)", file: file, line: line)
  }
}
