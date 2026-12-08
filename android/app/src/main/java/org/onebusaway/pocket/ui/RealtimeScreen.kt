package org.onebusaway.pocket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.SettingsModel
import org.onebusaway.pocket.ui.theme.pocketColors

/**
 * Settings' "Real-Time": the agency's real-time links and key, to add or
 * change without downloading the schedule again.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RealtimeScreen(app: AppModel, settings: SettingsModel, edit: SettingsModel.RealtimeEdit) {
    val form = edit.form
    // Bumped on each failed save, to move to the first problem again.
    var failedSaves by remember { mutableIntStateOf(0) }
    val fields = rememberFormFields(form.fields, form.errors, edit.showsErrors, failedSaves, enabled = !edit.isSaving)

    fun save() {
        if (form.errors.isNotEmpty()) failedSaves += 1
        // In the app's scope: the check goes on if this screen is taken away.
        app.launch { settings.saveRealtime() }
    }

    FullScreenDialog(onDismiss = settings::closeRealtime) {
        Scaffold(
            topBar = {
                TopAppBar(
                    title = { Text(stringResource(R.string.realtime_title), modifier = Modifier.semantics { heading() }) },
                    navigationIcon = {
                        IconButton(onClick = settings::closeRealtime, enabled = !edit.isSaving, modifier = Modifier.testTag("realtime-cancel")) {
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
                RealtimeFields(form, fields, edit.keyInfoUrl, settings::updateRealtime)
                if (edit.problem != null) {
                    Row(Modifier.padding(top = 12.dp)) {
                        Icon(Icons.Default.Warning, contentDescription = null, tint = pocketColors.early, modifier = Modifier.padding(end = 8.dp))
                        Text(
                            edit.problem,
                            color = pocketColors.early,
                            modifier = Modifier.testTag("realtime-problem").semantics { liveRegion = LiveRegionMode.Assertive },
                        )
                    }
                }
                PrimaryButton(
                    onClick = ::save,
                    enabled = !edit.isSaving,
                    modifier = Modifier.padding(vertical = 16.dp).testTag("save-realtime"),
                ) {
                    if (edit.isSaving) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            CircularProgressIndicator(Modifier.size(20.dp), color = LocalContentColor.current, strokeWidth = 2.dp)
                            Text(
                                stringResource(R.string.realtime_checking),
                                textAlign = TextAlign.Center,
                                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                            )
                        }
                    } else {
                        Text(stringResource(R.string.save), textAlign = TextAlign.Center)
                    }
                }
            }
        }
    }
}
