import XCTest

/// The speaking speed in Settings against two of `noberro-remote`'s loopback listeners, named Studio and Office,
/// which keep their speed in memory (starting at 1x): Settings shows the selected computer's speed without moving the
/// rows around it, a pick is saved and shown again after closing Settings and after a relaunch, and the row follows
/// the selected computer. Studio's speed is put back to 1x at the end.
///
/// Skipped unless `NOBERRO_UI_SPEED_STUDIO_URI` and `NOBERRO_UI_SPEED_OFFICE_URI` hold unused offers from a listener
/// started with `--name Studio` and one with `--name Office` (pass them as `TEST_RUNNER_NOBERRO_UI_SPEED_STUDIO_URI`
/// and `TEST_RUNNER_NOBERRO_UI_SPEED_OFFICE_URI`). `NOBERRO_UI_SCREENSHOTS` works as in `NoberroUITests`.
@MainActor
final class SpeedUITests: XCTestCase {
  private let app = XCUIApplication()
  private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
  private let environment = ProcessInfo.processInfo.environment
  private var header: XCUIElement { app.buttons["computer"] }
  private var picker: XCUIElement { app.buttons["speedPicker"] }

  override func setUp() async throws {
    continueAfterFailure = false
  }

  func testSpeedIsTheSelectedComputersAndIsSaved() throws {
    guard let studio = environment["NOBERRO_UI_SPEED_STUDIO_URI"].flatMap(URL.init(string:)),
      let office = environment["NOBERRO_UI_SPEED_OFFICE_URI"].flatMap(URL.init(string:))
    else {
      throw XCTSkip(
        "Set TEST_RUNNER_NOBERRO_UI_SPEED_STUDIO_URI and TEST_RUNNER_NOBERRO_UI_SPEED_OFFICE_URI to unused offers.")
    }
    app.launch()
    unpairEverything()
    open(studio)
    wait(for: header, label: "Talking with Studio", timeout: 20)

    // The computer's speed, while the rows around it stay put.
    openSettings()
    wait(for: app.buttons["connectionPicker"], toContain: "Direct only", timeout: 5)
    let name = app.staticTexts["Studio"].firstMatch
    let address = app.textFields["Address"].firstMatch
    let nameFrame = name.frame
    let addressFrame = address.frame
    snap("speed-1-opened")
    wait(for: picker, toContain: "1x", timeout: 15)
    XCTAssertEqual(name.frame, nameFrame, "the Name row stays put as the speed loads")
    XCTAssertEqual(address.frame, addressFrame, "the addresses stay put as the speed loads")
    snap("speed-2-loaded")

    // Pick another speed: it is saved and shown.
    choose("1.25x")
    snap("speed-3-saved")
    XCTAssertEqual(address.frame, addressFrame, "the addresses stay put after a save")

    // Closing and opening Settings reads it from the computer again.
    closeSettings()
    openSettings()
    wait(for: picker, toContain: "1.25x", timeout: 15)

    // And after a relaunch.
    closeSettings()
    app.terminate()
    app.launch()
    wait(for: header, label: "Talking with Studio", timeout: 10)
    openSettings()
    wait(for: picker, toContain: "1.25x", timeout: 15)
    snap("speed-4-relaunched")
    closeSettings()

    // With two computers the row follows the selected one: Office is at 1x.
    header.tap()
    let pairAnother = app.buttons["Pair another computer"]
    XCTAssertTrue(pairAnother.waitForExistence(timeout: 5))
    pairAnother.tap()
    open(office)
    wait(for: header, label: "Talking with Office", timeout: 20)
    openSettings()
    wait(for: picker, toContain: "1x", timeout: 15)
    snap("speed-5-office")
    closeSettings()
    header.tap()
    let studioChoice = app.buttons["Studio"]
    XCTAssertTrue(studioChoice.waitForExistence(timeout: 5))
    studioChoice.tap()
    wait(for: header, label: "Talking with Studio", timeout: 5)
    openSettings()
    wait(for: picker, toContain: "1.25x", timeout: 15)

    // Put Studio's speed back for whatever runs next.
    choose("1x")
    closeSettings()
    unpairEverything()
  }

