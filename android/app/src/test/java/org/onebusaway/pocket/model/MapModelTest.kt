package org.onebusaway.pocket.model

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.onebusaway.pocket.core.AlertItem
import org.onebusaway.pocket.core.ArrivalStatus
import org.onebusaway.pocket.core.MapRegion
import org.onebusaway.pocket.core.PocketException
import org.onebusaway.pocket.core.RealtimeProblem
import org.onebusaway.pocket.core.RealtimeStatus
import org.onebusaway.pocket.service.Bounds
import org.onebusaway.pocket.service.KeyValueStore
import org.onebusaway.pocket.service.MemoryStore
import org.onebusaway.pocket.service.SavedStops

@OptIn(ExperimentalCoroutinesApi::class)
class MapModelTest {
    private val pike = stop("431", "3rd Ave & Pike St", lat = 47.6097, lon = -122.3378, direction = "S", routes = listOf("E Line", "21"))
    private val pikeNorth = stop("575", "3rd Ave & Pike St", lat = 47.6099, lon = -122.3375, direction = "N")
    private val fourth = stop("1108", "Pike St & 4th Ave", lat = 47.6105, lon = -122.3365, direction = "E", routes = listOf("10", "11"))
    private val farAway = stop("9999", "Redmond Transit Center", lat = 47.67, lon = -122.12, direction = null)
    private val downtown = Bounds(47.60, 47.62, -122.35, -122.33)

    private val service = FakePocketService(listOf(pike, pikeNorth, fourth, farAway), setUp = true)
    private val saved = SavedStops(MemoryStore())
    private val formatter = ArrivalFormatter(SEATTLE, XmlStrings, RiderFormats.US)

    private fun TestScope.model(store: KeyValueStore? = null) =
        MapModel(service, saved, formatter, modelScope(), store) { eveningInstant }

    private val MapModel.now get() = state.value

    // The viewport

    @Test fun startsOnTheAgencysRegion() = runTest {
        val map = model()
        map.load()
        assertEquals(MapRegion(47.6097, -122.3378, 0.02, 0.02), map.now.initialRegion)
    }

    @Test fun reopensWhereTheMapWasLeft() = runTest {
        val store = MemoryStore()
        val first = model(store)
        first.load()
        // A few blocks inside the agency's area.
        first.viewportChanged(Bounds(47.605, 47.607, -122.341, -122.339))
        val next = model(store)
        next.load()
        val region = next.now.initialRegion!!
        assertEquals(47.606, region.centerLat, 1e-9)
        assertEquals(-122.34, region.centerLon, 1e-9)
        assertEquals(0.002, region.latSpan, 1e-9)
        assertEquals(0.002, region.lonSpan, 1e-9)
    }

    @Test fun aPlaceOutsideTheAgencyOpensOnTheAgency() = runTest {
        // Left over from another agency, say, before Change Agency.
        val store = MemoryStore()
        val first = model(store)
        first.load()
        first.viewportChanged(Bounds(40.0, 40.01, -74.0, -73.99))
        val map = model(store)
        map.load()
        assertEquals(MapRegion(47.6097, -122.3378, 0.02, 0.02), map.now.initialRegion)
    }

    @Test fun theMapsFirstMoveAtLaunchKeepsWhereItWasLeft() = runTest {
        val store = MemoryStore()
        val first = model(store)
        first.load()
        first.viewportChanged(Bounds(47.605, 47.607, -122.341, -122.339))
        val next = model(store)
        // The map view rests where it begins, before the map is placed.
        next.viewportChanged(Bounds(-85.0, 85.0, -180.0, 180.0))
        next.load()
        assertEquals(47.606, next.now.initialRegion!!.centerLat, 1e-9)
    }

    @Test fun reopensOnThePartNotUnderThePanel() = runTest {
        val store = MemoryStore()
        val first = model(store)
        first.load()
        first.viewportChanged(Bounds(47.600, 47.610, -122.341, -122.339), shown = Bounds(47.605, 47.607, -122.341, -122.339))
        val next = model(store)
        next.load()
        assertEquals(47.606, next.now.initialRegion!!.centerLat, 1e-9)
        assertEquals(0.002, next.now.initialRegion!!.latSpan, 1e-9)
    }

    @Test fun aForgottenPlaceIsntKeptByTheMapsLastMoves() = runTest {
        val store = MemoryStore()
        val map = model(store)
        map.load()
        map.viewportChanged(Bounds(47.605, 47.607, -122.341, -122.339))
        map.forgetPlace()
        // The map rests once more as Change Agency takes it away.
        map.viewportChanged(Bounds(47.605, 47.607, -122.341, -122.339))
        assertNull(store.getStringList(MapModel.LAST_REGION_KEY))
    }

