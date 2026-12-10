import XCTest

/// Taps through the app with made-up Seattle data (`-demo`): Welcome,
/// Building your map, the map, a stop and its buses, Save, Settings. Runs in
/// English, in Arabic (right to left), and at the largest accessibility text
/// size, with an accessibility audit of each screen.
final class WalkthroughUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testSetUpSaveAStopAndSeeItsBuses() throws {
        let app = launch()

        // Welcome.
        XCTAssertTrue(app.staticTexts["OneBusAway Pocket"].waitForExistence(timeout: 5))
        app.buttons["Try It with Seattle, King County Metro, set up for you"].tap()

        // Building your map.
        XCTAssertTrue(app.staticTexts["Building your map"].waitForExistence(timeout: 5))
        let showMap = app.buttons["Show the Map"]
        XCTAssertTrue(showMap.waitForExistence(timeout: 10))
        showMap.tap()

        // The map, with My Stops empty.
        XCTAssertTrue(app.staticTexts["None saved yet"].waitForExistence(timeout: 5))
        let pin = app.buttons["stop-1108"]
        XCTAssertTrue(pin.waitForExistence(timeout: 10))
        XCTAssertEqual(pin.label, "Pike St & 4th Ave")
        XCTAssertEqual(pin.value as? String, "Eastbound · Stop 1108")
        pin.tap()

