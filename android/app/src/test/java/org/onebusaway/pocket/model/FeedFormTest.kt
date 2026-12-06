package org.onebusaway.pocket.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.Header
import org.onebusaway.pocket.model.FeedForm.Field

class FeedFormTest {
    private fun text(form: FeedForm) = form.errors.mapValues { XmlStrings.get(it.value) }

    @Test fun theScheduleLinkIsRequired() {
        val form = FeedForm()
        assertEquals(mapOf(Field.StaticUrl to "Paste the link to your agency’s GTFS .zip file."), text(form))
        assertNull(form.config)
        assertEquals(R.string.feed_error_static_missing, FeedForm(staticUrl = "   ").errors[Field.StaticUrl])
    }

    @Test fun linksMustBeWebAddresses() {
        val form = FeedForm(staticUrl = "metro.example/gtfs.zip", tripUpdatesUrl = "ftp://x.example/a", alertsUrl = "alerts.pb")
        val notALink = "Links start with https:// or http://."
        assertEquals(
            mapOf(Field.StaticUrl to notALink, Field.TripUpdatesUrl to notALink, Field.AlertsUrl to notALink),
            text(form),
        )
        assertTrue(FeedForm(staticUrl = "https://has space.example/x").errors.containsKey(Field.StaticUrl))
    }

    @Test fun aGoodFormMakesAConfig() {
        val form = FeedForm(
            staticUrl = "  https://metro.example/gtfs.zip \n",
            tripUpdatesUrl = "https://metro.example/tu.pb",
            headerName = " x-api-key ",
            headerValue = " secret ",
        )
        assertEquals(
            FeedConfig("https://metro.example/gtfs.zip", "https://metro.example/tu.pb", listOf(Header("x-api-key", "secret"))),
            form.config,
        )
    }

    @Test fun theAlertsLinkIsOptional() {
        val good = "https://metro.example/gtfs.zip"
        assertEquals(null, FeedForm(staticUrl = good).config?.alertsUrl)
        assertEquals(
            "https://metro.example/alerts.pb",
            FeedForm(staticUrl = good, alertsUrl = " https://metro.example/alerts.pb ").config?.alertsUrl,
        )
    }

    @Test fun anAPIKeyNeedsBothItsNameAndValue() {
        val good = "https://metro.example/gtfs.zip"
        assertEquals(mapOf(Field.HeaderValue to "Add the key, or clear its name."), text(FeedForm(staticUrl = good, headerName = "x-api-key")))
        assertEquals(mapOf(Field.HeaderName to "Add the key’s name, such as x-api-key."), text(FeedForm(staticUrl = good, headerValue = "abc")))
        assertEquals(emptyList<Header>(), FeedForm(staticUrl = good).config?.headers)
    }

    @Test fun plainHTTPIsAllowed() {
        assertNotNull(FeedForm(staticUrl = "http://metro.example/gtfs.zip").config)
        assertNotNull(FeedForm(staticUrl = "HTTPS://METRO.EXAMPLE/GTFS.ZIP").config)
    }
}
