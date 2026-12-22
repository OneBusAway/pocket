import CoreLocation
import Foundation
import MapKit
import OBAPocketCore
import SwiftUI
import Testing
@testable import OBAPocket

let pike = stop("431", "3rd Ave & Pike St", lat: 47.6097, lon: -122.3378, direction: "S", routes: ["E Line", "21"])
let pikeNorth = stop("575", "3rd Ave & Pike St", lat: 47.6099, lon: -122.3375, direction: "N")
let fourth = stop("1108", "Pike St & 4th Ave", lat: 47.6105, lon: -122.3365, direction: "E", routes: ["10", "11"])
let farAway = stop("9999", "Redmond Transit Center", lat: 47.67, lon: -122.12, direction: nil)

let downtown = Bounds(minLat: 47.60, maxLat: 47.62, minLon: -122.35, maxLon: -122.33)

@MainActor
struct MapModelTests {
    let service = FakePocketService(stops: [pike, pikeNorth, fourth, farAway], setUp: true)
    let saved = SavedStops(defaults: .ephemeral())

    func model(defaults: UserDefaults? = nil) -> MapModel {
        MapModel(
            service: service, savedStops: saved,
            formatter: ArrivalFormatter(timeZone: seattle, locale: us),
            sleep: noSleep, now: { Date(unixTime: evening) },
            defaults: defaults
        )
    }

    // MARK: The viewport

    @Test func startsOnTheAgencysRegion() async {
        let map = model()
        await map.load()
        let region = map.position.region
        #expect(region?.center.latitude == 47.6097 && region?.center.longitude == -122.3378)
        #expect(region?.span.latitudeDelta == 0.02)
    }

    @Test func aReloadLeavesTheMapWhereTheRiderMovedIt() async {
        let map = model()
        await map.load()
        let moved = MapCameraPosition.region(MKCoordinateRegion(
            center: CLLocationCoordinate2D(latitude: 47.62, longitude: -122.32), latitudinalMeters: 500, longitudinalMeters: 500
        ))
        map.position = moved
        await map.load() // Update Now
        #expect(map.position == moved)
    }

    @Test func centringOnTheRider() {
        let map = model()
        map.centre(on: CLLocationCoordinate2D(latitude: 47.61, longitude: -122.33))
        #expect(map.position.region?.center.latitude == 47.61)
    }

    /// A few blocks inside the agency's area, and the camera over them.
    let blocks = Bounds(minLat: 47.605, maxLat: 47.607, minLon: -122.341, maxLon: -122.339)
    let overBlocks = MapPlace(lat: 47.606, lon: -122.34, distance: 900)

    @Test func reopensWhereTheMapWasLeft() async {
        let defaults = UserDefaults.ephemeral()
        let first = model(defaults: defaults)
        await first.load()
        first.viewportChanged(blocks, camera: overBlocks)
        let next = model(defaults: defaults)
        await next.load()
        // The camera as it was, so the panel and search bar don't shift or
        // shrink it each launch.
        #expect(next.position.place == overBlocks)
    }

    @Test func aPlaceOutsideTheAgencyOpensOnTheAgency() async {
        let defaults = UserDefaults.ephemeral()
        let first = model(defaults: defaults)
        await first.load()
        first.viewportChanged(Bounds(minLat: 40.0, maxLat: 40.01, minLon: -74.0, maxLon: -73.99),
                              camera: MapPlace(lat: 40.005, lon: -73.995, distance: 900))
        let map = model(defaults: defaults)
        await map.load()
        #expect(map.position.camera == nil)
        #expect(map.position.region?.center.latitude == 47.6097)
    }

    @Test func theMapsFirstMoveAtLaunchKeepsWhereItWasLeft() async {
        let defaults = UserDefaults.ephemeral()
        let first = model(defaults: defaults)
        await first.load()
        first.viewportChanged(blocks, camera: overBlocks)
        let next = model(defaults: defaults)
        // The map view rests where it begins, before the map is placed.
        next.viewportChanged(Bounds(minLat: 20, maxLat: 50, minLon: -130, maxLon: -60),
                             camera: MapPlace(lat: 35, lon: -95, distance: 5_000_000))
        await next.load()
        #expect(next.position.place == overBlocks)
    }

