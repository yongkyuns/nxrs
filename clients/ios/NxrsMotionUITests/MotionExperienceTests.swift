import XCTest

final class MotionExperienceTests: XCTestCase {
    func testRecordedCoreS3StreamAndPlayback() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--motion-recorded-replay", "--motion-replay-accelerated"]
        app.launch()
        let unavailable = app.staticTexts["Recorded CoreS3 · No recorded replay fixture"]
        if unavailable.waitForExistence(timeout: 3) {
            throw XCTSkip("Install the local CoreS3 replay fixture before running this test.")
        }
        XCTAssertTrue(app.staticTexts["Live tracking"].waitForExistence(timeout: 10))
        let fused = app.buttons["map-source-Fused"]
        let raw = app.buttons["map-source-GNSS"]
        let phone = app.buttons["map-source-iPhone"]
        XCTAssertTrue(waitForFix(fused, available: true, timeout: 25))
        XCTAssertTrue(waitForFix(raw, available: true, timeout: 5))
        XCTAssertTrue(waitForFix(phone, available: true, timeout: 5))
        attach("CoreS3 replay live", app)
        XCTAssertTrue(waitForFix(raw, available: false, timeout: 65))
        XCTAssertTrue(waitForFix(fused, available: true, timeout: 3))
        XCTAssertTrue(waitForFix(phone, available: true, timeout: 3))
        attach("CoreS3 replay GNSS outage", app)
        XCTAssertTrue(waitForFix(raw, available: true, timeout: 45))
        XCTAssertTrue(app.staticTexts["Recorded CoreS3 · Replay finished"].waitForExistence(timeout: 20))
        attach("CoreS3 replay recovered", app)

        app.tabBars.buttons["Recordings"].tap()
        let archive = app.cells.firstMatch
        XCTAssertTrue(archive.waitForExistence(timeout: 10))
        archive.tap()
        XCTAssertTrue(app.navigationBars["Playback"].waitForExistence(timeout: 5))
        let slider = app.sliders.firstMatch
        XCTAssertTrue(slider.waitForExistence(timeout: 15))
        slider.adjust(toNormalizedSliderPosition: 0.72)
        XCTAssertTrue(app.staticTexts["GNSS unavailable"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Fused unavailable"].exists)
        attach("CoreS3 recorded outage playback", app)
        slider.adjust(toNormalizedSliderPosition: 0.98)
        XCTAssertTrue(waitForDisappearance(app.staticTexts["GNSS unavailable"], timeout: 5))
        XCTAssertFalse(app.staticTexts["Fused unavailable"].exists)
        attach("CoreS3 recorded recovered playback", app)
        app.swipeUp()
        XCTAssertTrue(app.staticTexts["Complete capture"].waitForExistence(timeout: 5))
        for (index, count) in [35_824, 35_824, 466].enumerated() {
            let row = app.descendants(matching: .any)["playback-count-\(index)"]
            XCTAssertTrue(row.exists)
            XCTAssertTrue((row.label + " " + (row.value as? String ?? "")).contains(count.formatted()),
                          "Incorrect playback count for source \(index)")
        }
        attach("CoreS3 recorded sample counts", app)
    }

    private func waitForFix(_ element: XCUIElement, available: Bool, timeout: TimeInterval) -> Bool {
        let predicate = NSPredicate { _, _ in
            guard element.exists, let value = element.value as? String else { return false }
            return (!value.hasSuffix("No fix")) == available
        }
        return XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: nil)], timeout: timeout) == .completed
    }

    private func waitForDisappearance(_ element: XCUIElement, timeout: TimeInterval) -> Bool {
        let predicate = NSPredicate { _, _ in !element.exists }
        return XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: nil)], timeout: timeout) == .completed
    }

    func testLiveMapDeviceAndRecordingsNavigation() {
        let app = XCUIApplication()
        app.launchArguments = ["--motion-design-preview"]
        app.launch()
        XCTAssertTrue(app.staticTexts["Design preview · sample data"].waitForExistence(timeout: 10))
        let phone = app.buttons["map-source-iPhone"]
        let fused = app.buttons["map-source-Fused"]
        let raw = app.buttons["map-source-GNSS"]
        for source in [phone, fused, raw] {
            XCTAssertTrue(source.exists)
            XCTAssertTrue((source.value as? String)?.hasPrefix("Shown") == true)
            source.tap()
            XCTAssertTrue((source.value as? String)?.hasPrefix("Hidden") == true)
            source.tap()
            XCTAssertTrue((source.value as? String)?.hasPrefix("Shown") == true)
        }
        XCTAssertTrue(app.buttons["Start recording"].exists)

        app.tabBars.buttons["Recordings"].tap()
        XCTAssertTrue(app.navigationBars["Recordings"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Import archive"].exists)
        let recording = app.staticTexts["Sample journey"]
        XCTAssertTrue(recording.waitForExistence(timeout: 8))
        recording.tap()
        XCTAssertTrue(app.navigationBars["Playback"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Play"].waitForExistence(timeout: 5))
        app.buttons["Play"].tap()
        XCTAssertTrue(app.buttons["Pause"].waitForExistence(timeout: 3))
        app.buttons["Pause"].tap()
        XCTAssertTrue(app.buttons["Play"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Share raw recording"].exists)
        attach("Motion playback", app)
        app.navigationBars["Playback"].buttons.element(boundBy: 0).tap()
        attach("Motion recordings", app)
        app.tabBars.buttons["Device"].tap()
        XCTAssertTrue(app.navigationBars["Device"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["CoreS3 Motion Tracker"].exists)
        app.tabBars.buttons["Live"].tap()
        XCTAssertTrue(app.staticTexts["Live tracking"].waitForExistence(timeout: 5))
        app.swipeUp()
        let graphs = app.buttons["Live graphs"]
        XCTAssertTrue(graphs.waitForExistence(timeout: 3))
        graphs.tap()
        XCTAssertTrue(app.staticTexts["Onboard IMU"].exists)
        app.swipeUp()
        attach("Motion live graphs", app)
    }

    private func attach(_ name: String, _ app: XCUIApplication) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
