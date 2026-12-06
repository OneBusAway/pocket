import XCTest

/// Saves screenshots of the main screens for checking layouts by eye in
/// other languages and text sizes. Skipped unless SCREENSHOT_DIR is set,
/// for example:
///
///     TEST_RUNNER_SCREENSHOT_DIR=/tmp/shots TEST_RUNNER_SCREENSHOT_NAME=ar \
///     TEST_RUNNER_SCREENSHOT_ARGS="-AppleLanguages (ar) -AppleLocale ar_EG" \
///     xcodebuild test ... -only-testing:OBAPocketUITests/ScreenshotUITests
///
/// SCREENSHOT_LIVE=1 sets up the real King County Metro feed (needs the
/// network, and a few minutes) instead of the made-up `-demo` data.
final class ScreenshotUITests: XCTestCase {
    @MainActor
    func testScreens() throws {
        let env = ProcessInfo.processInfo.environment
        guard let dir = env["SCREENSHOT_DIR"] else { throw XCTSkip("Set SCREENSHOT_DIR to save screenshots.") }
        let name = env["SCREENSHOT_NAME"] ?? "screen"
        let live = env["SCREENSHOT_LIVE"] == "1"
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)

        let app = XCUIApplication()
        app.launchArguments = (live ? [] : ["-demo"]) + Self.arguments(env["SCREENSHOT_ARGS"] ?? "")
        app.launch()

        func shoot(_ screen: String) {
            let png = XCUIScreen.main.screenshot().pngRepresentation
            FileManager.default.createFile(atPath: "\(dir)/\(name)-\(screen).png", contents: png)
        }

        let trySeattle = app.buttons["try-seattle"]
        if trySeattle.waitForExistence(timeout: 10) {
            shoot("1-welcome")
            app.buttons["find-agency"].tap()
            XCTAssertTrue(app.buttons["agencies-cancel"].waitForExistence(timeout: 5))
            sleep(1)
            shoot("1-agencies")
            // Nothing matches: "Enter Links Yourself" is all that's left.
            let search = app.searchFields.firstMatch
            search.tap()
            search.typeText("zzzz")
            XCTAssertTrue(app.buttons["enter-links"].waitForExistence(timeout: 5))
            app.buttons["enter-links"].tap()
            XCTAssertTrue(app.buttons["feeds-cancel"].waitForExistence(timeout: 5))
            sleep(1)
            shoot("1-feeds")
            app.buttons["feeds-cancel"].tap()
            XCTAssertTrue(app.buttons["agencies-cancel"].waitForExistence(timeout: 5))
            app.buttons["agencies-cancel"].tap()
            XCTAssertTrue(trySeattle.waitForExistence(timeout: 5))
            trySeattle.tap()
            let showMap = app.buttons["show-map"]
            XCTAssertTrue(showMap.waitForExistence(timeout: live ? 900 : 10))
            shoot("2-built")
            showMap.tap()
        }

        XCTAssertTrue(app.buttons["my-stops"].waitForExistence(timeout: 10))
        let pin = live
            ? app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'stop-'")).firstMatch
            : app.buttons["stop-1108"]
        XCTAssertTrue(pin.waitForExistence(timeout: 30))
        sleep(2)
        shoot("3-map")
        pin.tap()
        XCTAssertTrue(app.buttons["save-stop"].waitForExistence(timeout: 10))
        sleep(2)
        shoot("4-selected-stop")
        let save = app.buttons["save-stop"]
        if !save.isSelected { save.tap() }

        // Every bus: the panel pulled all the way up, by its header.
        save.coordinate(withNormalizedOffset: CGVector(dx: -3, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.05)))
        sleep(2)
        shoot("5-all-arrivals")

        app.buttons["close-stop"].tap()
        sleep(2)
        shoot("6-my-stops")

        app.buttons["settings"].tap()
        XCTAssertTrue(app.buttons["settings-done"].waitForExistence(timeout: 10))
        sleep(1)
        shoot("7-settings")
    }

    /// "-AppleLanguages (ar) -AppleLocale ar_EG" as separate arguments.
    private static func arguments(_ text: String) -> [String] {
        text.split(separator: " ").map(String.init)
    }
}