    @Test fun aShownPartWithNoRoomIsntKept() = runTest {
        val store = MemoryStore()
        val map = model(store)
        map.load()
        map.viewportChanged(Bounds(47.605, 47.607, -122.341, -122.339))
        map.viewportChanged(Bounds(47.60, 47.61, -122.341, -122.339), shown = Bounds(47.607, 47.605, -122.341, -122.339))
        assertEquals(47.606, model(store).also { it.load() }.now.initialRegion!!.centerLat, 1e-9)
        assertEquals(0.002, model(store).also { it.load() }.now.initialRegion!!.latSpan, 1e-9)
    }

    @Test fun movingTheMapLoadsItsStopsOnceItComesToRest() = runTest {
        val map = model()
        map.viewportChanged(Bounds(0.0, 1.0, 0.0, 1.0))
        advanceTimeBy(100)
        map.viewportChanged(Bounds(1.0, 2.0, 1.0, 2.0))
        advanceTimeBy(100)
        map.viewportChanged(downtown)
        advanceUntilIdle()
        assertEquals(listOf(downtown), service.boundsQueries)
        assertEquals(listOf("1108", "431", "575"), map.now.stops.map { it.id }.sorted())
        assertFalse(map.now.showsZoomHint)
    }

    @Test fun tooManyStopsAsksTheRiderToZoomIn() = runTest {
        service.boundsLimitExceeded = true
        val map = model()
        map.viewportChanged(downtown)
        advanceUntilIdle()
        assertTrue(map.now.showsZoomHint)
    }

    @Test fun aFailedViewportKeepsThePinsDrawn() = runTest {
        val map = model()
        map.viewportChanged(downtown)
        advanceUntilIdle()
        service.failure = PocketException.Storage("disk full")
        map.viewportChanged(Bounds(0.0, 1.0, 0.0, 1.0))
        advanceUntilIdle()
        assertEquals(3, map.now.stops.size)
    }

    @Test fun aSelectedStopStaysOnTheMapWhenPannedAway() = runTest {
        val map = model()
        map.select(farAway)
        map.viewportChanged(downtown)
        advanceUntilIdle()
        assertTrue(map.now.pins.any { it.id == "9999" })
    }

    // Search

    @Test fun searchesAfterTypingStops() = runTest {
        val map = model()
        map.setQuery("p")
        map.setQuery("pi")
        map.setQuery("pike")
        advanceUntilIdle()
        assertEquals(listOf("pike"), service.searches)
        assertEquals(listOf("431", "575", "1108"), map.now.searchResults.map { it.id })
        assertTrue(map.now.isSearching)
        assertFalse(map.now.noResults)
    }

    @Test fun searchWithNoMatchesSaysSo() = runTest {
        val map = model()
        map.setQuery("zebra")
        advanceUntilIdle()
        assertTrue(map.now.noResults)
    }

    @Test fun aFailedSearchSaysWhyAndShowsNothing() = runTest {
        val map = model()
        map.setQuery("pike")
        advanceUntilIdle()
        service.failure = PocketException.NotSetUp()
        map.setQuery("pike st")
        advanceUntilIdle()
        assertTrue(map.now.searchResults.isEmpty())
        assertEquals("OneBusAway Pocket isn't set up yet. Choose your transit agency to start.", map.now.searchProblem)
    }

    @Test fun clearingTheSearchClearsResults() = runTest {
        val map = model()
        map.setQuery("pike")
        advanceUntilIdle()
        map.setQuery("  ")
        assertTrue(map.now.searchResults.isEmpty())
        assertFalse(map.now.isSearching)
        assertFalse(map.now.noResults)
    }

    @Test fun choosingAResultCentresAndSelectsIt() = runTest {
        val map = model()
        map.setQuery("4th")
        advanceUntilIdle()
        map.choose(fourth)
        assertEquals(fourth, map.now.selected)
        assertEquals("", map.now.query)
        assertEquals(fourth.lat, map.now.focus!!.latitude, 0.0)
        assertEquals(fourth.lon, map.now.focus!!.longitude, 0.0)
    }

    // Selection

    @Test fun selectingAStopShowsAllItsBuses() = runTest {
        service.arrivals["431"] = (0 until 5).map { item(minutes = it * 4L, status = ArrivalStatus.OnTime) }
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        assertEquals(pike, map.now.selected)
        assertEquals(5, map.now.selectedRows!!.size)
        assertEquals("now", map.now.selectedRows!!.first().minutes)
        assertEquals("Southbound · Stop 431", map.selectedMeta())
        assertNull(map.now.selectedRealtimeNote)
    }