    @Test func aForgottenPlaceIsntKeptByTheMapsLastMoves() async {
        let defaults = UserDefaults.ephemeral()
        let map = model(defaults: defaults)
        await map.load()
        map.viewportChanged(blocks, camera: overBlocks)
        map.forgetPlace()
        // The map rests once more as Change Agency takes it away.
        map.viewportChanged(blocks, camera: overBlocks)
        #expect(defaults.object(forKey: MapModel.lastPlaceKey) == nil)
    }

    @Test func reopensFacingTheWayItWasLeft() async {
        let defaults = UserDefaults.ephemeral()
        let first = model(defaults: defaults)
        await first.load()
        let turned = MapPlace(lat: 47.606, lon: -122.34, distance: 900, heading: 90)
        first.viewportChanged(blocks, camera: turned)
        let next = model(defaults: defaults)
        await next.load()
        #expect(next.position.place == turned)
    }

    @Test func movingTheMapLoadsItsStopsOnceItComesToRest() async {
        let map = model()
        map.viewportChanged(Bounds(minLat: 0, maxLat: 1, minLon: 0, maxLon: 1))
        map.viewportChanged(Bounds(minLat: 1, maxLat: 2, minLon: 1, maxLon: 2))
        map.viewportChanged(downtown)
        await map.pendingViewport?.value
        #expect(service.state.withLock { $0.boundsQueries } == [downtown])
        #expect(map.stops.map(\.id).sorted() == ["1108", "431", "575"])
        #expect(!map.showsZoomHint)
    }

    @Test func tooManyStopsAsksTheRiderToZoomIn() async {
        service.state.withLock { $0.boundsLimitExceeded = true }
        let map = model()
        map.viewportChanged(downtown)
        await map.pendingViewport?.value
        #expect(map.showsZoomHint)
    }

    @Test func aSelectedStopStaysOnTheMapWhenPannedAway() async {
        let map = model()
        map.select(farAway)
        map.viewportChanged(downtown)
        await map.pendingViewport?.value
        #expect(map.pins.map(\.id).contains("9999"))
    }

    @Test func pinsCarryTheTextVoiceOverReads() async {
        let map = model()
        map.select(farAway)
        map.viewportChanged(downtown)
        await map.pendingViewport?.value
        let pin = map.pins.first { $0.id == "431" }
        #expect(pin?.meta == "Southbound · Stop 431")
        #expect(pin?.number == "Stop 431")
        // The selected stop panned out of view, too.
        #expect(map.pins.first { $0.id == "9999" }?.meta == "Stop 9999")
        #expect(map.selected?.meta == "Stop 9999")
    }

    @Test func theStopsRotorGoesDownTheMapThroughTheStopsInView() async {
        let map = model()
        map.select(farAway)
        map.viewportChanged(downtown)
        await map.pendingViewport?.value
        // North to south, and not the selected stop panned out of view.
        #expect(map.stopsInReadingOrder.map(\.id) == ["1108", "575", "431"])
    }

    @Test func theStopsRotorGoesDownATurnedMap() async {
        let map = model()
        // South at the top: the southernmost stop comes first.
        map.viewportChanged(downtown, camera: MapPlace(lat: 47.61, lon: -122.34, distance: 1000, heading: 180))
        await map.pendingViewport?.value
        #expect(map.stopsInReadingOrder.map(\.id) == ["431", "575", "1108"])
    }

    // MARK: Search

