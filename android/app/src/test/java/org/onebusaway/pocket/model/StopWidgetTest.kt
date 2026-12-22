package org.onebusaway.pocket.model

import java.time.Instant
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.onebusaway.pocket.core.ArrivalStatus
import org.onebusaway.pocket.core.PocketException
import org.onebusaway.pocket.core.RealtimeProblem
import org.onebusaway.pocket.core.RealtimeStatus

class StopWidgetTest {
    private val now: Instant = Instant.ofEpochSecond(EVENING)
    private val formatter = ArrivalFormatter(SEATTLE, XmlStrings, RiderFormats.US)

    private fun timeline(service: FakePocketService?, saved: List<String>) =
        StopWidgetTimeline(service, saved, XmlStrings, RiderFormats.US, SEATTLE)

    @Test fun withNoScheduleItAsksToSetUp() = runTest {
        assertEquals(StopWidgetContent.NotSetUp, timeline(null, listOf("431")).content(null, now))
        assertEquals(StopWidgetContent.NotSetUp, timeline(FakePocketService(listOf(pike)), listOf("431")).content(null, now))
    }

    @Test fun onlyThePickedRoutesAreShown() = runTest {
        // Enough of another route's buses to fill the widget by themselves.
        val service = FakePocketService(listOf(pike), setUp = true)
        service.arrivals["431"] = (1..StopWidgetTimeline.SHOWN_BUSES).map { item(route = "10", minutes = it.toLong()) } +
            item(route = "49", minutes = 30)
        val timeline = StopWidgetTimeline(service, listOf("431"), XmlStrings, RiderFormats.US, SEATTLE, mapOf("431" to setOf("49")))
        val content = timeline.content(null, now) as StopWidgetContent.Board
        assertEquals(listOf("49"), content.board.rows.map { it.route })
    }

    @Test fun withNoSavedStopsItAsksToSaveOne() = runTest {
        val service = FakePocketService(listOf(pike), setUp = true)
        assertEquals(StopWidgetContent.NoSavedStops, timeline(service, emptyList()).content(null, now))
    }

    @Test fun showsTheChosenStopWhileItsSavedElseTheFirst() = runTest {
        val service = FakePocketService(listOf(pike, fourth), setUp = true)
        val chosen = timeline(service, listOf("431", "1108")).content("1108", now) as StopWidgetContent.Board
        assertEquals("1108", chosen.board.stopId)
        assertEquals("Pike St & 4th Ave", chosen.board.title)
        // Unsaved since: the first saved stop.
        val first = timeline(service, listOf("431")).content("1108", now) as StopWidgetContent.Board
        assertEquals("431", first.board.stopId)
        val unchosen = timeline(service, listOf("1108", "431")).content(null, now) as StopWidgetContent.Board
        assertEquals("1108", unchosen.board.stopId)
    }

    @Test fun aFailedReadIsUnavailableAndStillLinksToTheStop() = runTest {
        val service = FakePocketService(listOf(pike), setUp = true)
        service.isSetUp = true
        service.failure = PocketException.Storage("disk full")
        val content = timeline(service, listOf("431")).content(null, now)
        // isSetUp isn't scripted to fail, arrivals is.
        assertEquals(StopWidgetContent.Unavailable("431"), content)
        assertEquals("obapocket://stop?id=431", content.link)
    }

    @Test fun byDefaultASavedStopThatLeftTheScheduleGivesWayToTheNext() = runTest {
        val service = FakePocketService(listOf(pike, fourth), setUp = true)
        val content = timeline(service, listOf("999", "1108", "431")).content(null, now) as StopWidgetContent.Board
        assertEquals("1108", content.board.stopId)
        // The rest asked for only once the first proved gone.
        assertEquals(listOf(listOf("999"), listOf("1108", "431")), service.multiArrivalCalls)
        service.multiArrivalCalls.clear()
        timeline(service, listOf("1108", "431")).content(null, now)
        assertEquals(listOf(listOf("1108")), service.multiArrivalCalls)
    }

    @Test fun aFailureAfterTheFirstSavedStopProvedGoneIsAboutTheNext() = runTest {
        val service = FakePocketService(listOf(pike, fourth), setUp = true)
        service.failingStops += "1108"
        val content = timeline(service, listOf("999", "1108", "431")).content(null, now)
        assertEquals(StopWidgetContent.Unavailable("1108"), content)
        assertEquals("obapocket://stop?id=1108", content.link)
    }

    @Test fun aChosenStopThatLeftTheScheduleSaysSo() = runTest {
        // Gone for good, not a passing problem. A tap opens the app, not
        // a stop the map can't show.
        val service = FakePocketService(listOf(pike), setUp = true)
        val content = timeline(service, listOf("431", "999")).content("999", now)
        assertEquals(StopWidgetContent.Gone("999"), content)
        assertNull(content.link)
        // Every saved stop gone: the first of them.
        assertEquals(StopWidgetContent.Gone("998"), timeline(service, listOf("998", "999")).content(null, now))
    }

