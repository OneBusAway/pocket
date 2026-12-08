package org.onebusaway.pocket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.FeedField
import org.onebusaway.pocket.model.FeedForm
import org.onebusaway.pocket.ui.theme.pocketColors

/** "Your Agency's Feeds": paste the agency's GTFS links. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FeedFormScreen(app: AppModel, form: FeedForm, showsErrors: Boolean) {
    BackHandler(onBack = app::showAgencies)
    // Bumped on each failed submit, to move to the first problem again.
    var failedSubmits by remember { mutableIntStateOf(0) }
    val fields = rememberFormFields(form.fields, form.errors, showsErrors, failedSubmits)

    fun submit() {
        if (!app.submitFeeds()) failedSubmits += 1
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.feeds_title), modifier = Modifier.semantics { heading() }) },
                navigationIcon = {
                    IconButton(onClick = app::showAgencies) {
                        Icon(Icons.Default.Close, contentDescription = stringResource(R.string.cancel))
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                stringResource(R.string.feeds_intro),
                style = MaterialTheme.typography.bodyMedium,
                color = pocketColors.secondaryText,
            )
            SectionHeader(R.string.feeds_schedule_header)
            FormField(fields, FeedField.StaticUrl, R.string.feeds_static_label, form.staticUrl, "https://…/gtfs.zip") {
                app.updateFeedForm(form.copy(staticUrl = it))
            }
            SectionHeader(R.string.feeds_realtime_header)
            RealtimeFields(form.realtime, fields) { app.updateFeedForm(form.copy(realtime = it)) }
            // In the form rather than pinned below it, where it would cover
            // the fields at large text sizes.
            PrimaryButton(onClick = ::submit, modifier = Modifier.padding(vertical = 16.dp).testTag("submit-feeds")) {
                Text(stringResource(R.string.feeds_submit), textAlign = TextAlign.Center)
            }
        }
    }
}
