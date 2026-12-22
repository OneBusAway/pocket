import Foundation
import OBAPocketCore
import Testing
@testable import OBAPocket

struct StopWidgetTimelineTests {
    let service = FakePocketService(stops: [pike, fourth], setUp: true)
    let now = Date(unixTime: evening)

    func timeline(saved: [String] = ["431", "1108"], service: (any PocketService)? = nil) -> StopWidgetTimeline {
        StopWidgetTimeline(service: service ?? self.service, savedStopIDs: saved, locale: us)
    }

    func board(_ entry: StopWidgetEntry?) throws -> StopWidgetBoard {
        guard case let .board(board) = entry?.content else {
            Issue.record("not a board: \(String(describing: entry))")
            throw CancellationError()
        }
        return board
    }

    @Test func keepsOnlyTheBusesASizeCanShow() {
        let gone = item(scheduled: evening - 120)
        let canceled = item(scheduled: evening + 60, status: .canceled)
        let coming = (1...8).map { item(scheduled: evening + Int64($0) * 300) }
        let rows = StopWidgetTimeline.rows([gone, canceled] + coming, at: now, ArrivalFormatter(timeZone: seattle, locale: us))
        #expect(rows.map(\.isCanceled) == [true, false, false, false, false])
        #expect(rows.last?.minutes == "20 min")
    }

    @Test func theSmallSizeListsOnlyBusesAfterTheNextOne() throws {
        // A canceled bus due before the next one, listed under it, would
        // read as coming after it.
        let formatter = ArrivalFormatter(timeZone: seattle, locale: us)
        let canceled = item(scheduled: evening + 60, status: .canceled)
        let next = item(scheduled: evening + 300)
        let canceledLater = item(scheduled: evening + 600, status: .canceled)
        let later = item(scheduled: evening + 900)
        let rows = StopWidgetTimeline.rows([canceled, next, canceledLater, later], at: now, formatter)
        let board = StopWidgetBoard(stopID: "431", title: "", rows: rows, isLive: true, asOf: "")
        let split = try #require(board.nextAndAfter)
        #expect(split.next == rows[1])
        #expect(split.after == [rows[2], rows[3]])
        let allCanceled = StopWidgetBoard(stopID: "431", title: "", rows: [rows[0]], isLive: true, asOf: "")
        #expect(allCanceled.nextAndAfter == nil)
    }

    @Test func triesAgainSoonWhenTheSavedSchedulesCantBeReadYet() async {
        // Before the first unlock after a restart, the files are there but
        // can't be opened: "open the app" mustn't stay for half an hour.
        service.state.withLock {
            $0.setUp = false
            $0.whyNotSetUp = .unreadable
        }
        let unreadable = await timeline().entries(stopID: nil, now: now)
        #expect(unreadable.map(\.content) == [.unreadable])
        #expect(StopWidgetTimeline.refresh(after: unreadable) == now.addingTimeInterval(5 * 60))
        #expect(StopWidgetContent.unreadable.message(locale: us) == StopWidgetContent.notSetUp.message(locale: us))
        let unavailable = [StopWidgetEntry(date: now, content: .unavailable(stopID: "431"))]
        #expect(StopWidgetTimeline.refresh(after: unavailable) == now.addingTimeInterval(5 * 60))
    }

    @Test func linksThatDontMatchTheScheduleWaitForTheApp() async {
        // Not a passing problem: retrying every few minutes changes nothing
        // until the app sets up again (and reloads the widget).
        service.state.withLock {
            $0.setUp = false
            $0.whyNotSetUp = .mismatched
        }
        let entries = await timeline().entries(stopID: nil, now: now)
        #expect(entries.map(\.content) == [.notSetUp])
        #expect(StopWidgetTimeline.refresh(after: entries) == now.addingTimeInterval(30 * 60))
    }

    @Test func beforeSetUpItAsksForTheAppWithoutAssumingANewRider() {
        // After an upgrade the schedule waits in the app's own folder until
        // the app opens, so the widget can't tell an old rider from a new
        // one: the words fit both.
        #expect(StopWidgetContent.notSetUp.message(locale: us) == "Open OBA Pocket to show your stops here")
        #expect(StopWidgetContent.noSavedStops.message(locale: us) == "Save a stop in OBA Pocket to see it here")
        #expect(StopWidgetContent.notSetUp.message(locale: Locale(identifier: "es")) == "Abre OBA Pocket para ver tus paradas aquí")
    }

