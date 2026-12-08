package org.onebusaway.pocket.model

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedKey
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.core.KeyedRealtime
import org.onebusaway.pocket.core.PocketException
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.core.RealtimeCheck
import org.onebusaway.pocket.core.RealtimeProblem
import org.onebusaway.pocket.core.RealtimeStatus

@OptIn(ExperimentalCoroutinesApi::class)
class SettingsModelTest {
    private val service = FakePocketService(setUp = true)

    private fun settings() = SettingsModel(service, XmlStrings, RiderFormats.US, now = { eveningInstant }, deviceZone = SEATTLE)

    @Test fun showsTheFeed() = runTest {
        val settings = settings()
        settings.load()
        val state = settings.state.value
        assertEquals("King County Metro", state.agencyName)
        assertEquals("Real-time working · fetched 12 seconds ago", settings.realtimeLine())
        assertEquals("Updated today, 7:52 PM", state.scheduleLine)
        assertEquals("51.3 MB", state.storage)
    }

    @Test fun realtimeLines() = runTest {
        val settings = settings()
        service.feedStatus = service.feedStatus.copy(lastRealtime = RealtimeCheck(EVENING - 120, RealtimeStatus.Unavailable(RealtimeProblem.Offline)))
        settings.load()
        assertEquals("Couldn't connect. Check your internet connection and try again. · checked 2 minutes ago", settings.realtimeLine())
        service.feedStatus = service.feedStatus.copy(lastRealtime = RealtimeCheck(EVENING - 7_200, RealtimeStatus.Available))
        settings.load()
        assertEquals("Real-time working · fetched 2 hours ago", settings.realtimeLine())
        service.feedStatus = service.feedStatus.copy(lastRealtime = RealtimeCheck(EVENING, RealtimeStatus.NotConfigured))
        settings.load()
        assertEquals("No real-time: times come from the schedule", settings.realtimeLine())
        service.feedStatus = service.feedStatus.copy(lastRealtime = null)
        settings.load()
        assertEquals("Real-time not checked yet", settings.realtimeLine())
    }

    @Test fun theFetchTimeKeepsCountingWhileSettingsIsOpen() = runTest {
        var clock = eveningInstant
        val settings = SettingsModel(service, XmlStrings, RiderFormats.US, now = { clock }, deviceZone = SEATTLE)
        settings.load()
        assertEquals("Real-time working · fetched 12 seconds ago", settings.realtimeLine())
        clock = clock.plusSeconds(60)
        assertEquals("Real-time working · fetched 1 minute ago", settings.realtimeLine())
    }

    @Test fun aFetchThisMomentIsJustNow() = runTest {
        val settings = settings()
        // Even a moment ahead of the phone's clock.
        service.feedStatus = service.feedStatus.copy(lastRealtime = RealtimeCheck(EVENING + 1, RealtimeStatus.Available))
        settings.load()
        assertEquals("Real-time working · fetched just now", settings.realtimeLine())
    }

    @Test fun olderSchedulesShowTheirDate() = runTest {
        service.feedStatus = service.feedStatus.copy(importedAt = EVENING - 86_400)
        val settings = settings()
        settings.load()
        assertEquals("Updated yesterday, 8:52 PM", settings.state.value.scheduleLine)
        service.feedStatus = service.feedStatus.copy(importedAt = EVENING - 10 * 86_400)
        settings.load()
        assertEquals("Updated Nov 21, 8:52 PM", settings.state.value.scheduleLine)
    }

    @Test fun agencyWithoutANameFallsBackToTheFeedsHost() = runTest {
        service.feedStatus = service.feedStatus.copy(agencyName = null)
        val settings = settings()
        settings.load()
        assertEquals("metro.kingcounty.gov", settings.state.value.agencyName)
    }

    @Test fun anUnreadableFeedSaysWhy() = runTest {
        service.failure = PocketException.NotSetUp()
        val settings = settings()
        settings.load()
        assertEquals("OneBusAway Pocket isn't set up yet. Choose your transit agency to start.", settings.state.value.problem)
    }

    @Test fun updateNowRunsSetupWithTheSavedLinksAndTellsTheMap() = runTest {
        service.savedConfig = SEATTLE_PRESET
        val settings = settings()
        var updated = 0
        settings.onUpdated = { updated += 1 }
        settings.load()
        settings.updateNow()
        assertEquals(listOf(SEATTLE_PRESET), service.setupConfigs)
        assertEquals(1, updated)
        assertNull(settings.state.value.updateFailure)
        assertFalse(settings.isUpdating)
    }