        // The selected stop, its pin selected.
        XCTAssertTrue(app.staticTexts["Eastbound · Stop 1108"].waitForExistence(timeout: 5))
        XCTAssertTrue(pin.isSelected)
        // The stop's service alert, above its buses.
        XCTAssertEqual(app.buttons["alert-demo"].label, "Service alert: Route 11 is on detour near E Madison St")
        let capitolHill = app.otherElements.matching(NSPredicate(format: "label BEGINSWITH '10 to Capitol Hill, in 4 minutes'")).firstMatch
        XCTAssertTrue(capitolHill.waitForExistence(timeout: 5))
        app.buttons["Save Stop"].tap()
        XCTAssertTrue(app.buttons["Saved"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Saved"].isSelected)
        XCTAssertEqual(pin.value as? String, "Eastbound · Stop 1108, saved")

        // Every bus on the panel, filtered to one route.
        XCTAssertTrue(app.staticTexts["Buses from 5 minutes ago to 35 minutes from now."].exists)
        let madisonPark = app.otherElements.matching(NSPredicate(format: "label BEGINSWITH '11 to Madison Park'")).firstMatch
        XCTAssertTrue(madisonPark.waitForExistence(timeout: 5))
        let route10 = app.buttons["Route 10"]
        XCTAssertFalse(route10.isSelected)
        route10.tap()
        XCTAssertTrue(route10.isSelected)
        XCTAssertFalse(app.buttons["All routes"].isSelected)
        XCTAssertFalse(madisonPark.waitForExistence(timeout: 1))
        XCTAssertTrue(app.buttons["Saved"].exists)

        // Back to My Stops, the stop is in it.
        app.buttons["Close"].tap()
        XCTAssertTrue(app.staticTexts["Pike St & 4th Ave"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["None saved yet"].exists)
        // With its alert, in a line.
        XCTAssertTrue(app.buttons["saved-stop-1108"].label.contains("Service alert: Route 11 is on detour near E Madison St"))
        // Its pin no longer selected, still saved.
        XCTAssertFalse(pin.isSelected)
        XCTAssertEqual(pin.value as? String, "Eastbound · Stop 1108, saved")
    }

    /// The whole walkthrough at the largest text size, auditing each screen.
    @MainActor
    func testLargestTextSize() throws {
        let app = launch(extra: ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"])
        try walkThrough(app)
    }

    /// The whole walkthrough in Arabic, right to left, auditing each screen.
    @MainActor
    func testArabic() throws {
        let app = launch(extra: ["-AppleLanguages", "(ar)", "-AppleLocale", "ar_EG"])
        try walkThrough(app) {
            // Translated: no English left on the map's panel.
            XCTAssertFalse(app.staticTexts["None saved yet"].exists)
            XCTAssertFalse(app.staticTexts["My Stops"].exists)
        }
    }

    /// The whole walkthrough in the default language, auditing each screen.
    @MainActor
    func testAccessibilityAudits() throws {
        try walkThrough(launch())
    }

    /// The panel under the map drags up and down, a selected stop's too.
    @MainActor
    func testDraggingThePanel() throws {
        let app = launch()
        let trySeattle = app.buttons["try-seattle"]
        if trySeattle.waitForExistence(timeout: 5) {
            reveal(trySeattle, in: app).tap()
            let showMap = app.buttons["show-map"]
            XCTAssertTrue(showMap.waitForExistence(timeout: 10))
            showMap.tap()
        }
        let header = app.buttons["my-stops"]
        XCTAssertTrue(header.waitForExistence(timeout: 10))
        sleep(1)
        shoot(app, "panel-half")
        let half = header.frame.minY

        header.swipeUp()
        sleep(1)
        XCTAssertLessThan(header.frame.minY, half - 100)
        shoot(app, "panel-full")
        header.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.97)))
        sleep(1)
        XCTAssertGreaterThan(header.frame.minY, half + 100)
        shoot(app, "panel-small")

        // The map works under the panel: a stop opens in it, half way up.
        app.buttons["stop-1108"].tap()
        let save = app.buttons["save-stop"]
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        sleep(1)
        shoot(app, "selected-half")
        save.coordinate(withNormalizedOffset: CGVector(dx: -3, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.1)))
        sleep(1)
        shoot(app, "selected-full")
        XCTAssertLessThan(save.frame.minY, half - 100)
    }

    private func shoot(_ app: XCUIApplication, _ name: String) {
        guard let dir = ProcessInfo.processInfo.environment["SCREENSHOT_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/\(name).png", contents: XCUIScreen.main.screenshot().pngRepresentation)
    }

    // MARK: Helpers

    private func launch(extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-demo"] + extra
        app.launch()
        return app
    }

    /// Welcome, Want More, the feed form, setup, the map, a stop, All
    /// Arrivals, and Settings, found by identifier so it works in any
    /// language.
    @MainActor
    private func walkThrough(_ app: XCUIApplication, onMap: () -> Void = {}) throws {
        let trySeattle = app.buttons["try-seattle"]
        XCTAssertTrue(trySeattle.waitForExistence(timeout: 5))
        try audit(app, "Welcome")

        reveal(app.buttons["want-more"], in: app).tap()
        let keepUsing = app.buttons.matching(NSPredicate(format: "label CONTAINS 'OBA Pocket'")).firstMatch
        XCTAssertTrue(keepUsing.waitForExistence(timeout: 5))
        try audit(app, "Want more")
        reveal(keepUsing, in: app).tap()

        reveal(app.buttons["find-agency"], in: app).tap()
        let agenciesCancel = app.buttons["agencies-cancel"]
        XCTAssertTrue(agenciesCancel.waitForExistence(timeout: 5))
        try audit(app, "Find Your Agency")
        // Searching narrows the list to what was typed.
        let search = app.searchFields.firstMatch
        search.tap()
        search.typeText("king county metro seattle")
        XCTAssertTrue(app.buttons["agency-mdb-1330"].waitForExistence(timeout: 5))
        // Nothing matches: the way to paste links, at the end of the list,
        // is all that's left.
        search.typeText(" zzzz")
        let enterLinks = app.buttons["enter-links"]
        XCTAssertTrue(enterLinks.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["agency-mdb-1330"].exists)
        enterLinks.tap()
        XCTAssertTrue(app.buttons["feeds-cancel"].waitForExistence(timeout: 5))
        try audit(app, "Your Agency's Feeds")
        app.buttons["feeds-cancel"].tap()
        XCTAssertTrue(agenciesCancel.waitForExistence(timeout: 5))
        agenciesCancel.tap()

        XCTAssertTrue(trySeattle.waitForExistence(timeout: 5))
        reveal(trySeattle, in: app).tap()
        let showMap = app.buttons["show-map"]
        XCTAssertTrue(showMap.waitForExistence(timeout: 10))
        try audit(app, "Building your map")
        reveal(showMap, in: app).tap()

        XCTAssertTrue(app.buttons["my-stops"].waitForExistence(timeout: 5))
        let pin = app.buttons["stop-1108"]
        XCTAssertTrue(pin.waitForExistence(timeout: 10))
        try audit(app, "Map")
        onMap()
        pin.tap()

        let save = app.buttons["save-stop"]
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        XCTAssertFalse(save.isSelected)
        // All the way up, so the list's rows are on screen rather than cut
        // off at its bottom edge (see isKnownFalsePositive).
        pullPanelUp(by: save, in: app)
        try audit(app, "Selected stop")
        // Its service alert, in full.
        reveal(app.buttons["alert-demo"], in: app).tap()
        let alertDone = app.buttons["alert-done"]
        XCTAssertTrue(alertDone.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["alert-link"].exists)
        try audit(app, "Service alert")
        alertDone.tap()
        reveal(save, in: app).tap()
        XCTAssertTrue(save.isSelected)

        // Every bus, on the panel pulled up, filtered to one route.
        reveal(app.buttons["route-all"], in: app)
        XCTAssertTrue(app.buttons["route-all"].isSelected)
        try audit(app, "Selected stop, pulled up")
        // The first route's filter (at the largest text size the pin tapped
        // may be a neighbouring stop's, so not necessarily route 10).
        let route = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'route-' AND identifier != 'route-all'")).firstMatch
        reveal(route, in: app).tap()
        XCTAssertTrue(route.isSelected)

        app.buttons["close-stop"].tap()
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'saved-stop-'")).firstMatch.waitForExistence(timeout: 5))
        try audit(app, "My Stops")

        app.buttons["settings"].tap()
        let done = app.buttons["settings-done"]
        XCTAssertTrue(done.waitForExistence(timeout: 5))
        try audit(app, "Settings")
        done.tap()
    }

    /// Drags the panel under the map all the way up, by its header (beside
    /// `element`, a button in it).
    @MainActor
    private func pullPanelUp(by element: XCUIElement, in app: XCUIApplication) {
        element.coordinate(withNormalizedOffset: CGVector(dx: -3, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.05)))
        sleep(1)
    }

    /// Scrolls until `element` can be tapped: at the largest text sizes the
    /// buttons scroll with the screen.
    @MainActor
    private func reveal(_ element: XCUIElement, in app: XCUIApplication) -> XCUIElement {
        XCTAssertTrue(element.waitForExistence(timeout: 5))
        for _ in 0..<6 where !element.isHittable {
            app.swipeUp()
        }
        return element
    }

    /// Fails on any accessibility problem the audit finds, except the
    /// documented false positives below.
    @MainActor
    private func audit(_ app: XCUIApplication, _ screen: String) throws {
        // Let the screen's transition (and a large title's) finish first.
        sleep(2)
        let window = app.windows.firstMatch.frame
        // The panel under the map: from its header down.
        let header = [app.buttons["my-stops"], app.buttons["close-stop"]].first { $0.exists }
        let places = Places(
            navigationBars: app.navigationBars.allElementsBoundByIndex.map(\.frame),
            barButtons: ["settings-done", "feeds-cancel", "agencies-cancel", "alert-done"].map { app.buttons[$0] }.filter(\.exists).map(\.frame),
            window: window,
            isSelectedStop: screen.hasPrefix("Selected stop"),
            // A service alert's sheet covers half the screen: the map is above it.
            showsMap: screen == "Map" || screen == "My Stops" || screen.hasPrefix("Selected stop") || screen == "Service alert",
            isForm: screen == "Settings" || screen == "Your Agency's Feeds",
            panel: header.map { CGRect(x: window.minX, y: $0.frame.minY - 30, width: window.width, height: window.maxY - $0.frame.minY + 30) }
        )
        func describe(_ issue: XCUIAccessibilityAuditIssue) -> String {
            "\(screen): \(issue.auditType) \(issue.compactDescription) — \(issue.element?.debugDescription ?? issue.detailedDescription)"
        }
        // The audit scrolls a screen to reach what's below the fold, and can
        // judge text mid-scroll. So a first pass only notes what it finds;
        // if it found anything, a second pass, once the screen is still,
        // fails on whatever is still there.
        var found = false
        try Self.patiently(screen) {
            found = false
            try app.performAccessibilityAudit { issue in
                if !Self.isKnownFalsePositive(issue, in: places) {
                    found = true
                    print("AUDIT (first pass) \(describe(issue))")
                }
                return true
            }
        }
        guard found else { return }
        sleep(3)
        try Self.patiently(screen) {
            try app.performAccessibilityAudit { issue in
                let known = Self.isKnownFalsePositive(issue, in: places)
                if !known { print("AUDIT \(describe(issue))") }
                return known
            }
        }
    }

    /// Runs `audit`, and again (twice at most) if it gives up with "Audit
    /// failed to complete in time". On CI's simulators that happens every
    /// few runs, on any screen, in changes that touch no screen: the audit
    /// ran out of time, and found nothing. Whatever an audit does find
    /// still fails the test the first time.
    private static func patiently(_ screen: String, _ audit: () throws -> Void) throws {
        for attempt in 1... {
            do {
                return try audit()
            } catch let error as NSError where isAuditTimeout(error) && attempt < 3 {
                print("AUDIT \(screen): didn't complete in time (attempt \(attempt)); trying again")
                sleep(5)
            }
        }
    }

    /// XCTest's "Audit failed to complete in time".
    static func isAuditTimeout(_ error: NSError) -> Bool {
        error.domain == "com.apple.xcode.xctest.accessibilityAudit" && error.code == -56
    }

    /// Where things are on the screen being audited.
    private struct Places {
        let navigationBars: [CGRect]
        /// The app's own buttons in navigation bars (Settings' Done, the
        /// feed form's Cancel, a service alert's Done).
        let barButtons: [CGRect]
        let window: CGRect
        /// A stop's buses in the panel under the map.
        let isSelectedStop: Bool
        /// The map is on screen, around the panel.
        let showsMap: Bool
        /// Settings or the feed form: a scrolling list of rows.
        let isForm: Bool
        let panel: CGRect?
    }

    /// Audit issues that aren't the app's to fix, each checked by hand.
    private static func isKnownFalsePositive(_ issue: XCUIAccessibilityAuditIssue, in places: Places) -> Bool {
        // A stop's list of buses runs past the bottom of the screen when it's
        // long (and always at the largest text sizes). The audit judges the
        // contrast of the row cut off there against what's beyond the edge,
        // and can't name it: each row is one VoiceOver element, which the
        // audit reports only as "SwiftUI.AccessibilityNode". Found by
        // removing rows: with every row on screen the unnamed failures go,
        // and the audit instead names the next line cut off at the edge.
        // Text it can name is still checked, below.
        if issue.auditType == .contrast, issue.element == nil, places.isSelectedStop {
            return true
        }
        // Text drawn on screen but not in the accessibility tree, unnamed,
        // only where the map shows (and only at sizes that leave much of it
        // in sight): MapKit draws street and place names into its tiles, not
        // as elements. Inferred, since the audit names nothing; the app's own
        // text is all in the tree.
        if issue.auditType == .elementDetection, issue.element == nil, places.showsMap {
            return true
        }
        guard let element = issue.element else { return false }
        let navigationBars = places.navigationBars
        // Navigation bar buttons stop growing at the largest sizes by
        // design: iOS shows them in the Large Content Viewer instead.
        let inNavigationBar = navigationBars.contains { $0.intersects(element.frame) }
        if issue.auditType == .dynamicType, inNavigationBar {
            return true
        }
        // The audit has sampled the bar's Liquid Glass behind its buttons
        // and reported black-on-near-white text (Cancel) as failing
        // contrast; checked by eye in screenshots, in light, dark and
        // Increase Contrast. Only the app’s own bar buttons, or their
        // text, matched by where they are (the audit may report the label
        // without the button's identifier): anything else in a bar is still
        // checked. Not reported on the iOS 27.2 simulator; drop it once CI's
        // image agrees (#65).
        if issue.auditType == .contrast, places.barButtons.contains(where: { $0.insetBy(dx: -1, dy: -1).contains(element.frame) }) {
            return true
        }
        // Same for the panel under the map's glass: its subtitles are black
        // (`Color(.label)`) on near-white glass, about 18:1 by eye in the
        // audit's own screenshot, yet reported as failing. Only those two
        // lines, by identifier; text on the panel's cards is still checked.
        if issue.auditType == .contrast, element.identifier == "panel-subtitle" {
            return true
        }
        // The lowest rows of Settings and the feed form: to test Dynamic Type
        // the audit enlarges the text, which pushes them past the bottom of
        // the screen, and it then reports them as only partly growing. Found
        // by reordering Settings' rows: the report follows whichever rows are
        // lowest, whatever they are (on the feed form, the API key's label).
        // testLargestTextSize audits the same rows at the largest size.
        if issue.auditType == .dynamicType, places.isForm, element.frame.minY > places.window.height * 0.6 {
            return true
        }
        // MapKit's own "Legal" link, in any language (so not by its label):
        // the app can't resize it, and has no links on the map's screens.
        if issue.auditType == .hitRegion, places.showsMap, element.elementType == .link,
           element.identifier.isEmpty, element.frame.height < 20 {
            return true
        }
        // Text partly scrolled out of sight, past the bottom of the screen
        // or under a navigation bar: the audit judges the part it can't see.
        let underBar = element.elementType == .staticText
            && navigationBars.contains { $0.maxY > element.frame.minY && $0.minY < element.frame.minY }
        if issue.auditType == .contrast, element.frame.maxY > places.window.maxY {
            return true
        }
        if issue.auditType == .contrast || issue.auditType == .textClipped, underBar {
            return true
        }
        // The system's search field on Find Your Agency: its placeholder is
        // short and whole at every text size and in Arabic (checked by eye
        // in screenshots), and the field's layout is UIKit's, not the app's.
        if issue.auditType == .textClipped, element.elementType == .searchField {
            return true
        }
        // Text in the panel under the map (FloatingPanel, with detents): the
        // audit reports a different piece of it as clipped on each run, at
        // every text size, though none is. Checked by eye in screenshots at
        // the default and largest sizes and in Arabic, and in the audit's own
        // picture of each element.
        if issue.auditType == .textClipped, let panel = places.panel, panel.contains(element.frame) {
            return true
        }
        return false
    }
}
