package org.onebusaway.pocket.model

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedKey
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.core.KeyedRealtime
import org.onebusaway.pocket.core.PocketException
import org.onebusaway.pocket.model.AppModel.Screen
import org.onebusaway.pocket.service.KeyValueStore
import org.onebusaway.pocket.service.MemoryStore
import org.onebusaway.pocket.service.SavedStops

@OptIn(ExperimentalCoroutinesApi::class)
class AppModelTest {
    private val service = FakePocketService(listOf(pike, fourth))
    private val saved = SavedStops(MemoryStore())

    private fun TestScope.app(store: KeyValueStore? = null) = AppModel(
        service, saved, XmlStrings, RiderFormats.US, modelScope(),
        now = { eveningInstant }, deviceZone = SEATTLE, updateStore = store,
    )

    // Keeping the schedule current

    private suspend fun TestScope.appOnTheMap(importedDaysAgo: Long, lastServiceDate: Long? = 20270301, store: KeyValueStore? = null): AppModel {
        service.isSetUp = true
        service.savedConfig = SEATTLE_PRESET
        service.feedStatus = service.feedStatus.copy(importedAt = EVENING - importedDaysAgo * 86_400, lastServiceDate = lastServiceDate)
        val app = app(store)
        app.start()
        return app
    }

    @Test fun aWeekOldScheduleUpdatesByItselfAtMostHourly() = runTest {
        val app = appOnTheMap(importedDaysAgo = 8)
        app.updateScheduleIfOld()
        assertEquals(listOf(SEATTLE_PRESET), service.setupConfigs)
        // Still old (the fake doesn't change it): not again within the hour.
        app.updateScheduleIfOld()
        assertEquals(1, service.setupConfigs.size)
    }

    @Test fun theHourlyWaitOutlastsARelaunch() = runTest {
        val store = MemoryStore()
        repeat(2) {
            val app = appOnTheMap(importedDaysAgo = 8, store = store)
            app.updateScheduleIfOld()
        }
        assertEquals(1, service.setupConfigs.size)
        assertEquals(eveningInstant.toEpochMilli(), store.getLong(AppModel.LAST_AUTOMATIC_UPDATE_KEY))
    }

    @Test fun anHourLaterItTriesAgain() = runTest {
        var now = eveningInstant
        service.isSetUp = true
        service.savedConfig = SEATTLE_PRESET
        service.feedStatus = service.feedStatus.copy(importedAt = EVENING - 8 * 86_400)
        val app = AppModel(service, saved, XmlStrings, RiderFormats.US, modelScope(), now = { now }, deviceZone = SEATTLE)
        app.start()
        app.updateScheduleIfOld()
        now = now.plusSeconds(3_599)
        app.updateScheduleIfOld()
        assertEquals(1, service.setupConfigs.size)
        now = now.plusSeconds(1)
        app.updateScheduleIfOld()
        assertEquals(2, service.setupConfigs.size)
    }

    @Test fun aFreshScheduleIsLeftAlone() = runTest {
        val app = appOnTheMap(importedDaysAgo = 1)
        app.updateScheduleIfOld()
        assertTrue(service.setupConfigs.isEmpty())
        assertNull(app.state.value.map?.state?.value?.scheduleNote)
    }

