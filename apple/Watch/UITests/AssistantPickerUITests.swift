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
    name.tap()
    let coding = app.buttons["assistant-coding"]
    XCTAssertTrue(coding.waitForExistence(timeout: 5))
    XCTAssertTrue(coding.isSelected)
    let home = app.buttons["assistant-home"]
    XCTAssertFalse(home.isSelected)
    attachScreenshot("before")
    home.tap()
    XCTAssertTrue(name.wait(for: \.label, toEqual: "Home", timeout: 10))
    XCTAssertEqual(name.frame, frame)
    attachScreenshot("after")
  }

  @MainActor
  private func attachScreenshot(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = "noberro-watch-picker-\(name)"
    attachment.lifetime = .keepAlways
    add(attachment)
  }
}
