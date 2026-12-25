import XCTest

/// Pairing through the paired iPhone simulator. Skipped unless `NOBERRO_COMPANION` is set (pass it as
/// `TEST_RUNNER_NOBERRO_COMPANION=1`): the iPhone must run the Noberro app, paired with at least one computer that is
/// listening. With several computers on the iPhone the watch asks which, and the test picks the first.
final class CompanionPairingUITests: XCTestCase {
  override func setUpWithError() throws {
    continueAfterFailure = false
  }

  @MainActor
  func testPairsThroughThePhone() throws {
    try XCTSkipIf(
      ProcessInfo.processInfo.environment["NOBERRO_COMPANION"] == nil,
      "Set NOBERRO_COMPANION to pair through the iPhone.")
    let app = XCUIApplication()
    app.launchArguments = ["-NoberroForget", "YES"]
    app.launch()

    let pair = app.buttons["pair"]
    XCTAssertTrue(pair.waitForExistence(timeout: 10))
    attach(app, named: "unpaired")
    pair.tap()

    let talk = app.buttons["talk"]
    let candidate = app.buttons["candidate"].firstMatch
    let failure = app.staticTexts["pairingFailure"]
    let deadline = Date.now.addingTimeInterval(30)
    while Date.now < deadline, !talk.exists, !candidate.exists, !failure.exists {
      _ = talk.waitForExistence(timeout: 1)
    }
    if candidate.exists {
      attach(app, named: "choice")
      candidate.tap()
    }
    let paired = talk.waitForExistence(timeout: 30)
    attach(app, named: paired ? "paired" : "failed")
    XCTAssertTrue(paired, "pairing failed: \(failure.exists ? failure.label : "no failure shown")")
  }

  /// A fresh companion simulator has the app installed but closed, with no paired computers.
  @MainActor
  func testPairingWithThePhoneAppClosed() throws {
    try XCTSkipUnless(ProcessInfo.processInfo.environment["NOBERRO_COMPANION_CLOSED"] == "1")
    let app = XCUIApplication()
    app.launchArguments = ["-NoberroForget", "YES"]
    app.launch()
    let button = app.buttons["pair"]
    XCTAssertTrue(button.waitForExistence(timeout: 10))
    button.tap()
    XCTAssertTrue(app.staticTexts["pairingFailure"].waitForExistence(timeout: 25))
    XCTAssertEqual(button.label, "Retry")
    XCTAssertTrue(button.isEnabled)
    attach(app, named: "closed")
  }

  /// Run with the paired iPhone simulator's Noberro process paused so it can't answer.
  @MainActor
  func testCancelAndRetryWhenThePhoneDoesNotReply() throws {
    try XCTSkipUnless(ProcessInfo.processInfo.environment["NOBERRO_COMPANION_STALLED"] == "1")
    let app = XCUIApplication()
    app.launchArguments = ["-NoberroForget", "YES"]
    app.launch()
    let button = app.buttons["pair"]
    XCTAssertTrue(button.waitForExistence(timeout: 10))
    let notice = app.staticTexts["pairingNotice"]
    let failure = app.staticTexts["pairingFailure"]
    let intro = "Pair this watch with your computer through your iPhone."
    let asking = "Asking your iPhone for computers"
    XCTAssertEqual(notice.label, intro)
    let original = button.frame
    button.tap()
    XCTAssertTrue(button.wait(for: \.label, toEqual: "Cancel", timeout: 5))
    XCTAssertTrue(notice.wait(for: \.label, toEqual: asking, timeout: 5))
    XCTAssertEqual(button.frame, original)
    attach(app, named: "waiting")
    button.tap()
    XCTAssertTrue(button.wait(for: \.label, toEqual: "Pair with iPhone", timeout: 5))
    XCTAssertTrue(notice.wait(for: \.label, toEqual: intro, timeout: 5))
    XCTAssertFalse(failure.exists)
    button.tap()
    XCTAssertTrue(failure.waitForExistence(timeout: 25))
    XCTAssertEqual(button.label, "Retry")
    XCTAssertEqual(button.frame, original)
    attach(app, named: "retry")
    button.tap()
    XCTAssertTrue(button.wait(for: \.label, toEqual: "Cancel", timeout: 5))
    XCTAssertTrue(notice.wait(for: \.label, toEqual: asking, timeout: 5))
    XCTAssertFalse(failure.exists)
    button.tap()
    XCTAssertTrue(button.wait(for: \.label, toEqual: "Pair with iPhone", timeout: 5))
    XCTAssertTrue(notice.wait(for: \.label, toEqual: intro, timeout: 5))
  }

  @MainActor
  private func attach(_ app: XCUIApplication, named name: String) {
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
    guard let folder = ProcessInfo.processInfo.environment["NOBERRO_UI_SCREENSHOTS"] else { return }
    try? app.screenshot().pngRepresentation.write(to: URL(filePath: folder).appending(path: "companion-\(name).png"))
  }
}
