package org.onebusaway.pocket.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedKey
import org.onebusaway.pocket.core.Header
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.core.KeyedRealtime
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.model.RealtimeForm.Source

class FeedFormTest {
    private val good = "https://metro.example/gtfs.zip"
    private val tripUpdates = "https://metro.example/tu.pb"

    private fun text(form: FeedForm) = form.errors.mapValues { XmlStrings.get(it.value) }

    private fun text(form: RealtimeForm) = form.errors.mapValues { XmlStrings.get(it.value) }

    @Test fun theScheduleLinkIsRequired() {
        val form = FeedForm()
        assertEquals(mapOf(FeedField.StaticUrl to "Paste the link to your agency’s GTFS .zip file."), text(form))
        assertNull(form.config)
        assertEquals(R.string.feed_error_static_missing, FeedForm(staticUrl = "   ").errors[FeedField.StaticUrl])
    }

    @Test fun linksMustBeWebAddresses() {
        val form = FeedForm(staticUrl = "metro.example/gtfs.zip", realtime = RealtimeForm(tripUpdatesUrl = "ftp://x.example/a", alertsUrl = "alerts.pb"))
        val notALink = "Links start with https:// or http://."
        assertEquals(
            mapOf(FeedField.StaticUrl to notALink, FeedField.TripUpdatesUrl to notALink, FeedField.AlertsUrl to notALink),
            text(form),
        )
        assertTrue(FeedForm(staticUrl = "https://has space.example/x").errors.containsKey(FeedField.StaticUrl))
    }

    @Test fun aGoodFormMakesAConfigWhoseKeyIsForRealTimeOnly() {
        val form = FeedForm(
            staticUrl = "  https://metro.example/gtfs.zip \n",
            realtime = RealtimeForm(tripUpdatesUrl = " $tripUpdates ", keyName = " x-api-key ", key = " secret "),
        )
        assertEquals(
            FeedConfig(good, tripUpdates, emptyList(), null, FeedKey(KeyPlacement.HEADER, "x-api-key", "secret")),
            form.config,
        )
    }

    @Test fun aKeyCanGoInTheLink() {
        val form = FeedForm(good, RealtimeForm(tripUpdatesUrl = tripUpdates, keyName = "api_key", key = "secret", keyPlacement = KeyPlacement.QUERY))
        assertEquals(FeedKey(KeyPlacement.QUERY, "api_key", "secret"), form.config?.realtimeKey)
        assertEquals(emptyList<Header>(), form.config?.headers)
    }

    @Test fun theAlertsLinkIsOptional() {
        assertEquals(null, FeedForm(staticUrl = good).config?.alertsUrl)
        assertEquals(
            "https://metro.example/alerts.pb",
            FeedForm(good, RealtimeForm(alertsUrl = " https://metro.example/alerts.pb ")).config?.alertsUrl,
        )
    }

    @Test fun withoutRealTimeTheConfigIsTheScheduleAlone() {
        assertEquals(FeedConfig(good, null, emptyList()), FeedForm(staticUrl = good).config)
        assertEquals(FeedConfig(good, null, emptyList()), FeedForm(good, RealtimeForm(source = Source.Swiftly)).config)
    }

    @Test fun anAPIKeyNeedsBothItsNameAndValue() {
        assertEquals(
            mapOf(FeedField.Key to "Add the key, or clear its name."),
            text(FeedForm(good, RealtimeForm(tripUpdatesUrl = tripUpdates, keyName = "x-api-key"))),
        )
        assertEquals(
            mapOf(FeedField.KeyName to "Add the key’s name, such as x-api-key."),
            text(FeedForm(good, RealtimeForm(tripUpdatesUrl = tripUpdates, key = "abc"))),
        )
    }

    @Test fun aKeyNeedsARealTimeLinkToGoTo() {
        val form = FeedForm(good, RealtimeForm(keyName = "x-api-key", key = "abc"))
        assertEquals(mapOf(FeedField.TripUpdatesUrl to "Add a real-time link for this key, or clear the key."), text(form))
        assertNull(form.config)
        // Service Alerts alone will do.
        assertNotNull(FeedForm(good, RealtimeForm(alertsUrl = "https://metro.example/alerts.pb", keyName = "x-api-key", key = "abc")).config)
    }

    @Test fun swiftlyNeedsOnlyTheAgencysNameAndAKey() {
        val form = FeedForm(good, RealtimeForm(source = Source.Swiftly, swiftlyAgency = " nctd ", key = " k3y "))
        assertEquals(
            FeedConfig(
                good,
                "https://api.goswift.ly/real-time/nctd/gtfs-rt-trip-updates",
                emptyList(),
                "https://api.goswift.ly/real-time/nctd/gtfs-rt-alerts/v2",
                FeedKey(KeyPlacement.HEADER, "Authorization", "k3y"),
            ),
            form.config,
        )
        assertEquals(listOf(FeedField.StaticUrl, FeedField.SwiftlyAgency, FeedField.Key), form.fields)
    }