    @Test fun settingsShowsTheUpdateItStartedByItself() = runTest {
        val app = appOnTheMap(importedDaysAgo = 8)
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            FakePocketService.status()
        }
        val update = launch { app.updateScheduleIfOld() }
        runCurrent()
        assertEquals(1, service.setupConfigs.size)
        app.openSettings()
        assertTrue(app.state.value.settings?.isUpdating == true)
        gate.complete(Unit)
        update.join()
    }

    @Test fun aScheduleThatRanOutSaysSoUntilItsUpdated() = runTest {
        val app = appOnTheMap(importedDaysAgo = 1, lastServiceDate = 20261130)
        val map = app.state.value.map!!
        assertEquals("This schedule ran out on Nov 30, so times may be wrong. Update it in Settings.", map.state.value.scheduleNote)
        service.setupScript = { _, _ ->
            service.feedStatus = service.feedStatus.copy(lastServiceDate = 20270301)
            FakePocketService.status()
        }
        app.openSettings()
        app.state.value.settings!!.updateNow()
        assertNull(map.state.value.scheduleNote)
    }

    // Screens

    @Test fun aNewInstallStartsOnWelcome() = runTest {
        val app = app()
        assertEquals(Screen.Launching, app.state.value.screen)
        app.start()
        assertEquals(Screen.Welcome, app.state.value.screen)
        assertTrue(app.isSeattle)
    }

    @Test fun aSetUpAppOpensOnTheMap() = runTest {
        service.isSetUp = true
        val app = app()
        app.start()
        assertEquals(Screen.Map, app.state.value.screen)
        assertEquals(service.region, app.state.value.map!!.state.value.initialRegion)
    }

    @Test fun tryingSeattleBuildsTheMap() = runTest {
        val app = app()
        app.start()
        app.trySeattle()
        assertEquals(Screen.Building, app.state.value.screen)
        advanceUntilIdle()
        assertEquals(SetupModel.Phase.Finished, app.state.value.setup!!.phase)
        assertEquals(listOf(SEATTLE_PRESET), service.setupConfigs)
        app.showMap()
        assertEquals(Screen.Map, app.state.value.screen)
        assertNull(app.state.value.setup)
    }

    @Test fun anAgencyFromTheListSetsTheAppUpWithItsFeeds() = runTest {
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            throw PocketException.Canceled()
        }
        val app = app()
        app.start()
        app.showAgencies()
        assertEquals(Screen.Agencies, app.state.value.screen)
        val agency = app.agencies("example", "CA").single()
        assertEquals(listOf(Triple("example", "CA", 200u)), service.feedSearches)
        app.choose(agency)
        assertEquals(Screen.Building, app.state.value.screen)
        runCurrent()
        assertEquals(listOf(agency.config), service.setupConfigs)
        // Cancel goes back to the list.
        app.cancelSetup()
        assertEquals(Screen.Agencies, app.state.value.screen)
        gate.complete(Unit)
        advanceUntilIdle()
    }

    // An agency whose real-time needs a key

    private val keyedAgency = CatalogFeed(
        "mdb-2", "Keyed Transit", "Springfield", "US", false,
        FeedConfig("https://keyed.example/gtfs.zip", null, emptyList(), "https://keyed.example/alerts.pb"),
        KeyedRealtime("https://rt.example/tu.pb", "https://keyed.example/alerts.pb", KeyPlacement.HEADER, "x-api-key", "https://rt.example/keys"),
    )

    @Test fun anAgencyWhoseRealTimeNeedsAKeyAsksForIt() = runTest {
        val app = app()
        app.start()
        app.showAgencies()
        app.choose(keyedAgency)
        assertEquals(Screen.AgencyKey, app.state.value.screen)
        assertEquals(keyedAgency, app.state.value.keyedAgency)
        runCurrent()
        assertTrue(service.setupConfigs.isEmpty())
        // Without a key it says so, and stays.
        assertFalse(app.submitAgencyKey())
        assertTrue(app.state.value.showsAgencyKeyError)
        app.updateAgencyKey("   ")
        assertFalse(app.submitAgencyKey())
        assertEquals(Screen.AgencyKey, app.state.value.screen)
        assertTrue(service.setupConfigs.isEmpty())
        // Back goes to the list.
        app.showAgencies()
        assertEquals(Screen.Agencies, app.state.value.screen)
    }

    @Test fun aKeySetsTheAgencyUpWithItsRealTime() = runTest {
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            throw PocketException.Canceled()
        }
        val app = app()
        app.start()
        app.choose(keyedAgency)
        app.updateAgencyKey(" k3y ")
        assertTrue(app.submitAgencyKey())
        assertEquals(Screen.Building, app.state.value.screen)
        runCurrent()
        assertEquals(
            listOf(
                FeedConfig(
                    "https://keyed.example/gtfs.zip",
                    "https://rt.example/tu.pb",
                    emptyList(),
                    "https://keyed.example/alerts.pb",
                    FeedKey(KeyPlacement.HEADER, "x-api-key", "k3y"),
                ),
            ),
            service.setupConfigs,
        )
        // Cancel comes back to the key, still there.
        app.cancelSetup()
        assertEquals(Screen.AgencyKey, app.state.value.screen)
        assertEquals(" k3y ", app.state.value.agencyKey)
        assertEquals(keyedAgency, app.state.value.keyedAgency)
        gate.complete(Unit)
        advanceUntilIdle()
    }

    @Test fun scheduledTimesOnlySetsTheAgencyUpWithoutAKey() = runTest {
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            throw PocketException.Canceled()
        }
        val app = app()
        app.start()
        app.choose(keyedAgency)
        // A key typed but not wanted isn't used.
        app.updateAgencyKey("k3y")
        app.useScheduledTimesOnly()
        assertEquals(Screen.Building, app.state.value.screen)
        runCurrent()
        assertEquals(listOf(keyedAgency.config), service.setupConfigs)
        assertNull(service.setupConfigs.single().realtimeKey)
        app.cancelSetup()
        assertEquals(Screen.AgencyKey, app.state.value.screen)
        gate.complete(Unit)
        advanceUntilIdle()
    }

    @Test fun anotherAgencysKeyScreenStartsEmpty() = runTest {
        val app = app()
        app.start()
        app.choose(keyedAgency)
        app.updateAgencyKey("k3y")
        assertTrue(app.submitAgencyKey())
        app.cancelSetup()
        app.showAgencies()
        app.choose(keyedAgency.copy(id = "mdb-3", name = "Other Transit"))
        assertEquals("", app.state.value.agencyKey)
        assertFalse(app.state.value.showsAgencyKeyError)
    }

    @Test fun myFeedsNeedAValidForm() = runTest {
        val app = app()
        app.start()
        app.showFeedForm()
        assertEquals(Screen.Feeds, app.state.value.screen)
        assertFalse(app.submitFeeds())
        assertTrue(app.state.value.showsFeedErrors)
        assertEquals(Screen.Feeds, app.state.value.screen)
        app.updateFeedForm(FeedForm(staticUrl = "https://gtfs.example.org/feed.zip"))
        assertTrue(app.submitFeeds())
        assertEquals(Screen.Building, app.state.value.screen)
        advanceUntilIdle()
        assertEquals(listOf(FeedConfig("https://gtfs.example.org/feed.zip", null, emptyList())), service.setupConfigs)
    }

    @Test fun cancelingGoesBackWhereTheRiderCameFrom() = runTest {
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            throw PocketException.Canceled()
        }
        val app = app()
        app.start()
        app.showFeedForm()
        app.updateFeedForm(FeedForm(staticUrl = "https://gtfs.example.org/feed.zip"))
        app.submitFeeds()
        runCurrent()
        app.cancelSetup()
        assertEquals(Screen.Feeds, app.state.value.screen)
        assertEquals(1, service.cancels)
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(0, service.resets)

        app.backToWelcome()
        service.setupScript = { _, _ -> CompletableDeferred<Unit>().await(); error("unreachable") }
        app.trySeattle()
        runCurrent()
        app.cancelSetup()
        assertEquals(Screen.Welcome, app.state.value.screen)
    }

    @Test fun aSetupThatFinishesDespiteCancelIsUndone() = runTest {
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            FakePocketService.status()
        }
        val app = app()
        app.start()
        app.trySeattle()
        runCurrent()
        app.cancelSetup()
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(1, service.resets)
        assertEquals(Screen.Welcome, app.state.value.screen)
    }

    @Test fun aCanceledSetupIsUndoneEvenIfAnotherHasStarted() = runTest {
        // The first setup finishes despite its cancel; the next one, started
        // straight away, fails. The first agency mustn't stay installed:
        // undone before the next one runs.
        val gate = CompletableDeferred<Unit>()
        var calls = 0
        var resetsBeforeTheNext: Int? = null
        service.setupScript = { _, _ ->
            calls += 1
            if (calls == 1) {
                gate.await()
                FakePocketService.status()
            } else {
                resetsBeforeTheNext = service.resets
                throw PocketException.Offline("dns error")
            }
        }
        val app = app()
        app.start()
        app.trySeattle()
        runCurrent()
        app.cancelSetup()
        app.trySeattle()
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(1, resetsBeforeTheNext)
        assertEquals(1, service.resets)
    }

    @Test fun tryAgainAfterAFailure() = runTest {
        var fail = true
        service.setupScript = { _, _ ->
            if (fail) throw PocketException.NotAGtfsZip()
            FakePocketService.status()
        }
        val app = app()
        app.start()
        app.trySeattle()
        advanceUntilIdle()
        assertEquals(SetupModel.Phase.Failed("That link didn't download a GTFS schedule. Check that it points to the agency's GTFS .zip file."), app.state.value.setup!!.phase)
        fail = false
        app.retrySetup()
        advanceUntilIdle()
        assertEquals(SetupModel.Phase.Finished, app.state.value.setup!!.phase)
    }

    @Test fun changeAgencyStartsOver() = runTest {
        service.isSetUp = true
        saved.toggle("431")
        val app = app()
        app.start()
        app.openSettings()
        app.changeAgency()
        assertEquals(Screen.Welcome, app.state.value.screen)
        assertEquals(1, service.resets)
        assertTrue(saved.ids.value.isEmpty())
        assertNull(app.state.value.settings)
        assertNull(app.state.value.map)
    }

    @Test fun changeAgencyForgetsWhereTheMapWasLeft() = runTest {
        service.isSetUp = true
        val store = MemoryStore()
        store.putStringList(MapModel.LAST_REGION_KEY, listOf("47.606", "-122.34", "0.002", "0.002"))
        val app = app(store)
        app.start()
        app.changeAgency()
        assertNull(store.getStringList(MapModel.LAST_REGION_KEY))
    }

    @Test fun aFailedChangeAgencySaysWhy() = runTest {
        service.isSetUp = true
        val app = app()
        app.start()
        val failing = object : org.onebusaway.pocket.service.PocketService by service {
            override suspend fun reset() = throw PocketException.Storage("disk full")
        }
        val stuck = AppModel(failing, saved, XmlStrings, RiderFormats.US, modelScope(), now = { eveningInstant })
        stuck.start()
        stuck.changeAgency()
        assertEquals("Couldn't save to this device: disk full.", stuck.state.value.problem)
        assertEquals(Screen.Map, stuck.state.value.screen)
    }

    @Test fun aFailedChangeAgencyRedrawsTheWidgetAndStaysWhileSetUp() = runTest {
        service.isSetUp = true
        saved.toggle("431")
        var changes = 0
        val failing = object : org.onebusaway.pocket.service.PocketService by service {
            override suspend fun reset() = throw PocketException.Storage("disk full")
        }
        val app = AppModel(
            failing, saved, XmlStrings, RiderFormats.US, modelScope(),
            now = { eveningInstant }, onScheduleChanged = { changes += 1 },
        )
        app.start()
        val before = changes
        app.changeAgency()
        assertEquals(Screen.Map, app.state.value.screen)
        assertEquals(listOf("431"), saved.ids.value)
        assertEquals(before + 1, changes)
    }

    @Test fun aChangeAgencyThatFailsPartwayStillStartsOver() = runTest {
        // Some files gone, so not set up any more: the map can't work, so
        // finish starting over rather than stay on it.
        service.isSetUp = true
        saved.toggle("431")
        val failing = object : org.onebusaway.pocket.service.PocketService by service {
            override suspend fun reset() {
                service.isSetUp = false
                throw PocketException.Storage("couldn't delete")
            }
        }
        var changes = 0
        val app = AppModel(
            failing, saved, XmlStrings, RiderFormats.US, modelScope(),
            now = { eveningInstant }, onScheduleChanged = { changes += 1 },
        )
        app.start()
        val before = changes
        app.changeAgency()
        assertTrue(changes > before)
        assertEquals(Screen.Welcome, app.state.value.screen)
        assertNull(app.state.value.map)
        assertTrue(saved.ids.value.isEmpty())
        assertNull(app.state.value.problem)
    }

    @Test fun wantMoreKnowsWhenTheAgencyIsSeattle() = runTest {
        service.isSetUp = true
        service.feedStatus = service.feedStatus.copy(config = FeedConfig("https://gtfs.example.org/feed.zip", null, emptyList()))
        val app = app()
        app.start()
        assertFalse(app.isSeattle)
        service.feedStatus = FakePocketService.status()
        val seattle = app()
        seattle.start()
        assertTrue(seattle.isSeattle)
    }

    @Test fun settingsReopensWhileUpdating() = runTest {
        val app = appOnTheMap(importedDaysAgo = 1)
        app.openSettings()
        val first = app.state.value.settings!!
        val gate = CompletableDeferred<Unit>()
        service.setupScript = { _, _ ->
            gate.await()
            FakePocketService.status()
        }
        val update = launch { first.updateNow() }
        runCurrent()
        app.closeSettings()
        app.openSettings()
        assertTrue(app.state.value.settings === first)
        gate.complete(Unit)
        update.join()
        app.closeSettings()
        app.openSettings()
        assertFalse(app.state.value.settings === first)
    }

    // The widget's link, and telling it about changes

    @Test fun aLinkBeforeTheMapShowsOpensThatStopOnceItDoes() = runTest {
        service.isSetUp = true
        service.savedConfig = SEATTLE_PRESET
        val app = app()
        app.openStop("1108")
        app.start()
        advanceUntilIdle()
        assertEquals("1108", app.state.value.map?.state?.value?.selected?.id)
    }

    @Test fun aLinkOnTheMapOpensThatStopAndClosesSettings() = runTest {
        val app = appOnTheMap(importedDaysAgo = 1)
        app.openSettings()
        app.openStop("431")
        advanceUntilIdle()
        assertNull(app.state.value.settings)
        assertEquals("431", app.state.value.map?.state?.value?.selected?.id)
    }

    @Test fun theWidgetHearsWhenTheScheduleChanges() = runTest {
        service.isSetUp = true
        service.savedConfig = SEATTLE_PRESET
        var changes = 0
        val app = AppModel(
            service, saved, XmlStrings, RiderFormats.US, modelScope(),
            now = { eveningInstant }, deviceZone = SEATTLE, onScheduleChanged = { changes += 1 },
        )
        app.start()
        assertEquals(1, changes)
        app.changeAgency()
        assertEquals(2, changes)
    }

    @Test fun aNewLanguageRewritesTheTextAlreadyShown() = runTest {
        service.isSetUp = true
        service.savedConfig = SEATTLE_PRESET
        var spec = RiderFormats.Spec(java.util.Locale.US, "h:mm a", "MMM d", null)
        var changes = 0
        val app = AppModel(
            service, saved, XmlStrings, RiderFormats { spec }, modelScope(),
            now = { eveningInstant }, deviceZone = SEATTLE, onScheduleChanged = { changes += 1 },
        )
        app.start()
        app.openSettings()
        app.state.value.settings!!.load()
        val before = app.state.value.settings!!.state.value.scheduleLine
        spec = RiderFormats.Spec(java.util.Locale.US, "HH:mm", "d MMM", null)
        app.languageChanged()
        advanceUntilIdle()
        val after = app.state.value.settings!!.state.value.scheduleLine
        assertTrue(before, before.contains("PM") || before.contains("AM"))
        assertFalse(after, after.contains("PM") || after.contains("AM"))
        // The widget is redrawn in the new language too.
        assertEquals(2, changes)
    }
}
