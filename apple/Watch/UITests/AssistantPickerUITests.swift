import XCTest

/// Pass a fresh loopback offer as `TEST_RUNNER_NOBERRO_WATCH_PICKER_URI` to `xcodebuild test`.
/// Skipped without `NOBERRO_WATCH_PICKER_URI` in the test runner's environment.
final class AssistantPickerUITests: XCTestCase {
  @MainActor
  func testSwitchAssistant() throws {
    continueAfterFailure = false
    let uri = ProcessInfo.processInfo.environment["NOBERRO_WATCH_PICKER_URI"] ?? ""
    try XCTSkipIf(uri.isEmpty, "Set NOBERRO_WATCH_PICKER_URI to a fresh loopback offer.")
    let app = XCUIApplication()
    app.launchArguments = ["-NoberroForget", "YES", "-NoberroPairingURI", uri, "-NoberroPlaybackOnly", "YES"]
    app.launch()

    let name = app.buttons["assistant-profile"]
    XCTAssertTrue(name.waitForExistence(timeout: 20))
    XCTAssertEqual(name.label, "Coding")
    let frame = name.frame
    let summary = app.buttons["button-summary"]
    let history = app.buttons["history"]
    XCTAssertFalse(summary.exists && summary.isHittable)
    XCTAssertFalse(history.exists && history.isHittable)
    attachScreenshot("talk-coding")
    for _ in 0..<2 where !summary.exists {
      app.swipeUp()
    }
    XCTAssertTrue(summary.wait(for: \.isHittable, toEqual: true, timeout: 5))
    attachScreenshot("buttons-summary")
    for _ in 0..<2 where !history.exists {
      app.swipeUp()
    }
    XCTAssertTrue(history.wait(for: \.isHittable, toEqual: true, timeout: 5))
    attachScreenshot("conversation-empty")
    // On smaller cases the crown also scrolls the button slots before returning to Talk.
    for _ in 0..<3 where !name.exists {
      XCUIDevice.shared.rotateDigitalCrown(delta: -1)
    }
    XCTAssertTrue(name.wait(for: \.isHittable, toEqual: true, timeout: 5))
    name.tap()
    let coding = app.buttons["assistant-coding"]
    XCTAssertTrue(coding.waitForExistence(timeout: 5))
    XCTAssertTrue(coding.isSelected)
    let home = app.buttons["assistant-home"]
    XCTAssertFalse(home.isSelected)
    attachScreenshot("assistant-picker")
    home.tap()
    XCTAssertTrue(name.wait(for: \.label, toEqual: "Home", timeout: 10))
    XCTAssertEqual(name.frame, frame)
    attachScreenshot("talk-home")
    for _ in 0..<2 where !app.staticTexts["No buttons"].exists {
      app.swipeUp()
    }
    XCTAssertTrue(app.staticTexts["No buttons"].waitForExistence(timeout: 5))
    XCTAssertFalse(summary.exists)
    attachScreenshot("buttons-empty")
  }

  @MainActor
  private func attachScreenshot(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = "noberro-watch-picker-\(name)"
    attachment.lifetime = .keepAlways
    add(attachment)
  }
}