    @Test func searchesAfterTypingStops() async {
        let map = model()
        map.query = "p"
        map.query = "pi"
        map.query = "pike"
        await map.pendingSearch?.value
        #expect(service.state.withLock { $0.searches } == ["pike"])
        #expect(map.searchResults.map(\.id) == ["431", "575", "1108"])
        // Each result's line under its name, made once, not on each redraw.
        #expect(map.searchResults.map(\.detail) == [
            "Southbound · Stop 431 · E Line, 21",
            "Northbound · Stop 575 · E Line",
            "Eastbound · Stop 1108 · 10, 11",
        ])
        #expect(map.isSearching)
        #expect(!map.noResults)
    }

    @Test func searchWithNoMatchesSaysSo() async {
        let map = model()
        map.query = "zebra"
        await map.pendingSearch?.value
        #expect(map.noResults)
    }

    @Test func noMatchesIsSaidOnceWhileTheRiderKeepsTyping() async {
        let map = model()
        map.query = "zeb"
        await map.pendingSearch?.value
        let said = map.searchAnnouncement
        #expect(said != nil)
        #expect(said?.text == "No stops match “zeb”.")
        map.query = "zebr"
        await map.pendingSearch?.value
        // Still none: nothing new to say.
        #expect(map.searchAnnouncement == said)
        map.query = "pike"
        await map.pendingSearch?.value
        map.query = "pikez"
        await map.pendingSearch?.value
        // From some stops to none: said again.
        #expect(map.searchAnnouncement != said)
        #expect(map.searchAnnouncement?.text == "No stops match “pikez”.")
    }

    @Test func aStopThatKeepsFailingIsSaidOnceAndQuietly() async {
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        service.state.withLock { $0.failure = .Offline(detail: "down") }
        await map.refresh()
        let said = map.selectionAnnouncement
        #expect(said != nil)
        #expect(said?.text == "Couldn’t connect. Check your internet connection and try again.")
        // Found by a refresh, not something the rider did: it waits its turn.
        #expect(said?.priority == .low)
        await map.refresh()
        #expect(map.selectionAnnouncement == said)
        // The rider tries again: said again.
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectionAnnouncement != said)
    }

    @Test func clearingTheSearchClearsResults() async {
        let map = model()
        map.query = "pike"
        await map.pendingSearch?.value
        map.query = "  "
        #expect(map.searchResults.isEmpty)
        #expect(!map.isSearching)
        #expect(!map.noResults)
    }

    @Test func choosingAResultCentresAndSelectsIt() async {
        let map = model()
        map.query = "4th"
        await map.pendingSearch?.value
        map.choose(fourth)
        #expect(map.selected?.stop == fourth)
        #expect(map.query == "")
        #expect(map.position.region?.center.latitude == fourth.lat)
        #expect(map.position.region?.center.longitude == fourth.lon)
    }

    // MARK: Selection

    @Test func selectingAStopShowsAllItsBuses() async {
        service.state.withLock {
            $0.arrivals["431"] = (0..<5).map { item(minutes: Int64($0 * 4), status: .onTime) }
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selected?.stop == pike)
        #expect(map.selectedRows?.count == 5)
        #expect(map.selectedRows?.first?.minutes == "now")
        #expect(map.selected?.meta == "Southbound · Stop 431")
        #expect(map.selectedRealtimeNote == nil)
    }

    @Test func theSelectedStopShowsItsAlertsUntilItsClosed() async {
        let detour = AlertItem(id: "a1", title: "E Line detour", body: "Buses use 4th Ave.", url: nil)
        let closed = AlertItem(id: "a2", title: "Stop closed", body: nil, url: "https://example.org/closed")
        service.state.withLock { $0.alerts["431"] = [detour, closed] }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectedAlerts == [detour, closed])
        // The next refresh finds one over.
        service.state.withLock { $0.alerts["431"] = [closed] }
        await map.refresh()
        #expect(map.selectedAlerts == [closed])
        // Another stop doesn't start with this one's.
        map.select(fourth)
        #expect(map.selectedAlerts.isEmpty)
        await map.pendingSelection?.value
        #expect(map.selectedAlerts.isEmpty)
        map.closeSelection()
        #expect(map.selectedAlerts.isEmpty)
    }

    @Test func withoutRealtimeTheSelectedStopSaysWhy() async {
        service.state.withLock {
            $0.arrivals["431"] = [item(minutes: 4)]
            $0.realtime = .unavailable(reason: .offline)
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectedRealtimeNote == "Couldn’t connect. Check your internet connection and try again.")
    }

    @Test func theSelectedStopsRoutesInOrderOfArrivalAndFilteringByOne() async {
        service.state.withLock {
            $0.arrivals["431"] = [
                item(route: "10", headsign: "Capitol Hill", minutes: 4),
                item(route: "11", headsign: "Madison Park", minutes: 9),
                item(route: "49", headsign: "University District", minutes: 16),
                item(route: "10", headsign: "Capitol Hill", minutes: 19),
            ]
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectedRoutes == ["10", "11", "49"])
        #expect(map.selectedFilter.isEmpty)
        map.toggleRoute("10")
        #expect(map.filteredSelectedRows.map(\.headsign) == ["Capitol Hill", "Capitol Hill"])
        map.toggleRoute(nil)
        #expect(map.filteredSelectedRows.count == 4)
    }

    @Test func theRoutesRotorJumpsToEachRoutesNextBus() async {
        service.state.withLock {
            $0.arrivals["431"] = [
                item(route: "10", headsign: "Capitol Hill", minutes: 4),
                item(route: "11", headsign: "Madison Park", minutes: 9),
                item(route: "10", headsign: "Capitol Hill", minutes: 12),
                item(route: "49", headsign: "University District", minutes: 16),
            ]
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        let next = map.nextBusOfEachRoute
        #expect(next.map(\.route) == ["10", "11", "49"])
        #expect(next.first?.id == map.filteredSelectedRows.first?.id)
        // Filtered to one route, only it.
        map.toggleRoute("11")
        #expect(map.nextBusOfEachRoute.map(\.route) == ["11"])
    }

    @Test func aFilterForARouteThatsGoneIsDropped() async {
        service.state.withLock { $0.arrivals["431"] = [item(route: "49", minutes: 4), item(route: "10", minutes: 6)] }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        map.toggleRoute("49")
        service.state.withLock { $0.arrivals["431"] = [item(route: "10", minutes: 1)] }
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectedFilter.isEmpty)
        #expect(map.filteredSelectedRows.count == 1)
    }

    @Test func aSavedStopRemembersItsRoutes() async {
        service.state.withLock {
            $0.arrivals["431"] = [
                item(route: "10", minutes: 4), item(route: "11", minutes: 9), item(route: "49", minutes: 16),
            ]
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        // Picked before saving: saving keeps it.
        map.toggleRoute("11")
        map.toggleSave("431")
        map.toggleRoute("49")
        await map.pendingBoard?.value
        #expect(saved.routes["431"] == ["11", "49"])
        #expect(map.board.map { map.rows(for: $0).map(\.route) } == [["11", "49"]])
        map.closeSelection()
        service.state.withLock { $0.arrivals["431"] = [item(route: "10", minutes: 2), item(route: "49", minutes: 16)] }
        map.select(pike)
        await map.pendingSelection?.value
        // 11 has no bus now: still picked, and still there to unpick.
        #expect(map.selectedFilter == ["11", "49"])
        #expect(map.filterRoutes == ["10", "49", "11"])
        #expect(map.filteredSelectedRows.map(\.route) == ["49"])
        map.toggleSave("431")
        #expect(saved.routes.isEmpty)
    }

    @Test func anotherStopStartsUnfiltered() async {
        service.state.withLock { $0.arrivals["431"] = [item(route: "49", minutes: 4)] }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        map.toggleRoute("49")
        map.select(fourth)
        #expect(map.selectedFilter.isEmpty)
    }

    @Test func selectionSaysWhenItsArrivalsHaveLoaded() async {
        let map = model()
        map.select(pike)
        #expect(map.selectedRows == nil)
        await map.pendingSelection?.value
        #expect(map.selectedRows == [])
    }

    @Test func openingASavedStopCentresAndSelectsIt() async {
        let map = model()
        await map.open("1108")
        #expect(map.selected?.stop == fourth)
        #expect(map.position.region?.center.latitude == fourth.lat)
        #expect(!map.sheetExpanded)
    }

    @Test func closingTheSelectionGoesBackToMyStops() async {
        let map = model()
        map.select(pike)
        map.closeSelection()
        #expect(map.selected == nil)
        #expect(map.selectedRows == nil)
    }

    @Test func closingAStopPulledAllTheWayUpBringsThePanelHalfWay() {
        let map = model()
        map.select(pike)
        map.sheetDetent = .large
        map.closeSelection()
        #expect(map.sheetDetent == .medium)
        // Pulled down, it stays down.
        map.select(pike)
        map.sheetDetent = .collapsed
        map.closeSelection()
        #expect(map.sheetDetent == .collapsed)
    }

    @Test func stopMetaSpellsOutDirections() {
        #expect(stopMeta(stop("1", "A", direction: "NE", code: "12")) == "Northeastbound · Stop 12")
        #expect(stopMeta(stop("1", "A", direction: nil, code: nil)) == "Stop 1")
        #expect(stopMeta(stop("1", "A", direction: "W")) == "Westbound · Stop 1")
    }

    // MARK: Saving and My Stops

    @Test func savingAddsToMyStopsInOrder() async {
        let map = model()
        map.toggleSave(fourth.id)
        map.toggleSave(pike.id)
        #expect(saved.ids == ["1108", "431"])
        #expect(map.isSaved("431"))
        await map.refreshBoard()
        #expect(map.board.map(\.id) == ["1108", "431"])
        map.toggleSave(fourth.id)
        await map.refreshBoard()
        #expect(map.board.map(\.id) == ["431"])
        #expect(!map.isSaved("1108"))
    }

    @Test func myStopsGetsEachStopsNumberAndDirectionWithItsTimes() async {
        saved.toggle("431")
        let map = model()
        await map.refreshBoard()
        #expect(map.board.first?.subtitle == "Southbound · Stop 431")
        #expect(service.state.withLock { $0.stopLookups }.isEmpty)
    }

    @Test func myStopsShowsAStopsFirstAlertInALine() async {
        saved.toggle("431")
        saved.toggle("1108")
        service.state.withLock {
            $0.alerts["431"] = [
                AlertItem(id: "a1", title: "E Line detour", body: nil, url: nil),
                AlertItem(id: "a2", title: "Stop closed", body: nil, url: nil),
            ]
        }
        let map = model()
        await map.refreshBoard()
        #expect(map.board.map(\.alert) == ["E Line detour", nil])
    }

    @Test func savingAStopFetchesOnlyItAndUnsavingFetchesNothing() async {
        saved.toggle("431")
        saved.toggle("575")
        let map = model()
        await map.refreshBoard()
        service.state.withLock { $0.multiArrivalCalls = [] }
        map.toggleSave(fourth.id)
        await map.pendingBoard?.value
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["1108"]])
        #expect(map.board.map(\.id) == ["431", "575", "1108"])
        #expect(map.board.last?.subtitle == "Eastbound · Stop 1108")
        map.toggleSave(pikeNorth.id)
        await map.pendingBoard?.value
        #expect(map.board.map(\.id) == ["431", "1108"])
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["1108"]])
    }

    @Test func myStopsFollowsStopsSavedElsewhere() async {
        let map = model()
        await map.refreshBoard()
        // Not through the map: elsewhere in the app.
        saved.toggle("431")
        await map.savedStopsChanged()
        #expect(map.board.map(\.id) == ["431"])
    }

    @Test func theMapsOwnSavesArentRefreshedTwice() async {
        saved.toggle("431")
        let map = model()
        await map.refreshBoard()
        map.toggleSave(fourth.id)
        await map.pendingBoard?.value
        map.toggleSave(pike.id)
        service.state.withLock { $0.multiArrivalCalls = [] }
        await map.savedStopsChanged()
        #expect(service.state.withLock { $0.multiArrivalCalls }.isEmpty)
        #expect(map.board.map(\.id) == ["1108"])
    }

    @Test func aSaveOnTheMapDoesntHideAChangeMadeElsewhere() async {
        saved.toggle(fourth.id)
        let map = model()
        await map.refreshBoard()
        // Saved elsewhere, then the map unsaves another before hearing of it.
        saved.toggle("431")
        map.unsave(fourth.id)
        await map.savedStopsChanged()
        #expect(map.board.map(\.id) == ["431"])
    }

    @Test func unsavingTheLastStopSaysNoneSaved() async {
        saved.toggle("431")
        let map = model()
        await map.refreshBoard()
        map.toggleSave(pike.id)
        #expect(map.board.isEmpty)
        #expect(map.boardStatus == "None saved yet")
    }

    @Test func eachRefreshAsksOnceForMyStopsAndTheSelection() async {
        saved.toggle("431")
        service.state.withLock { $0.arrivals["1108"] = [item(minutes: 4)] }
        let map = model()
        map.select(fourth)
        await map.pendingSelection?.value
        service.state.withLock {
            $0.arrivalCalls = []
            $0.multiArrivalCalls = []
        }
        await map.refresh()
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["431", "1108"]])
        #expect(service.state.withLock { $0.arrivalCalls }.isEmpty)
        #expect(map.board.map(\.id) == ["431"])
        #expect(map.selectedRows?.count == 1)
    }

    @Test func aSelectedStopTheBatchLeavesOutIsAskedForAlone() async {
        // Gone from the schedule: asked alone, the core says why.
        let map = model()
        map.select(stop("gone", "Old Stop"))
        await map.pendingSelection?.value
        service.state.withLock { $0.arrivalCalls = [] }
        await map.refresh()
        #expect(service.state.withLock { $0.multiArrivalCalls }.last == ["gone"])
        #expect(service.state.withLock { $0.arrivalCalls } == ["gone"])
    }

    @Test func myStopsShowsTwoBusesEachOrFourExpanded() async {
        service.state.withLock {
            $0.arrivals["431"] = (0..<6).map { item(minutes: Int64($0 * 4)) }
        }
        saved.toggle("431")
        let map = model()
        await map.refreshBoard()
        let entry = try! #require(map.board.first)
        #expect(entry.title == "3rd Ave & Pike St")
        #expect(entry.subtitle == "Southbound · Stop 431")
        #expect(map.rows(for: entry).count == 2)
        map.sheetExpanded = true
        #expect(map.rows(for: entry).count == 4)
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["431"]])
    }

    @Test func myStopsStatusLine() async {
        let map = model()
        await map.refreshBoard()
        #expect(map.boardStatus == "None saved yet")
        saved.toggle("431")
        await map.refreshBoard()
        #expect(map.boardStatus == "Live · \(ArrivalFormatter(timeZone: seattle, locale: us).time(evening))")
        service.state.withLock { $0.realtime = .unavailable(reason: .offline) }
        await map.refreshBoard()
        #expect(map.boardStatus == "Scheduled times · \(ArrivalFormatter(timeZone: seattle, locale: us).time(evening))")
    }

    @Test func aSavedStopThatLeftTheScheduleSaysSoAndCanBeRemoved() async {
        saved.toggle("gone")
        saved.toggle("431")
        let map = model()
        await map.refreshBoard()
        // Still listed, in the order saved, so the rider can remove it.
        #expect(map.board.map(\.id) == ["gone", "431"])
        let gone = map.board[0]
        #expect(gone.isGone && !map.board[1].isGone)
        #expect(gone.title == "Stop gone")
        #expect(gone.subtitle == "No longer in this agency’s schedule")
        #expect(gone.rows.isEmpty)
        map.unsave("gone")
        // Gone at once; a second tap before the refresh doesn't save it again.
        #expect(map.board.map(\.id) == ["431"])
        map.unsave("gone")
        await map.refreshBoard()
        #expect(map.board.map(\.id) == ["431"])
        #expect(saved.ids == ["431"])
    }

    @Test func myStopsIsntEmptyWhenItsOnlyStopLeftTheSchedule() async {
        saved.toggle("gone")
        let map = model()
        await map.refreshBoard()
        #expect(map.board.map(\.id) == ["gone"])
    }

    // MARK: Refreshing

    @Test func refreshesMyStopsAndTheSelectionEvery30Seconds() async {
        saved.toggle("431")
        let sleeps = Counter()
        let map = MapModel(
            service: service, savedStops: saved,
            formatter: ArrivalFormatter(timeZone: seattle, locale: us),
            sleep: { duration in
                #expect(duration == .seconds(30))
                // Stop at the third wait, after two refreshes.
                if sleeps.increment() == 3 { throw CancellationError() }
            },
            now: { Date(unixTime: evening) }
        )
        map.select(fourth)
        await map.pendingSelection?.value
        let before = service.state.withLock { $0.arrivalCalls.count }
        await map.autoRefresh()
        // My Stops and the selection together, once a refresh.
        #expect(service.state.withLock { $0.multiArrivalCalls } == [["431", "1108"], ["431", "1108"]])
        #expect(service.state.withLock { $0.arrivalCalls.count } == before)
    }
}

