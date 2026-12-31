import XCTest

/// Drives the app in the simulator against `noberro-remote`'s loopback listener: pairs through a `noberro://pair`
/// link, starts with a button, mutes and ends from the app and from the Live Activity, unpairs, and then shows the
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

  func testCallerIDWarningAndAddressEditsInSettings() throws {
    guard let uri = ProcessInfo.processInfo.environment["NOBERRO_UI_CALLER_URI"], let link = URL(string: uri) else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_CALLER_URI to an unused offer from the loopback listener.")
    }
    app.launch()
    open(link)
    assertVoiceHome()
    app.buttons["settings"].tap()
    XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
    let warning = app.staticTexts.matching(NSPredicate(format: "label CONTAINS[c] %@", "don't dial")).firstMatch
    app.swipeUp()
    XCTAssertTrue(warning.wait(for: \.isHittable, toEqual: true, timeout: 5))
    XCTAssertTrue(app.buttons["callerPhoto"].isHittable)
    XCTAssertFalse(springboard.alerts.firstMatch.exists)
    snap("caller-id")

    let bar = app.navigationBars["Settings"]
    let address = app.textFields["Address"].firstMatch
    address.tap()
    address.typeText("a")
    bar.swipeDown()
    XCTAssertTrue(bar.exists, "A valid address change also needs Done")
    address.tap()
    address.typeText("/bad")
    bar.swipeDown()
    XCTAssertTrue(bar.exists)
    app.buttons["settings-done"].tap()
    let problem = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "isn't a name or IP address"))
    XCTAssertTrue(problem.firstMatch.waitForExistence(timeout: 5))
    XCTAssertTrue(bar.exists)
  }

  /// Uses a separate, fresh loopback offer in `TEST_RUNNER_NOBERRO_UI_CHAT_URI`. Start with microphone access
  /// undetermined to check that the permission prompt waits for voice.
  func testChatSharesVoiceHistoryUntilConfirmedReset() throws {
    guard let uri = ProcessInfo.processInfo.environment["NOBERRO_UI_CHAT_URI"], let link = URL(string: uri) else {
      throw XCTSkip("Set TEST_RUNNER_NOBERRO_UI_CHAT_URI to an unused offer from the loopback listener.")
    }
    app.launch()
    open(link)
    assertVoiceHome()
    snap("voice-home")
    app.buttons["chat"].tap()
    let field = app.textFields["message"]
    XCTAssertTrue(field.waitForExistence(timeout: 20))
    let empty = app.staticTexts["empty-chat"]
    XCTAssertTrue(empty.waitForExistence(timeout: 15))
    snap("chat-empty")
    let send = app.buttons["chat-send"]
    let phase = app.staticTexts["phase"]
    XCTAssertFalse(send.isEnabled)
    app.focusChatComposer()
    let composerFrame = field.frame
    field.typeText("Check billing")
    XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 15))
    XCTAssertTrue(field.wait(for: \.frame, toEqual: composerFrame, timeout: 5))
    send.tap()
    let reply = app.staticTexts.matching(identifier: "assistant-message").firstMatch
    XCTAssertTrue(reply.waitForExistence(timeout: 10))
    wait(for: reply, label: "Noberro: Two agents are working.", timeout: 10)
    XCTAssertEqual(app.staticTexts["user-message"].label, "You: Check billing")
    XCTAssertTrue(app.buttons["talk"].isEnabled, "typing did not start voice")
    XCTAssertFalse(app.buttons["end"].exists)
    XCTAssertFalse(send.isEnabled)
    XCTAssertEqual(field.frame, composerFrame)
    snap("chat-reply")
    app.buttons["close-chat"].tap()
    assertVoiceHome()
    app.buttons["chat"].tap()
    XCTAssertTrue(reply.waitForExistence(timeout: 5))
    XCTAssertEqual(app.staticTexts["user-message"].label, "You: Check billing")

    app.buttons["close-chat"].tap()
    app.buttons["button-summary"].tap()
    allowMicrophoneIfAsked()
    poll(phase, label: "Listening", timeout: 30)
    app.buttons["chat"].tap()
    let spoken = app.staticTexts.matching(identifier: "assistant-message").element(boundBy: 1)
    XCTAssertTrue(spoken.waitForExistence(timeout: 10))
    app.buttons["mute"].tap()
    app.focusChatComposer()
    field.typeText("Check shipping")
    app.buttons["close-chat"].tap()
    XCTAssertTrue(app.buttons["chat"].waitForExistence(timeout: 5))
    XCTAssertFalse(field.exists)
    assertMutedCall()
    snap("voice-stage")

    app.buttons["chat"].tap()
    XCTAssertTrue(field.waitForExistence(timeout: 5))
    XCTAssertEqual(field.value as? String, "Check shipping")
    assertMutedCall()
    XCTAssertTrue(spoken.exists, "the spoken turn is still in Chat")
    app.focusChatComposer()
    XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 10))
    send.tap()
    let shipping = app.staticTexts.matching(
      NSPredicate(format: "identifier == 'user-message' AND label == 'You: Check shipping'")
    ).firstMatch
    XCTAssertTrue(shipping.waitForExistence(timeout: 10))
    snap("chat-with-voice")
    app.buttons["end"].tap()
    XCTAssertTrue(app.buttons["end"].waitForNonExistence(timeout: 10))
    XCTAssertTrue(app.buttons["talk"].isEnabled)
    XCTAssertTrue(shipping.exists)
    app.buttons["close-chat"].tap()
    assertVoiceHome()

    app.terminate()
    app.launch()
    assertVoiceHome()
    app.buttons["chat"].tap()
    XCTAssertTrue(shipping.waitForExistence(timeout: 20), "the computer still has the typed turn")
    snap("chat-history")
    let reset = app.buttons["new-conversation"]
    reset.tap()
    let confirm = app.buttons["Start over"]
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    let cancel = app.buttons["Cancel"]
    if cancel.exists {
      cancel.tap()
    } else {
      // A popover has no Cancel button. Dismiss it outside the header.
      app.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.75)).tap()
    }
    XCTAssertTrue(confirm.waitForNonExistence(timeout: 5))
    XCTAssertTrue(shipping.exists)
    reset.tap()
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    confirm.tap()
    XCTAssertTrue(empty.waitForExistence(timeout: 10))
    XCTAssertFalse(reply.exists)
    XCTAssertFalse(shipping.exists)
    app.buttons["close-chat"].tap()
    unpair()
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
      let forget = app.buttons["Forget on This Device"]
      if forget.waitForExistence(timeout: 5) { forget.tap() }
      XCTAssertTrue(app.buttons["unpair"].waitForNonExistence(timeout: 10), "the settings sheet closes")
    }
    XCTAssertTrue(app.staticTexts["Pair with your computer"].waitForExistence(timeout: 5))
    snap("pairing")

    // Pairing through the link the Camera app would open.
    open(link)
    XCTAssertTrue(app.navigationBars.firstMatch.staticTexts["Studio"].waitForExistence(timeout: 20))
    let phase = app.staticTexts["phase"]
    assertVoiceHome()
    snap("paired")

    // A button speaks at once, then listens. Speaking lasts about a second, shorter than the app takes to settle
    // for a query while the meter moves, so the transcript is the proof it spoke.
    app.buttons["button-summary"].tap()
    allowMicrophoneIfAsked()
    poll(phase, label: "Listening", timeout: 30)
    let caption = app.staticTexts["caption"]
    XCTAssertTrue(caption.waitForExistence(timeout: 5))
    XCTAssertTrue(caption.label.contains("Two agents are working."))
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
    XCTAssertTrue(app.buttons["button-summary"].waitForExistence(timeout: 10))
    XCTAssertTrue(app.buttons["talk"].isEnabled)
    XCTAssertTrue(app.buttons["button-summary"].isHittable)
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

  private func assertVoiceHome(file: StaticString = #filePath, line: UInt = #line) {
    XCTAssertTrue(app.buttons["chat"].waitForExistence(timeout: 20), file: file, line: line)
    XCTAssertTrue(app.buttons["talk"].isEnabled, file: file, line: line)
    XCTAssertTrue(
      app.buttons["button-summary"].wait(for: \.isHittable, toEqual: true, timeout: 15), file: file, line: line)
    XCTAssertFalse(app.textFields["message"].exists, file: file, line: line)
    XCTAssertFalse(app.buttons["end"].exists, file: file, line: line)
    XCTAssertFalse(springboard.alerts.buttons["Allow"].firstMatch.exists, file: file, line: line)
  }

  private func assertMutedCall(file: StaticString = #filePath, line: UInt = #line) {
    wait(for: app.staticTexts["phase"], label: "Muted", timeout: 10, file: file, line: line)
    XCTAssertEqual(app.buttons["mute"].value as? String, "On", file: file, line: line)
    XCTAssertTrue(app.buttons["audio"].isHittable, file: file, line: line)
    XCTAssertTrue(app.buttons["end"].isHittable, file: file, line: line)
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
    let unpair = app.revealUnpairButton()
    snap("settings")
    unpair.tap()
    let confirm = app.buttons.matching(NSPredicate(format: "label == 'Unpair' AND identifier != 'unpair'")).firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    confirm.tap()
  }

  private func allowMicrophoneIfAsked() {
    let allow = springboard.alerts.buttons["Allow"].firstMatch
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
    XCTAssertTrue(element.waitForExistence(timeout: timeout), file: file, line: line)
    let deadline = Date.now.addingTimeInterval(timeout)
    let allow = springboard.alerts.buttons["Allow"].firstMatch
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

extension XCUIApplication {
  @MainActor
  func focusChatComposer() {
    let bar = navigationBars["Chat"]
    let start = bar.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4))
    start.press(forDuration: 0.15, thenDragTo: coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.05)))
    textFields["message"].tap()
    XCTAssertTrue(keyboards.firstMatch.waitForExistence(timeout: 5))
  }

  /// A form builds its last row only after scrolling past the per-computer settings and addresses.
  @MainActor
  func revealUnpairButton() -> XCUIElement {
    buttons["settings"].tap()
    XCTAssertTrue(navigationBars["Settings"].waitForExistence(timeout: 5))
    let unpair = buttons["unpair"]
    if !unpair.exists || !unpair.isHittable { swipeUp() }
    XCTAssertTrue(unpair.waitForExistence(timeout: 5))
    return unpair
  }

  @MainActor
  var assistantMenu: XCUIElement {
    navigationBars.firstMatch.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Coding'")).firstMatch
  }
}