    @Test fun theSelectedStopShowsItsAlertsUntilItsClosed() = runTest {
        val detour = AlertItem("a1", "E Line detour", "Buses use 4th Ave.", null)
        val closed = AlertItem("a2", "Stop closed", null, "https://example.org/closed")
        service.alerts["431"] = listOf(detour, closed)
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        assertEquals(listOf(detour, closed), map.now.selectedAlerts)
        // The next refresh finds one over.
        service.alerts["431"] = listOf(closed)
        map.refresh()
        assertEquals(listOf(closed), map.now.selectedAlerts)
        // Another stop doesn't start with this one's.
        map.select(fourth)
        assertEquals(emptyList<AlertItem>(), map.now.selectedAlerts)
        advanceUntilIdle()
        assertEquals(emptyList<AlertItem>(), map.now.selectedAlerts)
        map.select(pike)
        advanceUntilIdle()
        map.closeSelection()
        assertEquals(emptyList<AlertItem>(), map.now.selectedAlerts)
    }

    @Test fun myStopsShowsAStopsFirstAlertInALine() = runTest {
        saved.toggle("431")
        saved.toggle("1108")
        service.alerts["431"] = listOf(AlertItem("a1", "E Line detour", null, null), AlertItem("a2", "Stop closed", null, null))
        val map = model()
        map.refreshBoard()
        assertEquals(listOf("E Line detour", null), map.now.board.map { it.alert })
    }

    @Test fun withoutRealtimeTheSelectedStopSaysWhy() = runTest {
        service.arrivals["431"] = listOf(item(minutes = 4))
        service.realtime = RealtimeStatus.Unavailable(RealtimeProblem.Offline)
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        assertEquals("Couldn't connect. Check your internet connection and try again.", map.now.selectedRealtimeNote)
    }

    @Test fun theSelectedStopsRoutesInOrderOfArrivalAndFilteringByOne() = runTest {
        service.arrivals["431"] = listOf(
            item(route = "10", headsign = "Capitol Hill", minutes = 4),
            item(route = "11", headsign = "Madison Park", minutes = 9),
            item(route = "49", headsign = "University District", minutes = 16),
            item(route = "10", headsign = "Capitol Hill", minutes = 19),
        )
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        assertEquals(listOf("10", "11", "49"), map.now.selectedRoutes)
        assertTrue(map.now.selectedFilter.isEmpty())
        map.toggleRoute("10")
        assertEquals(listOf("Capitol Hill", "Capitol Hill"), map.now.filteredSelectedRows.map { it.headsign })
        map.toggleRoute(null)
        assertEquals(4, map.now.filteredSelectedRows.size)
    }

    @Test fun aFilterForARouteThatsGoneIsDropped() = runTest {
        service.arrivals["431"] = listOf(item(route = "49", minutes = 4), item(route = "10", minutes = 6))
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        map.toggleRoute("49")
        service.arrivals["431"] = listOf(item(route = "10", minutes = 1))
        map.select(pike)
        advanceUntilIdle()
        assertTrue(map.now.selectedFilter.isEmpty())
        assertEquals(1, map.now.filteredSelectedRows.size)
    }

    @Test fun aSavedStopRemembersItsRoutes() = runTest {
        service.arrivals["431"] = listOf(item(route = "10", minutes = 4), item(route = "11", minutes = 9), item(route = "49", minutes = 16))
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        // Picked before saving: saving keeps it.
        map.toggleRoute("11")
        map.toggleSave("431")
        map.toggleRoute("49")
        advanceUntilIdle()
        assertEquals(setOf("11", "49"), saved.routes.value["431"])
        assertEquals(listOf(listOf("11", "49")), map.now.board.map { stop -> map.now.rows(stop).map { it.route } })
        map.closeSelection()
        service.arrivals["431"] = listOf(item(route = "10", minutes = 2), item(route = "49", minutes = 16))
        map.select(pike)
        advanceUntilIdle()
        // 11 has no bus now: still picked, and still there to unpick.
        assertEquals(setOf("11", "49"), map.now.selectedFilter)
        assertEquals(listOf("10", "49", "11"), map.now.filterRoutes)
        assertEquals(listOf("49"), map.now.filteredSelectedRows.map { it.route })
        map.toggleSave("431")
        assertTrue(saved.routes.value.isEmpty())
    }

