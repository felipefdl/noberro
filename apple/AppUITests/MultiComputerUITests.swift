import XCTest

/// Two computers against two of `noberro-remote`'s loopback listeners, named Studio and Office: pairs Studio, pairs
/// Office from the switcher, switches back to Studio and talks with it, keeps the switcher shut while live, keeps the
/// selection across a relaunch, finds a shortcut for each computer in Spotlight, and unpairs both.
///
/// Skipped unless `NOBERRO_UI_STUDIO_URI` and `NOBERRO_UI_OFFICE_URI` hold unused offers from a listener started with
/// `--name Studio` and one with `--name Office` (pass them as `TEST_RUNNER_NOBERRO_UI_STUDIO_URI` and
/// `TEST_RUNNER_NOBERRO_UI_OFFICE_URI`). With `NOBERRO_UI_STUDIO_CONTROL` naming the Studio listener's stdin (a FIFO
/// on the host), the conversation is ended by Studio itself, which proves it was Studio's. `NOBERRO_UI_SCREENSHOTS`
/// works as in `NoberroUITests`.
@MainActor
final class MultiComputerUITests: XCTestCase {
  private let app = XCUIApplication()
  private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
  private let environment = ProcessInfo.processInfo.environment
  private var header: XCUIElement { app.buttons["computer"] }
  private var phase: XCUIElement { app.staticTexts["phase"] }

  override func setUp() async throws {
    continueAfterFailure = false
  }

