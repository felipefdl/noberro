import XCTest

/// The paired talk flow against `noberro-remote`'s loopback listener. Skipped unless `NOBERRO_LOOPBACK_URI` holds a
/// fresh offer (pass it as `TEST_RUNNER_NOBERRO_LOOPBACK_URI` to `xcodebuild test`). The watch simulator has no
/// microphone input, so the talk flow launches with `-NoberroPlaybackOnly YES`: a talk start stays listening and a
/// catch-up start goes through thinking and speaking. `testReportsAMissingMicrophoneAndRetries` launches without it,
/// needs `NOBERRO_NO_MICROPHONE=1` too, and runs alone because it spends the offer.
final class TalkFlowUITests: XCTestCase {
  private var offerURI = ""

  override func setUpWithError() throws {
    continueAfterFailure = false
    let uri = ProcessInfo.processInfo.environment["NOBERRO_LOOPBACK_URI"] ?? ""
    try XCTSkipIf(uri.isEmpty, "Set NOBERRO_LOOPBACK_URI to an offer from the loopback listener.")
    offerURI = uri
  }

  @MainActor
  func testPairsTalksMutesEndsAndCatchesUp() throws {
    let app = XCUIApplication()
    app.launchArguments = [
      "-NoberroForget", "YES", "-NoberroPairingURI", offerURI, "-NoberroPlaybackOnly", "YES",
    ]
    app.launch()

    let talk = app.buttons["talk"]
    XCTAssertTrue(talk.waitForExistence(timeout: 20), "the watch did not pair")
    // The volume control is there only while a conversation is open.
    let volume = app.descendants(matching: .any)["volume"]
    XCTAssertFalse(volume.exists, "no volume control while idle")
    // Catch me up shows while ready, in the top corner across from where End will be.
    let catchUp = app.buttons["catch-up"].firstMatch
    XCTAssertTrue(catchUp.exists && catchUp.isHittable, "Catch me up shows while ready")
    XCTAssertEqual(catchUp.label, "Catch me up")
    let catchUpFrame = catchUp.frame
    attachScreenshot(named: "ready")
    talk.tap()

    let status = app.staticTexts["status"]
    XCTAssertTrue(waitForLabel(of: status, toStartWith: "Listening", timeout: 15))
    attachScreenshot(named: "listening")
    XCTAssertFalse(catchUp.exists && catchUp.isHittable, "Catch me up is gone while a conversation is open")
    // At rest the volume control is invisible but in place, so the crown still reaches it.
    XCTAssertTrue(volume.waitForExistence(timeout: 5), "the volume control is in place while listening")
    XCTAssertEqual(volume.label, "Volume")
    XCTAssertTrue(app.frame.contains(volume.frame), "the volume control is fully on screen")

    let mute = app.switches["mute"].exists ? app.switches["mute"] : app.buttons["mute"]
    let end = app.buttons["end"]
    XCTAssertTrue(mute.exists)
    // Mute and End keep a comfortable size and stay clear of the volume control.
    let muteFrame = mute.frame
    let endFrame = end.frame
    for control in [muteFrame, endFrame] {
      XCTAssertGreaterThanOrEqual(control.height, 44)
      XCTAssertGreaterThanOrEqual(control.width, 44)
      XCTAssertFalse(control.intersects(volume.frame), "the volume control overlaps a control")
    }
    // A second tap after Catch me up never lands on End.
    XCTAssertFalse(catchUpFrame.intersects(endFrame), "Catch me up sits where End does")

    // Muting stops the input meter, not the conversation. Unmuting restores Listening.
    XCTAssertEqual(mute.value as? String, "0")
    mute.tap()
    XCTAssertTrue(waitForValue(of: mute, toBe: "1", timeout: 5))
    XCTAssertTrue(waitForLabel(of: status, toStartWith: "Muted", timeout: 5))
    XCTAssertEqual(mute.frame, muteFrame, "Mute stays put")
    XCTAssertEqual(end.frame, endFrame, "End stays put")
    attachScreenshot(named: "listening muted")
    mute.tap()
    XCTAssertTrue(waitForValue(of: mute, toBe: "0", timeout: 5))
    XCTAssertTrue(waitForLabel(of: status, toStartWith: "Listening", timeout: 5))

    end.tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 10), "the conversation did not end")
    XCTAssertTrue(volume.waitForNonExistence(timeout: 5), "the volume control goes with the conversation")
    XCTAssertEqual(catchUp.frame, catchUpFrame, "Catch me up comes back in its place")
    attachScreenshot(named: "ready after end")

    // A catch-up start speaks at once, then listens. The loopback speaks for one second, so sample the status
    // quickly rather than waiting for one label.
    catchUp.tap()
    let seen = phases(of: status, until: "Listening", timeout: 20)
    XCTAssertTrue(seen.contains("Speaking"), "phases seen: \(seen)")
    app.buttons["end"].tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 10))
    // Reading the answer after ending voice uses only the watch's history connection.
    let history = app.buttons["history"].firstMatch
    XCTAssertTrue(history.waitForExistence(timeout: 10))
    XCTAssertTrue(waitForLabel(of: history, toStartWith: "Noberro: Two agents are working.", timeout: 10))
    history.tap()
    XCTAssertTrue(app.staticTexts["assistant-message"].firstMatch.waitForExistence(timeout: 10))
    XCTAssertFalse(app.buttons["end"].exists)

    // The always-on look while listening: dimmed, with the volume control hidden.
    app.terminate()
    app.launchArguments = [
      "-NoberroStart", "talk", "-NoberroLuminanceReduced", "YES", "-NoberroPlaybackOnly", "YES",
    ]
    app.launch()
    XCTAssertTrue(waitForLabel(of: status, toStartWith: "Listening", timeout: 15))
    XCTAssertTrue(volume.waitForExistence(timeout: 5))
    attachScreenshot(named: "listening always on")
    app.buttons["end"].tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 10))
  }

  /// Runs after the flow above (tests run in name order) and keeps its pairing until it unpairs.
  @MainActor
  func testUnpairsFromSettingsAfterConfirming() throws {
    let app = XCUIApplication()
    app.launchArguments = ["-NoberroPairingURI", offerURI]
    app.launch()

    let settings = app.buttons["settings"].firstMatch
    XCTAssertTrue(settings.waitForExistence(timeout: 20))
    settings.tap()
    XCTAssertTrue(app.buttons["pairAnother"].waitForExistence(timeout: 5))
    attachScreenshot(named: "settings")
    // Unpair is the last row: scroll until the list shows it.
    let unpair = app.buttons["unpair"]
    for _ in 0..<6 where !(unpair.exists && unpair.isHittable) {
      app.swipeUp()
    }
    XCTAssertTrue(unpair.exists && unpair.isHittable)

    unpair.tap()
    let confirm = app.buttons["Unpair"].firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    attachScreenshot(named: "unpair confirmation")
    confirm.tap()

    XCTAssertTrue(app.buttons["pair"].waitForExistence(timeout: 15), "the watch did not return to pairing")
    attachScreenshot(named: "unpaired")
  }

  /// Talk without a microphone, as on a watch whose microphone does not start: the conversation ends with the reason,
  /// and Talk tries again. Needs a simulator with no audio input and the microphone allowed.
  @MainActor
  func testReportsAMissingMicrophoneAndRetries() throws {
    try XCTSkipUnless(
      ProcessInfo.processInfo.environment["NOBERRO_NO_MICROPHONE"] == "1",
      "Set NOBERRO_NO_MICROPHONE=1 on a simulator with no audio input, with a fresh offer and no other test.")
    let app = XCUIApplication()
    app.launchArguments = ["-NoberroForget", "YES", "-NoberroPairingURI", offerURI]
    app.launch()

    let talk = app.buttons["talk"]
    XCTAssertTrue(talk.waitForExistence(timeout: 20), "the watch did not pair")
    let status = app.staticTexts["status"]
    let ready = status.label
    let talkFrame = talk.frame
    let failure = app.staticTexts["endNotice"]
    XCTAssertFalse(failure.exists, "no failure before talking")

    // Both entry points need to listen after starting, even when the computer would speak first.
    for (attempt, button) in [("first", talk), ("retry", talk), ("catch-up", app.buttons["catch-up"].firstMatch)] {
      button.tap()
      let seen = phases(of: status, until: String(ready.prefix { $0 != " " }), timeout: 20)
      XCTAssertTrue(seen.contains("Connecting"), "\(attempt): voice did not start, phases seen: \(seen)")
      XCTAssertFalse(seen.contains("Listening"), "\(attempt): listening without a microphone")
      XCTAssertTrue(failure.waitForExistence(timeout: 5), "\(attempt): no failure shown, phases seen: \(seen)")
      XCTAssertEqual(failure.label, "Mic didn't start. Keep Noberro open and try again.")
      XCTAssertEqual(status.label, ready, "\(attempt): the conversation is still open")
      XCTAssertFalse(app.buttons["end"].exists, "\(attempt): the conversation is still open")
      XCTAssertTrue(talk.isEnabled && talk.isHittable, "\(attempt): Talk is not ready to try again")
      XCTAssertEqual(talk.frame, talkFrame, "\(attempt): Talk stays put")
      attachScreenshot(named: "microphone failure \(attempt)")
    }
    let dismiss = app.buttons["dismissNotice"]
    XCTAssertTrue(dismiss.isHittable)
    dismiss.tap()
    XCTAssertTrue(failure.waitForNonExistence(timeout: 5))
    XCTAssertTrue(app.buttons["history"].firstMatch.waitForExistence(timeout: 5))
    XCTAssertEqual(talk.frame, talkFrame)
  }

  /// The first word of each status label seen, until one starts with `last`.
  @MainActor
  private func phases(of element: XCUIElement, until last: String, timeout: TimeInterval) -> [String] {
    var seen: [String] = []
    let deadline = Date.now.addingTimeInterval(timeout)
    while Date.now < deadline {
      let word = String(element.label.prefix { $0 != " " })
      if !word.isEmpty, seen.last != word { seen.append(word) }
      if word == last, seen.count > 1 { break }
    }
    return seen
  }

  @MainActor
  private func attachScreenshot(named name: String) {
    let screenshot = XCUIScreen.main.screenshot()
    let attachment = XCTAttachment(screenshot: screenshot)
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
    guard let folder = ProcessInfo.processInfo.environment["NOBERRO_UI_SCREENSHOTS"] else { return }
    let file = "talk-\(name.replacing(" ", with: "-")).png"
    try? screenshot.pngRepresentation.write(to: URL(filePath: folder).appending(path: file))
  }

  private func waitForLabel(of element: XCUIElement, toStartWith prefix: String, timeout: TimeInterval) -> Bool {
    let predicate = NSPredicate(format: "label BEGINSWITH %@", prefix)
    return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: timeout)
      == .completed
  }

  private func waitForValue(of element: XCUIElement, toBe value: String, timeout: TimeInterval) -> Bool {
    let predicate = NSPredicate(format: "value == %@", value)
    return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: timeout)
      == .completed
  }
}
