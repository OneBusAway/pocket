package org.onebusaway.pocket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.AppModel.Screen
import org.onebusaway.pocket.ui.map.MapScreen
import org.onebusaway.pocket.ui.theme.pocketColors

/** Shows the screen the app model is on, and Settings or Want More over it. */
@Composable
fun RootScreen(app: AppModel) {
    val state by app.state.collectAsStateWithLifecycle()
    // Test tags as resource ids, so UI Automator (and scripted screenshots) can find things.
    Surface(Modifier.fillMaxSize().semantics { testTagsAsResourceId = true }, color = MaterialTheme.colorScheme.background) {
        when (state.screen) {
            Screen.Launching -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                val loading = stringResource(R.string.loading)
                CircularProgressIndicator(Modifier.semantics { contentDescription = loading })
            }
            Screen.Welcome -> WelcomeScreen(app)
            Screen.Agencies -> FindAgencyScreen(app)
            Screen.AgencyKey -> state.keyedAgency?.let { AgencyKeyScreen(app, it, state.agencyKey, state.showsAgencyKeyError) }
            Screen.Feeds -> FeedFormScreen(app, state.feedForm, state.showsFeedErrors)
            Screen.Building -> state.setup?.let { BuildingScreen(app, it) }
            Screen.Map -> state.map?.let { MapScreen(app, it) }
        }
    }
    state.settings?.let { SettingsScreen(app, it) }
    if (state.showsWantMore) {
        WantMoreScreen(isSeattle = app.isSeattle) { app.setWantMore(false) }
    }
}

/** Shown if the app can't open its storage. */
@Composable
fun StartupProblem(message: String) {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Column(
            Modifier.fillMaxSize().safeDrawingPadding().padding(32.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Icon(Icons.Default.Warning, contentDescription = null, tint = pocketColors.secondaryText)
            Text(
                stringResource(R.string.startup_failed),
                style = MaterialTheme.typography.titleLarge,
                textAlign = TextAlign.Center,
                modifier = Modifier.semantics { heading() },
            )
            Text(message, textAlign = TextAlign.Center, color = pocketColors.secondaryText)
        }
    }
}
