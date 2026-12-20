import XCTest

/// The paired talk flow against `noberro-remote`'s loopback listener. Skipped unless `NOBERRO_LOOPBACK_URI` holds a
/// fresh offer (pass it as `TEST_RUNNER_NOBERRO_LOOPBACK_URI` to `xcodebuild test`). The watch simulator has no
/// microphone input, so a talk start stays listening and a catch-up start goes through thinking and speaking.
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
    app.launchArguments = ["-NoberroForget", "YES", "-NoberroPairingURI", offerURI]
    app.launch()

    let talk = app.buttons["talk"]
    XCTAssertTrue(talk.waitForExistence(timeout: 20), "the watch did not pair")
    // The volume control is there only while a conversation is open.
    let volume = app.descendants(matching: .any)["volume"]
    XCTAssertFalse(volume.exists, "no volume control while idle")
    attachScreenshot(named: "ready")
    talk.tap()

    let status = app.staticTexts["status"]
    XCTAssertTrue(waitForLabel(of: status, toStartWith: "Listening", timeout: 15))
    attachScreenshot(named: "listening")
    XCTAssertTrue(volume.waitForExistence(timeout: 5), "the volume control shows while listening")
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
    // The computer keeps the mute across conversations, so flip it and expect the computer to confirm the other one.
    let before = mute.value as? String ?? ""
    mute.tap()
    XCTAssertTrue(waitForValue(of: mute, toBe: before == "1" ? "0" : "1", timeout: 5), "mute was \(before)")
    XCTAssertEqual(mute.frame, muteFrame, "Mute stays put")
    XCTAssertEqual(end.frame, endFrame, "End stays put")
    attachScreenshot(named: "listening muted")

    end.tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 10), "the conversation did not end")
    XCTAssertTrue(volume.waitForNonExistence(timeout: 5), "the volume control goes with the conversation")
    attachScreenshot(named: "ready after end")

    // A catch-up start speaks at once, then listens. The pairing from above is kept. (The simulator does not open
    // custom URLs, so the widget's noberro://catch-up link is stood in for by a launch argument.)
    app.terminate()
    app.launchArguments = ["-NoberroStart", "brief"]
    app.launch()
    // The loopback speaks for one second, so sample the status quickly rather than waiting for one label.
    let seen = phases(of: status, until: "Listening", timeout: 20)
    XCTAssertTrue(seen.contains("Speaking"), "phases seen: \(seen)")
    app.buttons["end"].tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 10))

    // The always-on look while listening, with the volume control dimmed like the ring.
    app.terminate()
    app.launchArguments = ["-NoberroStart", "talk", "-NoberroLuminanceReduced", "YES"]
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
