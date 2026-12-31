import XCTest

/// Needs a fresh loopback offer in `TEST_RUNNER_NOBERRO_UI_PROFILE_URI`. The listener starts on Coding.
/// Skips without the offer, which must not be shared with another test class.
@MainActor
final class AssistantPickerUITests: XCTestCase {
  func testSwitchesTheComputerAssistantAndResumesChat() throws {
    continueAfterFailure = false
    guard let link = ProcessInfo.processInfo.environment["NOBERRO_UI_PROFILE_URI"].flatMap(URL.init(string:)) else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_PROFILE_URI to an unused loopback offer.")
    }
    let app = XCUIApplication()
    app.launch()
    app.open(link)
    let confirm = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Open"]
    if confirm.waitForExistence(timeout: 3) { confirm.tap() }
    let picker = app.buttons["assistant-profile"]
    XCTAssertTrue(picker.wait(for: \.label, toEqual: "Assistant, Coding", timeout: 20))
    app.buttons["open-chat"].tap()
    XCTAssertTrue(app.staticTexts["empty-chat"].waitForExistence(timeout: 15))
    let frame = picker.frame
    picker.tap()
    let coding = app.buttons["Coding"]
    let home = app.buttons["Home"]
    XCTAssertTrue(coding.waitForExistence(timeout: 5))
    XCTAssertTrue(home.exists)
    attach("noberro-picker-before")
    XCTAssertTrue(coding.isSelected)
    XCTAssertFalse(home.isSelected)
    home.tap()
    XCTAssertTrue(picker.wait(for: \.label, toEqual: "Assistant, Home", timeout: 15))
    XCTAssertTrue(app.textFields["message"].wait(for: \.isEnabled, toEqual: true, timeout: 15))
    XCTAssertFalse(app.buttons["chat-error"].exists)
    attach("noberro-picker-after")
    XCTAssertEqual(picker.frame, frame)
    let message = app.textFields["message"]
    message.tap()
    message.typeText("Check billing")
    let send = app.buttons["chat-send"]
    XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 10))
    send.tap()
    XCTAssertTrue(app.staticTexts["user-message"].waitForExistence(timeout: 10))
    XCTAssertFalse(app.buttons["chat-error"].exists)

    app.revealUnpairButton().tap()
    let unpair = app.buttons.matching(NSPredicate(format: "label == 'Unpair' AND identifier != 'unpair'")).firstMatch
    XCTAssertTrue(unpair.waitForExistence(timeout: 5))
    unpair.tap()
    XCTAssertTrue(app.buttons["unpair"].waitForNonExistence(timeout: 10))
  }

  private func attach(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }
}