    @Test fun savedRoutesSurviveARelaunch() {
        val store = MemoryStore()
        val first = SavedStops(store)
        // Not a saved stop: nothing to remember.
        first.setRoutes("431", setOf("10"))
        assertTrue(first.routes.value.isEmpty())
        first.toggle("431")
        first.setRoutes("431", setOf("E Line", "10"))
        assertEquals(mapOf("431" to setOf("10", "E Line")), SavedStops(store).routes.value)
        first.removeAll()
        assertTrue(SavedStops(store).routes.value.isEmpty())
    }

    @Test fun anotherStopStartsUnfiltered() = runTest {
        service.arrivals["431"] = listOf(item(route = "49", minutes = 4))
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        map.toggleRoute("49")
        map.select(fourth)
        assertTrue(map.now.selectedFilter.isEmpty())
    }

    @Test fun selectionSaysWhenItsArrivalsHaveLoaded() = runTest {
        val map = model()
        map.select(pike)
        assertNull(map.now.selectedRows)
        advanceUntilIdle()
        assertEquals(emptyList<ArrivalRow>(), map.now.selectedRows)
    }

    @Test fun aFailedRefreshKeepsTheTimesAndSaysWhy() = runTest {
        service.arrivals["431"] = listOf(item(minutes = 4))
        val map = model()
        map.select(pike)
        advanceUntilIdle()
        service.failure = PocketException.Offline("dns error")
        map.refresh()
        assertEquals(1, map.now.selectedRows!!.size)
        assertEquals("Couldn't connect. Check your internet connection and try again.", map.now.selectionProblem)
    }

    @Test fun openingASavedStopCentresAndSelectsIt() = runTest {
        val map = model()
        map.setSheetExpanded(true)
        map.open("1108")
        assertEquals(fourth, map.now.selected)
        assertEquals(fourth.lat, map.now.focus!!.latitude, 0.0)
        assertFalse(map.now.sheetExpanded)
    }

    @Test fun closingTheSelectionGoesBackToMyStopsHalfWay() = runTest {
        val map = model()
        map.select(pike)
        map.setSheetExpanded(true)
        map.closeSelection()
        assertNull(map.now.selected)
        assertNull(map.now.selectedRows)
        assertFalse(map.now.sheetExpanded)
    }

    @Test fun stopMetaSpellsOutDirections() {
        assertEquals("Northeastbound · Stop 12", stopMeta(stop("1", "A", direction = "NE", code = "12"), XmlStrings))
        assertEquals("Stop 1", stopMeta(stop("1", "A", direction = null, code = null), XmlStrings))
        assertEquals("Westbound · Stop 1", stopMeta(stop("1", "A", direction = "w"), XmlStrings))
        assertEquals("Stop 1", stopMeta(stop("1", "A", direction = "Up"), XmlStrings))
    }

    // Saving and My Stops

    @Test fun savingAddsToMyStopsInOrder() = runTest {
        val map = model()
        map.toggleSave(fourth.id)
        map.toggleSave(pike.id)
        assertEquals(listOf("1108", "431"), saved.ids.value)
        assertTrue(map.now.isSaved("431"))
        advanceUntilIdle()
        assertEquals(listOf("1108", "431"), map.now.board.map { it.id })
        map.toggleSave(fourth.id)
        advanceUntilIdle()
        assertEquals(listOf("431"), map.now.board.map { it.id })
        assertFalse(map.now.isSaved("1108"))
    }

    @Test fun myStopsGetsEachStopsNumberAndDirectionWithItsTimes() = runTest {
        saved.toggle("431")
        val map = model()
        map.refreshBoard()
        assertEquals("Southbound · Stop 431", map.now.board.first().subtitle)
        assertEquals(emptyList<String>(), service.stopLookups)
    }

    @Test fun savingAStopFetchesOnlyItAndUnsavingFetchesNothing() = runTest {
        saved.toggle("431")
        saved.toggle("575")
        val map = model()
        map.refreshBoard()
        service.multiArrivalCalls.clear()
        map.toggleSave(fourth.id)
        advanceUntilIdle()
        assertEquals(listOf(listOf("1108")), service.multiArrivalCalls)
        assertEquals(listOf("431", "575", "1108"), map.now.board.map { it.id })
        assertEquals("Eastbound · Stop 1108", map.now.board.last().subtitle)
        map.toggleSave(pikeNorth.id)
        advanceUntilIdle()
        assertEquals(listOf("431", "1108"), map.now.board.map { it.id })
        assertEquals(listOf(listOf("1108")), service.multiArrivalCalls)
    }

    @Test fun unsavingTheLastStopSaysNoneSaved() = runTest {
        saved.toggle("431")
        val map = model()
        map.refreshBoard()
        map.toggleSave(pike.id)
        assertEquals(emptyList<String>(), map.now.board.map { it.id })
        assertEquals("None saved yet", map.now.boardStatus)
    }