  /// A fresh Studio offer from `loopback` without APNs credentials. Settings still works without a permission alert.
  func testNotificationsWithoutPushProvider() throws {
    guard let offer = environment["NOBERRO_UI_NOTIFICATIONS_URI"].flatMap(URL.init(string:)) else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_NOTIFICATIONS_URI to an unused offer from loopback.")
    }
    app.launch()
    unpairEverything()
    open(offer)
    wait(for: header, label: "Talking with Studio", timeout: 20)
    openSettings()
    let notifications = app.switches["agentNotifications"].firstMatch
    XCTAssertTrue(notifications.waitForExistence(timeout: 5))
    wait(
      for: app.staticTexts["agentNotificationsDetail"].firstMatch,
      label: "Set up push notifications on the computer to receive alerts.", timeout: 15)
    XCTAssertFalse(notifications.isEnabled)
    XCTAssertFalse(springboard.alerts.firstMatch.exists)
    wait(for: picker, toContain: "1x", timeout: 15)
    snap("notifications-unavailable")
    closeSettings()
    unpairEverything()
  }

  /// A fresh Studio offer from `loopback --tailcat`. The same speed must be readable on both routes.
  func testSpeedFollowsConnectionAcrossRelaunch() throws {
    guard let offer = environment["NOBERRO_UI_TAILCAT_URI"].flatMap(URL.init(string:)) else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_TAILCAT_URI to an unused offer from loopback --tailcat.")
    }
    app.launch()
    unpairEverything()
    open(offer)
    wait(for: header, label: "Talking with Studio", timeout: 20)
    openSettings()
    let connection = app.buttons["connectionPicker"]
    wait(for: connection, toContain: "Automatic", timeout: 5)
    waitForRoute("Direct")
    wait(for: picker, toContain: "1x", timeout: 15)
    let address = app.textFields["Address"].firstMatch
    let addressFrame = address.frame
    connection.tap()
    app.buttons["Tailcat only"].firstMatch.tap()
    wait(for: connection, toContain: "Tailcat only", timeout: 15)
    waitForRoute("Tailcat")
    wait(for: picker, toContain: "1x", timeout: 30)
    XCTAssertEqual(address.frame, addressFrame)
    choose("1.25x")
    snap("tailcat-saved")
    closeSettings()
    app.terminate()
    app.launch()
    openSettings()
    wait(for: connection, toContain: "Tailcat only", timeout: 5)
    waitForRoute("Tailcat")
    wait(for: picker, toContain: "1.25x", timeout: 30)
    connection.tap()
    app.buttons["Direct only"].firstMatch.tap()
    wait(for: connection, toContain: "Direct only", timeout: 5)
    waitForRoute("Direct")
    wait(for: picker, toContain: "1.25x", timeout: 15)
    choose("1x")
    closeSettings()
    app.terminate()
    app.launch()
    openSettings()
    wait(for: connection, toContain: "Direct only", timeout: 5)
    waitForRoute("Direct")
    connection.tap()
    app.buttons["Automatic"].firstMatch.tap()
    wait(for: connection, toContain: "Automatic", timeout: 5)
    waitForRoute("Direct")
    closeSettings()
    unpairEverything()
  }

  // MARK: Helpers

  private func waitForRoute(_ route: String) {
    let active = app.descendants(matching: .any).matching(
      NSPredicate(format: "identifier == 'activeRoute' AND value == %@", route)
    ).firstMatch
    XCTAssertTrue(active.waitForExistence(timeout: 30), "expected the active route to be \(route)")
  }

  private func openSettings() {
    let settings = app.buttons["settings"]
    XCTAssertTrue(settings.waitForExistence(timeout: 10))
    settings.tap()
    XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
  }

  private func closeSettings() {
    app.buttons["Cancel"].tap()
    XCTAssertTrue(app.navigationBars["Settings"].waitForNonExistence(timeout: 5), "the settings sheet closes")
  }

  /// Picks a speed from the menu and waits until the computer has it.
  private func choose(_ speed: String) {
    picker.tap()
    let item = app.buttons[speed].firstMatch
    XCTAssertTrue(item.waitForExistence(timeout: 5), "the menu offers \(speed)")
    item.tap()
    wait(for: picker, toContain: speed, timeout: 10)
  }

  private func unpairEverything() {
    while app.buttons["settings"].waitForExistence(timeout: 3) {
      let unpair = app.revealUnpairButton()
      unpair.tap()
      let confirm = app.buttons.matching(NSPredicate(format: "label == 'Unpair' AND identifier != 'unpair'"))
        .firstMatch
      XCTAssertTrue(confirm.waitForExistence(timeout: 5))
      confirm.tap()
      // A computer left from an earlier run may no longer listen: forget it here.
      let forget = app.buttons["Forget on This iPhone"]
      if forget.waitForExistence(timeout: 5) { forget.tap() }
      XCTAssertTrue(app.buttons["unpair"].waitForNonExistence(timeout: 10), "the settings sheet closes")
    }
  }

  /// Opens a link as the system does, confirming SpringBoard's "Open in Noberro?" when it asks.
  private func open(_ link: URL) {
    app.open(link)
    let confirm = springboard.buttons["Open"]
    if confirm.waitForExistence(timeout: 3) { confirm.tap() }
  }

  private func snap(_ name: String) {
    guard let folder = environment["NOBERRO_UI_SCREENSHOTS"] else { return }
    let url = URL(fileURLWithPath: folder).appendingPathComponent("\(name).png")
    try? XCUIScreen.main.screenshot().pngRepresentation.write(to: url)
  }

  private func wait(
    for element: XCUIElement, label: String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line
  ) {
    let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", label), object: element)
    let result = XCTWaiter().wait(for: [expectation], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(label), saw \(element.label)", file: file, line: line)
  }

  /// Waits for the label to end with `text` after a space or at its start, so 1x is not found in 1.1x.
  private func wait(
    for element: XCUIElement, toContain text: String, timeout: TimeInterval, file: StaticString = #filePath,
    line: UInt = #line
  ) {
    let predicate = NSPredicate(format: "label == %@ OR label ENDSWITH %@", text, " \(text)")
    let result = XCTWaiter().wait(
      for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(text), saw \(element.label)", file: file, line: line)
  }
}
