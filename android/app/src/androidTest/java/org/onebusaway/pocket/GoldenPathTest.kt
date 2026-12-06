package org.onebusaway.pocket

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performScrollTo
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** A new rider: sets up Seattle, finds a stop, saves it, and sees it in My Stops. */
@RunWith(AndroidJUnit4::class)
class GoldenPathTest {
    @get:Rule val rule = createComposeRule()
    private val app = DemoApp()

    @After fun tearDown() = app.close()

    @Test fun setUpFindSaveAndSeeInMyStops() {
        app.show(rule)

        rule.waitForTag("try-seattle")
        rule.onNodeWithText("Where’s my bus?", substring = true).assertIsDisplayed()
        rule.onNodeWithTag("try-seattle").performClick()

        // Building the map, then Show the Map.
        rule.waitForTag("show-map")
        rule.onNodeWithTag("show-map").performClick()

        // The map, with My Stops empty.
        rule.waitForTag("my-stops")
        rule.onNodeWithText(text(R.string.my_stops_empty)).assertExists()

        // Search, and choose a result.
        rule.onNodeWithTag("search").performTextInput("Pike")
        rule.waitForTag("result-431")
        rule.onNodeWithTag("result-431").performClick()

        // Its panel: name, buses, Save.
        rule.waitForTag("selected-stop-name")
        rule.onNodeWithTag("selected-stop-name").assertTextContains("3rd Ave & Pike St")
        rule.waitForTag("arrival-row")
        // Its service alert, which opens in full.
        rule.onNodeWithContentDescription("Service alert: Route 21 is on detour near 35th Ave SW").assertIsDisplayed()
        rule.onNodeWithTag("alert-demo").performClick()
        rule.waitForTag("alert-detail")
        rule.onNodeWithText("Until further notice", substring = true).assertIsDisplayed()
        rule.onNodeWithTag("alert-link").assertIsDisplayed()
        rule.onNodeWithTag("alert-done").performClick()
        rule.onNodeWithTag("save-stop").performClick()
        rule.waitForIdle()
        assertEquals(listOf("431"), app.savedStops.ids.value)

        // Close it: the stop waits in My Stops, with its buses.
        rule.onNodeWithTag("close-stop").performClick()
        rule.waitForTag("saved-stop-431")
        rule.onNodeWithTag("saved-stop-431").assertIsDisplayed()
        rule.onNodeWithText("Downtown Seattle", substring = true, useUnmergedTree = true).assertExists()

        // And opens again from there.
        rule.onNodeWithTag("saved-stop-431").performClick()
        rule.waitForTag("selected-stop-name")
        rule.onNodeWithTag("save-stop").performClick()
        rule.waitForIdle()
        assertEquals(emptyList<String>(), app.savedStops.ids.value)
    }

    @Test fun anAgencyFoundInTheListSetsTheAppUp() {
        app.show(rule)
        rule.waitForTag("find-agency")
        rule.onNodeWithTag("find-agency").performClick()
        rule.waitForTag("agency-demo-kcm")
        // Typing narrows the list; nothing matching says so.
        rule.onNodeWithTag("agency-search").performTextInput("zzzz")
        rule.waitForTag("agencies-none")
        assertEquals(false, rule.exists("agency-demo-kcm"))
        rule.onNodeWithTag("agency-search").performTextReplacement("ferry")
        rule.waitForTag("agency-demo-ferry")
        assertEquals(false, rule.exists("agency-demo-kcm"))
        rule.onNodeWithTag("agency-demo-ferry").performClick()
        rule.waitForTag("show-map")
    }

    @Test fun feedFormShowsErrorsForABadLink() {
        app.show(rule)
        rule.waitForTag("find-agency")
        rule.onNodeWithTag("find-agency").performClick()
        rule.waitForTag("enter-links")
        rule.onNodeWithTag("enter-links").performScrollTo().performClick()
        rule.waitForTag("field-StaticUrl")
        rule.onNodeWithTag("field-StaticUrl").performTextInput("not a link")
        rule.onNodeWithTag("submit-feeds").performScrollTo().performClick()
        rule.waitForIdle()
        // Still on the form: setup didn't start.
        rule.onNodeWithTag("submit-feeds").assertExists()
        assertEquals(false, rule.exists("cancel-setup"))
    }
}
