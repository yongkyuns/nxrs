import XCTest

final class MotionExperienceTests: XCTestCase {
    func testLiveMapDeviceAndRecordingsNavigation() {
        let app = XCUIApplication()
        app.launchArguments = ["--motion-design-preview"]
        app.launch()
        XCTAssertTrue(app.staticTexts["Design preview · sample data"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Raw GNSS"].exists)
        XCTAssertTrue(app.staticTexts["Fused"].exists)
        XCTAssertTrue(app.staticTexts["iPhone"].exists)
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
