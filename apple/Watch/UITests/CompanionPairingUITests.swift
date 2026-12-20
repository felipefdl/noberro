import XCTest

/// Pairing through the paired iPhone simulator. Skipped unless `NOBERRO_COMPANION` is set (pass it as
/// `TEST_RUNNER_NOBERRO_COMPANION=1`): the iPhone must run the Noberro app, paired with at least one computer that is
/// listening. With several computers on the iPhone the watch asks which, and the test picks the first.
final class CompanionPairingUITests: XCTestCase {
  override func setUpWithError() throws {
    continueAfterFailure = false
    try XCTSkipIf(
      ProcessInfo.processInfo.environment["NOBERRO_COMPANION"] == nil,
      "Set NOBERRO_COMPANION to pair through the iPhone.")
  }

  @MainActor
  func testPairsThroughThePhone() throws {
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