    @Test fun swiftlyNeedsBothOrNeither() {
        assertEquals(
            mapOf(FeedField.Key to "Add your Swiftly key."),
            text(RealtimeForm(source = Source.Swiftly, swiftlyAgency = "nctd")),
        )
        assertEquals(
            mapOf(FeedField.SwiftlyAgency to "Add your agency’s name at Swiftly."),
            text(RealtimeForm(source = Source.Swiftly, key = "k3y")),
        )
        assertEquals(RealtimeFeeds(null, null, null), RealtimeForm(source = Source.Swiftly).feeds)
    }

    @Test fun onlyTheChosenSourcesFieldsCount() {
        // Links left half filled don't hold Swiftly up, nor the other way.
        val form = RealtimeForm(source = Source.Swiftly, tripUpdatesUrl = "not a link", keyName = "x", swiftlyAgency = "nctd", key = "k3y")
        assertEquals(emptyMap<FeedField, Int>(), form.errors)
        assertEquals("https://api.goswift.ly/real-time/nctd/gtfs-rt-trip-updates", form.feeds?.tripUpdatesUrl)
        val links = RealtimeForm(tripUpdatesUrl = tripUpdates, swiftlyAgency = "nctd")
        assertEquals(RealtimeFeeds(tripUpdates, null, null), links.feeds)
    }

    @Test fun plainHTTPIsAllowed() {
        assertNotNull(FeedForm(staticUrl = "http://metro.example/gtfs.zip").config)
        assertNotNull(FeedForm(staticUrl = "HTTPS://METRO.EXAMPLE/GTFS.ZIP").config)
    }

    // Settings: the form for an agency already set up

    @Test fun savedLinksAndKeyFillTheForm() {
        val config = FeedConfig(good, tripUpdates, emptyList(), "https://metro.example/alerts.pb", FeedKey(KeyPlacement.QUERY, "api_key", "secret"))
        val form = RealtimeForm.of(config)
        assertEquals(
            RealtimeForm(Source.Links, tripUpdates, "https://metro.example/alerts.pb", key = "secret", keyName = "api_key", keyPlacement = KeyPlacement.QUERY),
            form,
        )
        // Saved unchanged, it's what was set up.
        assertEquals(RealtimeFeeds(config.tripUpdatesUrl, config.alertsUrl, config.realtimeKey), form.feeds)
        assertEquals(RealtimeForm(), RealtimeForm.of(FeedConfig(good, null, emptyList())))
    }

    @Test fun savedSwiftlyFeedsShowAsSwiftly() {
        val config = FeedForm(good, RealtimeForm(source = Source.Swiftly, swiftlyAgency = "nctd", key = "k3y")).config!!
        val form = RealtimeForm.of(config)
        assertEquals(Source.Swiftly, form.source)
        assertEquals("nctd", form.swiftlyAgency)
        assertEquals("k3y", form.key)
        assertEquals(RealtimeFeeds(config.tripUpdatesUrl, config.alertsUrl, config.realtimeKey), form.feeds)
    }

    @Test fun swiftlyTripUpdatesWithOtherAlertsStayAsLinks() {
        // Saving it as Swiftly would swap the agency's own Service Alerts for Swiftly's.
        val config = FeedConfig(
            good,
            "https://api.goswift.ly/real-time/art-asheville/gtfs-rt-trip-updates",
            emptyList(),
            "https://alerts.example/service_alerts.proto",
            FeedKey(KeyPlacement.HEADER, "authorization", "k3y"),
        )
        val form = RealtimeForm.of(config)
        assertEquals(Source.Links, form.source)
        assertEquals(RealtimeFeeds(config.tripUpdatesUrl, config.alertsUrl, config.realtimeKey), form.feeds)
    }

    @Test fun anAgencyWhoseRealTimeNeedsAKeyStartsWithItsLinks() {
        val keyed = KeyedRealtime("https://rt.example/tu.pb", "https://rt.example/alerts.pb", KeyPlacement.QUERY, "token", "https://rt.example/keys")
        val agency = CatalogFeed("mdb-2", "Keyed Transit", "Springfield", "US", false, FeedConfig(good, null, emptyList()), keyed)
        assertEquals(
            RealtimeForm(tripUpdatesUrl = "https://rt.example/tu.pb", alertsUrl = "https://rt.example/alerts.pb", keyName = "token", keyPlacement = KeyPlacement.QUERY),
            RealtimeForm.of(agency.config, agency),
        )
        // Alerts already set up stay; real-time already set up isn't replaced.
        val withAlerts = agency.config.copy(alertsUrl = "https://own.example/alerts.pb")
        assertEquals("https://own.example/alerts.pb", RealtimeForm.of(withAlerts, agency).alertsUrl)
        val setUp = agency.config.copy(tripUpdatesUrl = tripUpdates)
        assertEquals(RealtimeForm(tripUpdatesUrl = tripUpdates), RealtimeForm.of(setUp, agency))
    }
}