    @Test fun aFailedUpdateSaysWhy() = runTest {
        service.savedConfig = SEATTLE_PRESET
        service.setupScript = { _, _ -> throw PocketException.Offline("dns error") }
        val settings = settings()
        var updated = 0
        settings.onUpdated = { updated += 1 }
        settings.updateNow()
        assertEquals("Couldn't connect. Check your internet connection and try again.", settings.state.value.updateFailure)
        assertEquals(0, updated)
    }

    @Test fun withoutSavedLinksThereIsNothingToUpdate() = runTest {
        val settings = settings()
        settings.updateNow()
        assertEquals(emptyList<Any>(), service.setupConfigs)
    }

    // Real-Time

    private val scheduleOnly = FeedConfig("https://keyed.example/gtfs.zip", null, emptyList())
    private val keyedAgency = CatalogFeed(
        "mdb-2", "Keyed Transit", "Springfield", "US", false, scheduleOnly,
        KeyedRealtime("https://rt.example/tu.pb", null, KeyPlacement.HEADER, "x-api-key", "https://rt.example/keys"),
    )

    /** Settings on an agency set up with its schedule alone, whose real-time needs a key. */
    private suspend fun keyedSettings(): SettingsModel {
        service.catalog = listOf(keyedAgency)
        service.feedStatus = service.feedStatus.copy(config = scheduleOnly, lastRealtime = RealtimeCheck(EVENING - 60, RealtimeStatus.NotConfigured))
        return settings().also { it.load() }
    }

    @Test fun realTimeIsAddedOrChanged() = runTest {
        val settings = settings()
        // Not before the feed has loaded.
        settings.editRealtime()
        assertNull(settings.state.value.realtimeEdit)
        settings.load()
        assertTrue(settings.state.value.hasRealtime)
        service.feedStatus = service.feedStatus.copy(lastRealtime = RealtimeCheck(EVENING, RealtimeStatus.Unavailable(RealtimeProblem.Offline)))
        settings.load()
        assertTrue(settings.state.value.hasRealtime)
        service.feedStatus = service.feedStatus.copy(lastRealtime = RealtimeCheck(EVENING, RealtimeStatus.NotConfigured))
        settings.load()
        assertFalse(settings.state.value.hasRealtime)
    }

    @Test fun realTimeOpensOnTheSavedLinksAndKey() = runTest {
        val key = FeedKey(KeyPlacement.QUERY, "api_key", "secret")
        service.feedStatus = service.feedStatus.copy(config = SEATTLE_PRESET.copy(realtimeKey = key))
        val settings = settings()
        settings.load()
        settings.editRealtime()
        val edit = settings.state.value.realtimeEdit!!
        assertEquals(
            RealtimeForm(tripUpdatesUrl = SEATTLE_PRESET.tripUpdatesUrl!!, key = "secret", keyName = "api_key", keyPlacement = KeyPlacement.QUERY),
            edit.form,
        )
        assertNull(edit.keyInfoUrl)
        settings.closeRealtime()
        assertNull(settings.state.value.realtimeEdit)
    }

    @Test fun anAgencyFromTheListOpensOnItsLinksAndWhereToGetAKey() = runTest {
        val settings = keyedSettings()
        settings.editRealtime()
        val edit = settings.state.value.realtimeEdit!!
        assertEquals(RealtimeForm(tripUpdatesUrl = "https://rt.example/tu.pb", keyName = "x-api-key"), edit.form)
        assertEquals("https://rt.example/keys", edit.keyInfoUrl)
    }

    @Test fun savingRealTimeThatWorksClosesAndTellsTheMap() = runTest {
        val settings = keyedSettings()
        var updated = 0
        settings.onUpdated = { updated += 1 }
        settings.editRealtime()
        settings.updateRealtime(settings.state.value.realtimeEdit!!.form.copy(key = " k3y "))
        assertTrue(settings.saveRealtime())
        assertEquals(
            listOf(RealtimeFeeds("https://rt.example/tu.pb", null, FeedKey(KeyPlacement.HEADER, "x-api-key", "k3y"))),
            service.realtimeFeeds,
        )
        // Nothing was downloaded again.
        assertEquals(emptyList<FeedConfig>(), service.setupConfigs)
        val state = settings.state.value
        assertNull(state.realtimeEdit)
        assertTrue(state.hasRealtime)
        assertEquals("Real-time working · fetched just now", settings.realtimeLine())
        assertEquals(1, updated)
    }

    @Test fun clearingRealTimeClosesToo() = runTest {
        val settings = settings()
        settings.load()
        settings.editRealtime()
        settings.updateRealtime(RealtimeForm())
        assertTrue(settings.saveRealtime())
        assertEquals(listOf(RealtimeFeeds(null, null, null)), service.realtimeFeeds)
        assertNull(settings.state.value.realtimeEdit)
        assertFalse(settings.state.value.hasRealtime)
        assertEquals("No real-time: times come from the schedule", settings.realtimeLine())
    }