    @Test fun boardHasLiveStatusTimeAndALink() = runTest {
        val service = FakePocketService(listOf(pike), setUp = true)
        service.arrivals["431"] = listOf(item(scheduled = EVENING + 240, predicted = EVENING + 240, minutes = 4, status = ArrivalStatus.OnTime))
        val content = timeline(service, listOf("431")).content(null, now) as StopWidgetContent.Board
        assertTrue(content.board.isLive)
        assertEquals(formatter.time(EVENING), content.board.asOf)
        assertEquals("As of ${formatter.time(EVENING)}", content.board.status)
        assertEquals("4 min", content.board.rows.single().minutes)
        assertEquals("obapocket://stop?id=431", content.link)

        service.realtime = RealtimeStatus.Unavailable(RealtimeProblem.Offline)
        val scheduled = timeline(service, listOf("431")).content(null, now) as StopWidgetContent.Board
        assertFalse(scheduled.board.isLive)
        // The timetable's minutes can be minutes off the app's live ones:
        // the widget says so, as My Stops does.
        assertEquals("Scheduled times · ${formatter.time(EVENING)}", scheduled.board.status)
    }

    @Test fun noBusesIsABoardWithNoRows() = runTest {
        val service = FakePocketService(listOf(pike), setUp = true)
        val content = timeline(service, listOf("431")).content(null, now) as StopWidgetContent.Board
        assertTrue(content.board.rows.isEmpty())
        assertNull(content.board.split())
    }

    @Test fun rowsDropGoneBusesAndStopAtFourComing() {
        val arrivals = listOf(
            item(scheduled = EVENING - 120, minutes = -2),
            item(route = "D Line", scheduled = EVENING + 60, minutes = 1),
            item(route = "X", scheduled = EVENING + 120, minutes = 2, status = ArrivalStatus.Canceled),
            item(route = "C Line", scheduled = EVENING + 300, minutes = 5),
            item(route = "21", scheduled = EVENING + 600, minutes = 10),
            item(route = "40", scheduled = EVENING + 900, minutes = 15),
            item(route = "62", scheduled = EVENING + 1200, minutes = 20),
        )
        val rows = StopWidgetTimeline.rows(arrivals, now, formatter)
        // Gone dropped; the canceled one kept but not counted.
        assertEquals(listOf("D Line", "X", "C Line", "21", "40"), rows.map { it.route })
        assertEquals(4, rows.count { !it.isCanceled })
    }

    @Test fun rowsCountMinutesFromTheRefresh() {
        val later = now.plusSeconds(150)
        val rows = StopWidgetTimeline.rows(listOf(item(scheduled = EVENING + 300, predicted = EVENING + 420, minutes = 7)), later, formatter)
        // 270 s from the refresh: rounded as the core rounds, 5 min.
        assertEquals("5 min", rows.single().minutes)
    }

    @Test fun countedRoundsLikeTheCore() {
        val bus = item(scheduled = EVENING + 89)
        assertEquals(1L, bus.counted(now).minutesUntil)
        assertEquals(2L, item(scheduled = EVENING + 90).counted(now).minutesUntil)
        assertEquals(-1L, item(scheduled = EVENING - 31).counted(now).minutesUntil)
        assertEquals(0L, item(scheduled = EVENING - 29).counted(now).minutesUntil)
    }

    @Test fun splitListsOnlyBusesAfterTheNextOne() {
        // A canceled bus due before the next one, listed under it, would
        // read as coming after it.
        val rows = StopWidgetTimeline.rows(
            listOf(
                item(route = "X", scheduled = EVENING + 60, status = ArrivalStatus.Canceled),
                item(route = "E Line", scheduled = EVENING + 120),
                item(route = "Y", scheduled = EVENING + 150, status = ArrivalStatus.Canceled),
                item(route = "D Line", scheduled = EVENING + 180),
            ),
            now, formatter,
        )
        val (first, rest) = StopWidgetBoard("431", "3rd Ave & Pike St", rows, true, "8:52 PM", "As of 8:52 PM").split()!!
        assertEquals("E Line", first.route)
        assertEquals(listOf("Y", "D Line"), rest.map { it.route })
    }

    @Test fun linksRoundTrip() {
        assertEquals("obapocket://stop?id=431", PocketLink.stop("431"))
        assertEquals("431", PocketLink.stopId("obapocket://stop?id=431"))
        assertEquals("1_431 & co", PocketLink.stopId(PocketLink.stop("1_431 & co")))
        assertNull(PocketLink.stopId("obapocket://stop?id="))
        assertNull(PocketLink.stopId("obapocket://map?id=431"))
        assertNull(PocketLink.stopId("https://stop?id=431"))
        assertNull(PocketLink.stopId(null))
        assertNull(PocketLink.stopId("not a link"))
    }
}