  func testPairsTwoComputersSwitchesTalksAndUnpairs() throws {
    guard let studio = environment["NOBERRO_UI_STUDIO_URI"].flatMap(URL.init(string:)),
      let office = environment["NOBERRO_UI_OFFICE_URI"].flatMap(URL.init(string:))
    else {
      throw XCTSkip(
        "Set TEST_RUNNER_NOBERRO_UI_STUDIO_URI and TEST_RUNNER_NOBERRO_UI_OFFICE_URI to unused offers from two listeners."
      )
    }
    app.launch()
    unpairEverything()

    // One computer.
    open(studio)
    wait(for: header, label: "Talking with Studio", timeout: 20)
    app.buttons["open-chat"].tap()
    let message = app.textFields["message"]
    XCTAssertTrue(message.waitForExistence(timeout: 5))
    let oneComputer = header.frame
    snap("multi-1-one-computer")
    message.tap()
    message.typeText("Check billing")

    // Pair another from the switcher.
    header.tap()
    let pairAnother = app.buttons["Pair another computer"]
    XCTAssertTrue(pairAnother.waitForExistence(timeout: 5))
    snap("multi-2-switcher-one")
    pairAnother.tap()
    XCTAssertTrue(app.staticTexts["Pair another computer"].waitForExistence(timeout: 5))
    XCTAssertEqual(app.buttons["back"].label, "Back to Studio")
    snap("multi-3-pair-another")
    open(office)
    wait(for: header, label: "Talking with Office", timeout: 20)
    app.buttons["open-chat"].tap()
    XCTAssertTrue(message.waitForExistence(timeout: 5))
    assertSamePlace(header.frame, oneComputer, "the header stays put with two computers")
    XCTAssertNotEqual(message.value as? String, "Check billing", "Office has a different draft")
    snap("multi-4-office-selected")

    // Each computer has its own shortcut.
    findShortcuts(for: ["Office", "Studio"])
    app.activate()
    XCTAssertTrue(header.waitForExistence(timeout: 10))

    // Back to Studio with the switcher.
    header.tap()
    let studioChoice = app.buttons["Studio"]
    XCTAssertTrue(studioChoice.waitForExistence(timeout: 5))
    XCTAssertTrue(app.buttons["Office"].exists)
    snap("multi-6-switcher-two")
    studioChoice.tap()
    wait(for: header, label: "Talking with Studio", timeout: 5)
    XCTAssertTrue(message.exists, "switching computers keeps Chat open")
    snap("multi-7-studio-selected")
    XCTAssertEqual(message.value as? String, "Check billing", "switching back restored the Studio draft")

    // Talk with Studio.
    app.buttons["talk"].tap()
    allowMicrophoneIfAsked()
    poll(phase, label: "Listening", timeout: 30)
    XCTAssertEqual(header.label, "Talking with Studio")
    assertSamePlace(header.frame, oneComputer, "the header stays put while live")
    XCTAssertFalse(header.isEnabled, "the switcher does not open while live")
    header.tap()
    XCTAssertFalse(app.buttons["Pair another computer"].waitForExistence(timeout: 2), "no menu while live")
    snap("multi-8-live")

    if let control = environment["NOBERRO_UI_STUDIO_CONTROL"] {
      // Studio says goodbye: the conversation was Studio's.
      let handle = try XCTUnwrap(FileHandle(forWritingAtPath: control), "the Studio listener's stdin")
      handle.write(Data("end\n".utf8))
      try handle.close()
    } else {
      app.buttons["end"].tap()
    }
    XCTAssertTrue(app.buttons["catch-up"].waitForExistence(timeout: 20))
    XCTAssertTrue(app.buttons["talk"].isEnabled)
    XCTAssertTrue(header.isEnabled)
    snap("multi-9-ended")

    // The last used computer survives a relaunch.
    app.terminate()
    app.launch()
    wait(for: header, label: "Talking with Studio", timeout: 10)
    XCTAssertTrue(app.buttons["open-chat"].exists, "a relaunch starts in Voice")
    snap("multi-10-relaunched")

    // Unpairing Studio leaves Office.
    unpair()
    wait(for: header, label: "Talking with Office", timeout: 10)
    XCTAssertTrue(app.buttons["unpair"].waitForNonExistence(timeout: 10))
    snap("multi-11-studio-unpaired")
    header.tap()
    XCTAssertTrue(app.buttons["Pair another computer"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.buttons["Studio"].exists, "Studio is gone from the switcher")
    snap("multi-12-switcher-office")
    app.buttons["Pair another computer"].tap()
    app.buttons["back"].tap()
    wait(for: header, label: "Talking with Office", timeout: 5)
    XCTAssertTrue(app.buttons["open-chat"].exists, "returning from pairing starts in Voice")

    unpairEverything()
    XCTAssertTrue(app.staticTexts["Pair with your computer"].waitForExistence(timeout: 10))
  }

  // MARK: Helpers

  /// The same origin and height: the width follows the computer's name.
  private func assertSamePlace(
    _ frame: CGRect, _ expected: CGRect, _ message: String, file: StaticString = #filePath, line: UInt = #line
  ) {
    XCTAssertEqual(frame.origin, expected.origin, message, file: file, line: line)
    XCTAssertEqual(frame.height, expected.height, message, file: file, line: line)
  }

  /// Searches Spotlight from the Home Screen for Noberro, which lists its App Shortcuts: the per-computer ones show
  /// under the computer's name.
  private func findShortcuts(for names: [String]) {
    XCUIDevice.shared.press(.home)
    sleep(1)
    springboard.swipeDown()
    // Spotlight runs in its own process.
    let spotlight = XCUIApplication(bundleIdentifier: "com.apple.Spotlight")
    let field = spotlight.textFields.firstMatch
    XCTAssertTrue(field.waitForExistence(timeout: 5), "Spotlight opens")
    let shortcuts = names.map { name in
      spotlight.cells.matching(
        NSPredicate(format: "identifier BEGINSWITH 'Identifier:AppViewResultCell' AND label == %@", name)
      ).firstMatch
    }
    // The system indexes the new computer's shortcuts a little after pairing: search again until they show.
    let deadline = Date.now.addingTimeInterval(90)
    repeat {
      field.typeText("Noberro")
      if shortcuts.allSatisfy({ $0.waitForExistence(timeout: 5) }) { break }
      spotlight.buttons["Clear text"].tap()
    } while Date.now < deadline
    snap("multi-5-spotlight")
    for (name, shortcut) in zip(names, shortcuts) {
      XCTAssertTrue(shortcut.exists, "Spotlight offers a shortcut for \(name)")
    }
  }

  private func unpairEverything() {
    while app.buttons["settings"].waitForExistence(timeout: 3) {
      unpair()
      // A computer left from an earlier run may no longer listen: forget it here.
      let forget = app.buttons["Forget on This iPhone"]
      if forget.waitForExistence(timeout: 5) { forget.tap() }
      XCTAssertTrue(app.buttons["unpair"].waitForNonExistence(timeout: 10), "the settings sheet closes")
    }
  }

  private func unpair() {
    app.buttons["settings"].tap()
    let unpair = app.buttons["unpair"]
    XCTAssertTrue(unpair.waitForExistence(timeout: 5))
    unpair.tap()
    let confirm = app.buttons.matching(NSPredicate(format: "label == 'Unpair' AND identifier != 'unpair'")).firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    confirm.tap()
  }

  /// Opens a link as the system does, confirming SpringBoard's "Open in Noberro?" when it asks.
  private func open(_ link: URL) {
    // XCUIApplication.open relaunches the app, discarding the first computer's in-memory draft.
    XCUIDevice.shared.system.open(link)
    let confirm = springboard.buttons["Open"]
    if confirm.waitForExistence(timeout: 3) { confirm.tap() }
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

  private func wait(
    for element: XCUIElement, label: String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line
  ) {
    let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", label), object: element)
    let result = XCTWaiter().wait(for: [expectation], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(label), saw \(element.label)", file: file, line: line)
  }
}
