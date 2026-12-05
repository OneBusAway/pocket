import Foundation
import OBAPocketCore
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

    func model() -> MapModel {
        MapModel(
            service: service, savedStops: saved,
            formatter: ArrivalFormatter(timeZone: seattle, locale: us),
            sleep: noSleep, now: { Date(unixTime: evening) }
        )
    }

    // MARK: The viewport

    @Test func startsOnTheAgencysRegion() async {
        let map = model()
        await map.load()
        #expect(map.initialRegion == MapRegion(centerLat: 47.6097, centerLon: -122.3378, latSpan: 0.02, lonSpan: 0.02))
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

    @Test func pinsCarryFormattedAccessibilityText() async throws {
        let map = model()
        map.select(farAway)
        map.viewportChanged(downtown)
        await map.pendingViewport?.value

        let pikePin = try #require(map.pins.first { $0.id == "431" })
        #expect(pikePin.meta == "Southbound · Stop 431")
        #expect(pikePin.numberLabel == "Stop 431")

        let farPin = try #require(map.pins.first { $0.id == "9999" })
        #expect(farPin.meta == "Stop 9999")
        #expect(farPin.numberLabel == "Stop 9999")
        #expect(map.selectedMeta == "Stop 9999")

        map.closeSelection()
        #expect(map.selectedMeta == "")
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
        #expect(map.isSearching)
        #expect(!map.noResults)
    }

    @Test func searchWithNoMatchesSaysSo() async {
        let map = model()
        map.query = "  zebra  "
        await map.pendingSearch?.value
        #expect(map.noResults)
        #expect(map.noResultsMessage == "No stops match “zebra”.")
    }

    @Test func searchResultsCarryFormattedDetails() async throws {
        let routeless = stop("777", "Pike Place", direction: "N", routes: [])
        let customService = FakePocketService(stops: [pike, routeless], setUp: true)
        let map = MapModel(
            service: customService, savedStops: saved,
            formatter: ArrivalFormatter(timeZone: seattle, locale: us),
            sleep: noSleep, now: { Date(unixTime: evening) }
        )
        map.query = "pike"
        await map.pendingSearch?.value
        let withRoutes = try #require(map.searchResults.first { $0.id == "431" })
        #expect(withRoutes.detail == "Southbound · Stop 431 · E Line, 21")
        let withoutRoutes = try #require(map.searchResults.first { $0.id == "777" })
        #expect(withoutRoutes.detail == "Northbound · Stop 777")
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
        #expect(map.selected == fourth)
        #expect(map.query == "")
        #expect(map.focus?.latitude == fourth.lat)
        #expect(map.focus?.longitude == fourth.lon)
    }

    // MARK: Selection

    @Test func selectingAStopShowsAllItsBuses() async {
        service.state.withLock {
            $0.arrivals["431"] = (0..<5).map { item(minutes: Int64($0 * 4), status: .onTime) }
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selected == pike)
        #expect(map.selectedRows?.count == 5)
        #expect(map.selectedRows?.first?.minutes == "now")
        #expect(map.selectedMeta == "Southbound · Stop 431")
        #expect(map.selectedRealtimeNote == nil)
    }

    @Test func withoutRealtimeTheSelectedStopSaysWhy() async {
        service.state.withLock {
            $0.arrivals["431"] = [item(minutes: 4)]
            $0.realtime = .unavailable(message: "Live times aren’t available right now.")
        }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectedRealtimeNote == "Live times aren’t available right now.")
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
        #expect(map.selectedFilter == nil)
        map.selectedFilter = "10"
        #expect(map.filteredSelectedRows.map(\.headsign) == ["Capitol Hill", "Capitol Hill"])
        map.selectedFilter = nil
        #expect(map.filteredSelectedRows.count == 4)
    }

    @Test func aFilterForARouteThatsGoneIsDropped() async {
        service.state.withLock { $0.arrivals["431"] = [item(route: "49", minutes: 4), item(route: "10", minutes: 6)] }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        map.selectedFilter = "49"
        service.state.withLock { $0.arrivals["431"] = [item(route: "10", minutes: 1)] }
        map.select(pike)
        await map.pendingSelection?.value
        #expect(map.selectedFilter == nil)
        #expect(map.filteredSelectedRows.count == 1)
    }

    @Test func anotherStopStartsUnfiltered() async {
        service.state.withLock { $0.arrivals["431"] = [item(route: "49", minutes: 4)] }
        let map = model()
        map.select(pike)
        await map.pendingSelection?.value
        map.selectedFilter = "49"
        map.select(fourth)
        #expect(map.selectedFilter == nil)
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
        #expect(map.selected == fourth)
        #expect(map.focus?.latitude == fourth.lat)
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
        service.state.withLock { $0.realtime = .unavailable(message: "down") }
        await map.refreshBoard()
        #expect(map.boardStatus == "Scheduled times · \(ArrivalFormatter(timeZone: seattle, locale: us).time(evening))")
    }

    @Test func savedStopsMissingFromTheScheduleAreLeftOut() async {
        saved.toggle("gone")
        saved.toggle("431")
        let map = model()
        await map.refreshBoard()
        #expect(map.board.map(\.id) == ["431"])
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
        #expect(service.state.withLock { $0.multiArrivalCalls.count } == 2)
        #expect(service.state.withLock { $0.arrivalCalls.count } - before == 2)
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