    @Test fun aFormWithProblemsIsntSaved() = runTest {
        val settings = keyedSettings()
        settings.editRealtime()
        // The agency's links, and no key.
        assertFalse(settings.saveRealtime())
        val edit = settings.state.value.realtimeEdit!!
        assertTrue(edit.showsErrors)
        assertFalse(edit.isSaving)
        assertEquals(emptyList<RealtimeFeeds>(), service.realtimeFeeds)
    }

    @Test fun aKeyTheServerRefusesSaysSoAndStaysOpen() = runTest {
        val settings = keyedSettings()
        var updated = 0
        settings.onUpdated = { updated += 1 }
        settings.editRealtime()
        settings.updateRealtime(settings.state.value.realtimeEdit!!.form.copy(key = "wrong"))
        for (status in listOf<UShort>(401u, 403u)) {
            service.realtimeCheck = RealtimeStatus.Unavailable(RealtimeProblem.ServerError(status))
            assertTrue(settings.saveRealtime())
            val edit = settings.state.value.realtimeEdit!!
            assertEquals("The server didn’t accept this key. Check it and try again.", edit.problem)
            assertFalse(edit.isSaving)
        }
        // Saved all the same, so Settings and the map show how it is now.
        assertEquals(2, service.realtimeFeeds.size)
        assertEquals(2, updated)
        assertEquals(RealtimeStatus.Unavailable(RealtimeProblem.ServerError(403u)), settings.state.value.lastRealtime?.status)
        // A corrected key closes it.
        service.realtimeCheck = null
        settings.updateRealtime(settings.state.value.realtimeEdit!!.form.copy(key = "right"))
        settings.saveRealtime()
        assertNull(settings.state.value.realtimeEdit)
    }

    @Test fun otherRealTimeProblemsAreWordedAsEverywhereElse() = runTest {
        val settings = keyedSettings()
        settings.editRealtime()
        settings.updateRealtime(settings.state.value.realtimeEdit!!.form.copy(key = "k3y"))
        service.realtimeCheck = RealtimeStatus.Unavailable(RealtimeProblem.Offline)
        settings.saveRealtime()
        assertEquals("Couldn't connect. Check your internet connection and try again.", settings.state.value.realtimeEdit?.problem)
        // A 401 with no key given isn't about a key.
        service.realtimeCheck = RealtimeStatus.Unavailable(RealtimeProblem.ServerError(401u))
        settings.updateRealtime(RealtimeForm(tripUpdatesUrl = "https://rt.example/tu.pb"))
        settings.saveRealtime()
        val problem = settings.state.value.realtimeEdit?.problem
        assertNotNull(problem)
        assertFalse(problem == "The server didn’t accept this key. Check it and try again.")
    }

    @Test fun realTimeThatCantBeSavedSaysWhyAndChangesNothing() = runTest {
        val settings = keyedSettings()
        var updated = 0
        settings.onUpdated = { updated += 1 }
        settings.editRealtime()
        settings.updateRealtime(settings.state.value.realtimeEdit!!.form.copy(key = "k3y"))
        service.realtimeFailure = PocketException.NotSetUp()
        assertTrue(settings.saveRealtime())
        val edit = settings.state.value.realtimeEdit!!
        assertEquals("OneBusAway Pocket isn't set up yet. Choose your transit agency to start.", edit.problem)
        assertFalse(edit.isSaving)
        assertEquals(0, updated)
        assertFalse(settings.state.value.hasRealtime)
    }

    @Test fun realTimeStaysOpenWhileItSaves() = runTest {
        val settings = keyedSettings()
        settings.editRealtime()
        settings.updateRealtime(settings.state.value.realtimeEdit!!.form.copy(key = "k3y"))
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        settings.onUpdated = { gate.await() }
        service.realtimeCheck = RealtimeStatus.Unavailable(RealtimeProblem.Offline)
        val saving = launch { settings.saveRealtime() }
        runCurrent()
        assertTrue(settings.state.value.realtimeEdit!!.isSaving)
        settings.closeRealtime()
        assertNotNull(settings.state.value.realtimeEdit)
        gate.complete(Unit)
        saving.join()
        assertFalse(settings.state.value.realtimeEdit!!.isSaving)
    }

    @Test fun realTimeCantBeChangedDuringUpdateNow() = runTest {
        service.savedConfig = SEATTLE_PRESET
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            FakePocketService.status()
        }
        val settings = settings()
        settings.load()
        val update = launch { settings.updateNow() }
        runCurrent()
        settings.editRealtime()
        assertNull(settings.state.value.realtimeEdit)
        gate.complete(Unit)
        update.join()
    }
}