    @Test fun eachRefreshAsksOnceForMyStopsAndTheSelection() = runTest {
        saved.toggle("431")
        service.arrivals["1108"] = listOf(item(minutes = 4))
        val map = model()
        map.select(fourth)
        runCurrent()
        service.arrivalCalls.clear()
        service.multiArrivalCalls.clear()
        map.refresh()
        assertEquals(listOf(listOf("431", "1108")), service.multiArrivalCalls)
        assertEquals(emptyList<String>(), service.arrivalCalls)
        assertEquals(listOf("431"), map.now.board.map { it.id })
        assertEquals(1, map.now.selectedRows?.size)
    }

    @Test fun aSelectedStopTheBatchLeavesOutIsAskedForAlone() = runTest {
        // Gone from the schedule: asked alone, the core says why.
        val map = model()
        map.select(stop("gone", "Old Stop"))
        runCurrent()
        service.arrivalCalls.clear()
        map.refresh()
        assertEquals(listOf("gone"), service.multiArrivalCalls.last())
        assertEquals(listOf("gone"), service.arrivalCalls)
    }

    @Test fun myStopsShowsTwoBusesEachOrFourExpanded() = runTest {
        service.arrivals["431"] = (0 until 6).map { item(minutes = it * 4L) }
        saved.toggle("431")
        val map = model()
        map.refreshBoard()
        val entry = map.now.board.first()
        assertEquals("3rd Ave & Pike St", entry.title)
        assertEquals("Southbound · Stop 431", entry.subtitle)
        assertEquals(2, map.now.rows(entry).size)
        map.setSheetExpanded(true)
        assertEquals(4, map.now.rows(entry).size)
        assertEquals(listOf(listOf("431")), service.multiArrivalCalls)
    }

    @Test fun myStopsStatusLine() = runTest {
        val map = model()
        map.refreshBoard()
        assertEquals("None saved yet", map.now.boardStatus)
        saved.toggle("431")
        map.refreshBoard()
        assertEquals("Live · 8:52 PM", map.now.boardStatus)
        service.realtime = RealtimeStatus.Unavailable(RealtimeProblem.Offline)
        map.refreshBoard()
        assertEquals("Scheduled times · 8:52 PM", map.now.boardStatus)
        service.failure = PocketException.Offline("dns error")
        map.refreshBoard()
        assertEquals("Couldn’t get times", map.now.boardStatus)
    }

    @Test fun aSavedStopThatLeftTheScheduleSaysSoAndCanBeRemoved() = runTest {
        saved.toggle("gone")
        saved.toggle("431")
        val map = model()
        map.refreshBoard()
        // Still listed, in the order saved, so the rider can remove it.
        assertEquals(listOf("gone", "431"), map.now.board.map { it.id })
        val gone = map.now.board[0]
        assertTrue(gone.isGone)
        assertFalse(map.now.board[1].isGone)
        assertEquals("Stop gone", gone.title)
        assertEquals("No longer in this agency’s schedule", gone.subtitle)
        assertTrue(gone.rows.isEmpty())
        map.unsave("gone")
        // Gone at once; a second tap before the refresh doesn't save it again.
        assertEquals(listOf("431"), map.now.board.map { it.id })
        map.unsave("gone")
        advanceUntilIdle()
        assertEquals(listOf("431"), map.now.board.map { it.id })
        assertEquals(listOf("431"), saved.ids.value)
    }

    @Test fun myStopsIsntEmptyWhenItsOnlyStopLeftTheSchedule() = runTest {
        saved.toggle("gone")
        val map = model()
        map.refreshBoard()
        assertEquals(listOf("gone"), map.now.board.map { it.id })
    }

    // Refreshing

    @Test fun refreshesMyStopsAndTheSelectionEvery30Seconds() = runTest {
        saved.toggle("431")
        val map = model()
        map.select(fourth)
        runCurrent()
        val before = service.arrivalCalls.size
        val refreshing = launch { map.autoRefresh() }
        advanceTimeBy(29_999)
        assertEquals(0, service.multiArrivalCalls.size)
        advanceTimeBy(30_002)
        // My Stops and the selection together, once a refresh.
        assertEquals(listOf(listOf("431", "1108"), listOf("431", "1108")), service.multiArrivalCalls)
        assertEquals(before, service.arrivalCalls.size)
        refreshing.cancel()
        advanceTimeBy(60_000)
        assertEquals(2, service.multiArrivalCalls.size)
    }
}