    @Test func notSetUpWithoutTheSharedData() async {
        let entries = await StopWidgetTimeline(service: nil, savedStopIDs: ["431"], locale: us)
            .entries(stopID: nil, now: now)
        #expect(entries == [StopWidgetEntry(date: now, content: .notSetUp)])
    }

    @Test func notSetUpBeforeSetup() async {
        service.state.withLock { $0.setUp = false }
        let entries = await timeline().entries(stopID: nil, now: now)
        #expect(entries.map(\.content) == [.notSetUp])
    }

    @Test func noSavedStops() async {
        let entries = await timeline(saved: []).entries(stopID: nil, now: now)
        #expect(entries.map(\.content) == [.noSavedStops])
    }

    @Test func showsTheFirstSavedStopByDefault() async throws {
        let entries = await timeline().entries(stopID: nil, now: now)
        let board = try board(entries.first)
        #expect(board.stopID == "431")
        #expect(board.title == "3rd Ave & Pike St")
    }

    @Test func showsTheChosenStopWhileItsSaved() async throws {
        let chosen = try board(await timeline().entries(stopID: "1108", now: now).first)
        #expect(chosen.stopID == "1108")
        // Unsaved since: back to the first saved stop.
        let unsaved = try board(await timeline(saved: ["431"]).entries(stopID: "1108", now: now).first)
        #expect(unsaved.stopID == "431")
    }

