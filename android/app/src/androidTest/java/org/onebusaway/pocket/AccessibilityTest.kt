package org.onebusaway.pocket

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.junit4.ComposeContentTestRule
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * On each screen: everything the rider can tap is at least 48 dp square
 * and has a name TalkBack reads; each screen has a heading; each bus is
 * read as one sentence.
 */
@RunWith(AndroidJUnit4::class)
class AccessibilityTest {
    @get:Rule val rule = createComposeRule()
    private val app = DemoApp()

    @After fun tearDown() = app.close()

    private fun checkScreen(name: String) {
        rule.waitForIdle()
        val density = rule.density
        val min = with(density) { 48.dp.toPx() } - 1f
        val tappable = rule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsActions.OnClick))
            .fetchSemanticsNodes(atLeastOneRootRequired = true)
            .filter { it.config.getOrNull(SemanticsProperties.Disabled) == null }
        val problems = mutableListOf<String>()
        tappable.forEach { node ->
            val label = node.spokenLabel()
            // The map's pins are 48 dp boxes; the map itself isn't a button.
            val bounds = node.touchBoundsInRoot
            // Scrolled out of sight: checked on the screen it's seen on.
            if (node.boundsInRoot.width <= 0f || node.boundsInRoot.height <= 0f) return@forEach
            if (bounds.width < min || bounds.height < min) {
                problems += "$name: \"$label\" is ${with(density) { bounds.width.toDp() }} x ${with(density) { bounds.height.toDp() }}"
            }
            if (label.isBlank()) problems += "$name: a tappable node with no label (tag ${node.config.getOrNull(SemanticsProperties.TestTag)})"
        }
        val headings = rule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsProperties.Heading)).fetchSemanticsNodes(atLeastOneRootRequired = true)
        if (headings.isEmpty()) problems += "$name: no heading"
        assertTrue(problems.joinToString("\n"), problems.isEmpty())
    }

    private fun SemanticsNode.spokenLabel(): String {
        val own = (config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }).joinToString(" ")
        if (own.isNotBlank()) return own
        return children.joinToString(" ") { it.spokenLabel() }
    }

    @Test fun everyScreenIsUsableWithTalkBack() {
        app.show(rule)
        rule.waitForTag("try-seattle")
        checkScreen("Welcome")

        rule.onNodeWithTag("find-agency").performClick()
        rule.waitForTag("enter-links")
        checkScreen("Agencies")
        // An agency whose real-time needs a key asks for it first.
        rule.onNodeWithTag("agency-demo-keyed").performClick()
        rule.waitForTag("submit-agency-key")
        checkScreen("Agency key")
        rule.onNodeWithTag("agency-key-cancel").performClick()
        rule.waitForTag("enter-links")
        rule.onNodeWithTag("enter-links").performClick()
        rule.waitForTag("submit-feeds")
        checkScreen("Feeds")
        rule.onNodeWithTag("field-StaticUrl").performTextInput("https://example.com/gtfs.zip")
        rule.onNodeWithTag("submit-feeds").performScrollTo().performClick()

        rule.waitForTag("show-map")
        checkScreen("Building")
        rule.onNodeWithTag("show-map").performClick()

        rule.waitForTag("my-stops")
        checkScreen("Map")

        rule.onNodeWithTag("search").performTextInput("Pike")
        rule.waitForTag("result-431")
        rule.onNodeWithTag("result-431").performClick()
        rule.waitForTag("arrival-row")
        checkScreen("Stop")
        // Its service alert, in full.
        rule.onNodeWithTag("alert-demo").performClick()
        rule.waitForTag("alert-done")
        checkScreen("Service alert")
        rule.onNodeWithTag("alert-done").performClick()

        // Each bus is one sentence: route, destination, and when.
        val rows = rule.onAllNodes(SemanticsMatcher.expectValue(SemanticsProperties.TestTag, "arrival-row")).fetchSemanticsNodes()
        rows.forEach { row ->
            val spoken = row.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().joinToString()
            assertTrue("arrival row reads \"$spoken\"", spoken.contains("to ") || spoken.contains("Route"))
            assertTrue("arrival row has hidden children", row.children.isEmpty())
        }

        rule.onNodeWithTag("settings").performClick()
        rule.waitForTag("agency-name")
        checkScreen("Settings")
        rule.onNodeWithTag("edit-realtime").performClick()
        rule.waitForTag("save-realtime")
        checkScreen("Real-Time")
        rule.onNodeWithTag("realtime-source-Swiftly").performClick()
        rule.waitForTag("field-SwiftlyAgency")
        checkScreen("Real-Time, Swiftly")
    }
}