/// A thread-safe counter for test callbacks.
final class Counter: Sendable {
    private let value = Mutex(0)

    /// Adds one and returns the new count.
    func increment() -> Int { value.withLock { $0 += 1; return $0 } }

    var count: Int { value.withLock { $0 } }
}

import Synchronization

/// What the locate button can do, by the iPhone's location setting.
@MainActor
struct LocationPermissionTests {
    @Test func restrictedIsntTheRidersToChange() {
        // Screen Time or a managed device: the Settings switch is greyed out,
        // so the advice differs from "you said no".
        #expect(LocationPermission.status(of: .restricted) == .restricted)
        #expect(LocationPermission.status(of: .denied) == .denied)
        #expect(LocationPermission.status(of: .notDetermined) == .notAsked)
        #expect(LocationPermission.status(of: .authorizedWhenInUse) == .allowed)
    }

    @Test func noLocationComingBackSaysSo() {
        let permission = LocationPermission()
        var found: CLLocationCoordinate2D?
        var failed = 0
        permission.waitForLocation(found: { found = $0 }, failed: { failed += 1 })
        permission.locationManager(CLLocationManager(), didFailWithError: CLError(.locationUnknown))
        #expect(failed == 1 && found == nil)
        // Answered once: a late location doesn't move the map after all.
        permission.locationManager(CLLocationManager(), didUpdateLocations: [CLLocation(latitude: 47.6, longitude: -122.3)])
        #expect(found == nil && failed == 1)
    }

    @Test func aLocationIsFoundOnce() {
        let permission = LocationPermission()
        var found: [CLLocationCoordinate2D] = []
        var failed = 0
        permission.waitForLocation(found: { found.append($0) }, failed: { failed += 1 })
        permission.locationManager(CLLocationManager(), didUpdateLocations: [CLLocation(latitude: 47.6, longitude: -122.3)])
        permission.locationManager(CLLocationManager(), didFailWithError: CLError(.locationUnknown))
        #expect(found.map(\.latitude) == [47.6] && failed == 0)
    }

    @Test func turningLocationOffMidRequestSaysNothing() {
        let permission = LocationPermission()
        var failed = 0
        permission.waitForLocation(found: { _ in }, failed: { failed += 1 })
        permission.locationManager(CLLocationManager(), didFailWithError: CLError(.denied))
        #expect(failed == 0)
    }
}

private extension MapCameraPosition {
    /// The camera the map was placed with, as the model saves one.
    var place: MapPlace? {
        camera.map { MapPlace(lat: $0.centerCoordinate.latitude, lon: $0.centerCoordinate.longitude, distance: $0.distance, heading: $0.heading) }
    }
}