    @Test func anEntryEveryMinuteForHalfAnHourWithMinutesCountingDown() async throws {
        service.state.withLock {
            $0.arrivals["431"] = [
                item(route: "E Line", scheduled: evening + 4 * 60, predicted: evening + 4 * 60, minutes: 4, status: .onTime),
                item(route: "21", scheduled: evening + 40 * 60, minutes: 40),
            ]
        }
        let entries = await timeline().entries(stopID: nil, now: now)
        #expect(entries.count == 31)
        #expect(entries.map(\.date) == (0...30).map { now.addingTimeInterval(TimeInterval($0 * 60)) })
        #expect(try board(entries[0]).rows.map(\.minutes) == ["4 min", "40 min"])
        #expect(try board(entries[1]).rows.map(\.minutes) == ["3 min", "39 min"])
        #expect(try board(entries[4]).rows.map(\.minutes) == ["now", "36 min"])
        // Gone once it's left.
        #expect(try board(entries[5]).rows.map(\.minutes) == ["35 min"])
        // Far enough ahead to fill the last entry.
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["431"]])
        #expect(StopWidgetTimeline.windowMinutes >= ArrivalWindow.minutes + 30)
    }

    @Test func onlyThePickedRoutesAreShown() async throws {
        // Enough of another route's buses to fill the widget by themselves.
        service.state.withLock {
            $0.arrivals["431"] = (1...StopWidgetTimeline.shownBuses).map { item(route: "10", minutes: Int64($0)) }
                + [item(route: "49", minutes: 30)]
        }
        var timeline = timeline()
        timeline.savedRoutes = ["431": ["49"]]
        let entries = await timeline.entries(stopID: nil, now: now)
        #expect(try board(entries.first).rows.map(\.route) == ["49"])
    }

    @Test func entriesStartOnTheMinute() async {
        let late = now.addingTimeInterval(25)
        let entries = await timeline().entries(stopID: nil, now: late)
        #expect(entries.first?.date == late)
        #expect(entries.dropFirst().first?.date == now.addingTimeInterval(60))
    }

    @Test func noBusesSoonIsAnEmptyBoard() async throws {
        let board = try board(await timeline().entries(stopID: nil, now: now).first)
        #expect(board.rows.isEmpty)
    }

    @Test func saysWhenTheTimesAreFromAndWhetherTheyreLive() async throws {
        let live = try board(await timeline().entries(stopID: nil, now: now).first)
        #expect(live.isLive)
        #expect(live.asOf == ArrivalFormatter(timeZone: seattle, locale: us).time(evening))
        #expect(live.asOf.hasPrefix("8:52"))
        #expect(live.status(locale: us) == "As of 8:52\u{202F}PM")
        // Without real-time the minutes are the timetable's, which can be
        // minutes off the app's live ones: the widget says so, as My
        // Stops does.
        service.state.withLock { $0.realtime = .unavailable(reason: .offline) }
        let scheduled = try board(await timeline().entries(stopID: nil, now: now).first)
        #expect(scheduled.isLive == false)
        #expect(scheduled.status(locale: us) == "Scheduled times · 8:52\u{202F}PM")
        #expect(scheduled.status(locale: Locale(identifier: "es")).hasPrefix("Horas programadas"))
    }

    @Test func dataUnavailableWhenTheTimesFail() async {
        service.state.withLock { $0.failure = .Offline(detail: "offline") }
        let entries = await timeline().entries(stopID: nil, now: now)
        #expect(entries.map(\.content) == [.unavailable(stopID: "431")])
    }

    @Test func byDefaultASavedStopThatLeftTheScheduleGivesWayToTheNext() async throws {
        let entries = await timeline(saved: ["999", "1108", "431"]).entries(stopID: nil, now: now)
        #expect(try board(entries.first).stopID == "1108")
        // The rest asked for only once the first proved gone.
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["999"], ["1108", "431"]])
        service.state.withLock { $0.multiArrivalCalls = [] }
        _ = await timeline(saved: ["1108", "431"]).entries(stopID: nil, now: now)
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["1108"]])
    }

    @Test func aFailureAfterTheFirstSavedStopProvedGoneIsAboutTheNext() async {
        service.state.withLock { $0.failingStops = ["1108"] }
        let entries = await timeline(saved: ["999", "1108", "431"]).entries(stopID: nil, now: now)
        #expect(entries.map(\.content) == [.unavailable(stopID: "1108")])
    }

    @Test func aChosenStopThatLeftTheScheduleSaysSoAndWaitsForTheApp() async {
        // Gone for good, not a passing problem: said plainly, not retried
        // every few minutes. A tap opens the app, not a stop the map can't show.
        let entries = await timeline(saved: ["431", "999"]).entries(stopID: "999", now: now)
        let gone = StopWidgetContent.gone(stopID: "999")
        #expect(entries.map(\.content) == [gone])
        #expect(StopWidgetTimeline.refresh(after: entries) == now.addingTimeInterval(30 * 60))
        #expect(gone.url == nil)
        #expect(gone.messageTitle(locale: us) == "Stop 999")
        #expect(gone.message(locale: us) == "No longer in this agency’s schedule")
        #expect(StopWidgetContent.notSetUp.messageTitle(locale: us) == nil)
        // Every saved stop gone: the first of them, the same way.
        let allGone = await timeline(saved: ["998", "999"]).entries(stopID: nil, now: now)
        #expect(allGone.map(\.content) == [.gone(stopID: "998")])
    }

    @Test func tappingOpensTheStop() {
        #expect(StopWidgetContent.board(StopWidgetBoard(stopID: "431", title: "", rows: [], isLive: false, asOf: "")).url
            == PocketLink.stop("431"))
        #expect(StopWidgetContent.unavailable(stopID: "431").url == PocketLink.stop("431"))
        #expect(StopWidgetContent.notSetUp.url == nil)
        #expect(StopWidgetContent.noSavedStops.url == nil)
    }

    @Test(arguments: ["431", "1_431", "a b/c?d#e&f=g", "東京"])
    func stopLinksRoundTrip(_ id: String) {
        #expect(PocketLink.stopID(in: PocketLink.stop(id)) == id)
    }

    @Test(arguments: ["https://example.org/stop?id=1", "obapocket://other?id=1", "obapocket://stop", "obapocket://stop?id="])
    func otherLinksArentStops(_ link: String) throws {
        #expect(PocketLink.stopID(in: try #require(URL(string: link))) == nil)
    }

    @Test func thePlaceholderIsTheDemosFirstStop() async throws {
        // One set of made-up buses, so the gallery and the demo never drift.
        let placeholder = try board(StopWidgetEntry.placeholder(now: now, locale: us))
        let demo = try await DemoPocketService(setUp: true).arrivals(stopID: "431", now: now, windowMinutes: 60)
        #expect(placeholder.title == demo.stopName)
        #expect(placeholder.rows == StopWidgetTimeline.rows(demo.arrivals, at: now, ArrivalFormatter(locale: us)))
        #expect(!placeholder.rows.isEmpty)
    }
}
