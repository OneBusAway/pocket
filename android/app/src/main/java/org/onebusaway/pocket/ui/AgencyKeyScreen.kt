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
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.FeedField
import org.onebusaway.pocket.ui.theme.pocketColors

/**
 * An agency from the list whose real-time needs a key: paste one, or go on
 * with its schedule alone.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgencyKeyScreen(app: AppModel, agency: CatalogFeed, key: String, showsError: Boolean) {
    BackHandler(onBack = app::showAgencies)
    // Bumped on each failed submit, to move to the key field again.
    var failedSubmits by remember { mutableIntStateOf(0) }
    val problems = if (key.isBlank()) mapOf(FeedField.Key to R.string.agency_key_error_missing) else emptyMap()
    val fields = rememberFormFields(listOf(FeedField.Key), problems, showsError, failedSubmits)

    fun submit() {
        if (!app.submitAgencyKey()) failedSubmits += 1
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(agency.name, modifier = Modifier.semantics { heading() }) },
                navigationIcon = {
                    IconButton(onClick = app::showAgencies, modifier = Modifier.testTag("agency-key-cancel")) {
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
                stringResource(R.string.agency_key_body),
                style = MaterialTheme.typography.bodyMedium,
                color = pocketColors.secondaryText,
            )
            agency.keyedRealtime?.infoUrl?.let { GetAKeyLink(it) }
            FormField(fields, FeedField.Key, R.string.feeds_key, key, stringResource(R.string.feeds_key_placeholder), isUrl = false) {
                app.updateAgencyKey(it)
            }
            // In the form rather than pinned below it, where they would
            // cover the field at large text sizes.
            PrimaryButton(onClick = ::submit, modifier = Modifier.padding(top = 16.dp).testTag("submit-agency-key")) {
                Text(stringResource(R.string.feeds_submit), textAlign = TextAlign.Center)
            }
            SecondaryButton(onClick = app::useScheduledTimesOnly, modifier = Modifier.padding(bottom = 16.dp).testTag("schedule-only")) {
                Text(stringResource(R.string.agency_key_schedule_only), textAlign = TextAlign.Center)
            }
        }
    }
}
