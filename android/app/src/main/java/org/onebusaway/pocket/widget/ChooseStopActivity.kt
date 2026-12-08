package org.onebusaway.pocket.widget

import android.app.Activity
import android.appwidget.AppWidgetManager
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.foundation.layout.Row
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.glance.appwidget.GlanceAppWidgetManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.ResourceStrings
import org.onebusaway.pocket.model.stopMeta
import org.onebusaway.pocket.ui.PrimaryButton
import org.onebusaway.pocket.ui.theme.PocketTheme
import org.onebusaway.pocket.ui.theme.pocketColors

/**
 * Choosing the stop a widget shows, from My Stops: when the widget is
 * reconfigured (or added, on launchers that ask). Unchosen, a widget shows
 * the first saved stop.
 */
class ChooseStopActivity : ComponentActivity() {
    private data class Choice(val id: String, val name: String, val meta: String)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val appWidgetId = intent?.extras?.getInt(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
            ?: AppWidgetManager.INVALID_APPWIDGET_ID
        val result = Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId)
        // Backing out leaves the widget as it was (or not added).
        setResult(Activity.RESULT_CANCELED, result)
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) {
            finish()
            return
        }
        val chosen = WidgetData.chosenStop(this, appWidgetId)
        setContent {
            PocketTheme {
                val scope = rememberCoroutineScope()
                var choices by remember { mutableStateOf<List<Choice>?>(null) }
                LaunchedEffect(Unit) { choices = loadChoices() }
                fun finishWith(stopId: String?) {
                    scope.launch {
                        WidgetData.choose(this@ChooseStopActivity, appWidgetId, stopId)
                        val glanceId = GlanceAppWidgetManager(this@ChooseStopActivity).getGlanceIdBy(appWidgetId)
                        StopWidget.refresh(this@ChooseStopActivity, glanceId)
                        setResult(Activity.RESULT_OK, result)
                        finish()
                    }
                }
                ChooseStopScreen(choices, chosen, onChoose = ::finishWith, onDone = { finishWith(chosen) })
            }
        }
    }

    /** My Stops, named as in the app; stops no longer in the schedule are left out. */
    private suspend fun loadChoices(): List<Choice> = withContext(Dispatchers.IO) {
        val ids = WidgetData.savedStopIds(this@ChooseStopActivity)
        val strings = ResourceStrings(this@ChooseStopActivity)
        val pocket = WidgetData.reader(this@ChooseStopActivity)
            ?: return@withContext emptyList()
        pocket.use { reader ->
            ids.mapNotNull { id ->
                runCatching { reader.stop(id) }.getOrNull()?.let { Choice(id, it.name, stopMeta(it, strings)) }
            }
        }
    }

    @Composable
    private fun ChooseStopScreen(choices: List<Choice>?, chosen: String?, onChoose: (String) -> Unit, onDone: () -> Unit) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            Column(
                Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState()).padding(vertical = 16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    stringResource(R.string.widget_choose_stop),
                    style = MaterialTheme.typography.headlineSmall,
                    modifier = Modifier.padding(horizontal = 16.dp).semantics { heading() },
                )
                Text(
                    stringResource(R.string.widget_choose_stop_detail),
                    color = pocketColors.secondaryText,
                    modifier = Modifier.padding(horizontal = 16.dp),
                )
                when {
                    choices == null -> {}
                    choices.isEmpty() -> {
                        Text(stringResource(R.string.widget_no_saved_stops), modifier = Modifier.padding(16.dp))
                        PrimaryButton(onClick = onDone, modifier = Modifier.padding(horizontal = 16.dp).testTag("widget-done")) {
                            Text(stringResource(R.string.done))
                        }
                    }
                    else -> choices.forEachIndexed { index, choice ->
                        if (index > 0) HorizontalDivider(Modifier.padding(start = 16.dp))
                        val isChosen = choice.id == chosen || (chosen == null && index == 0)
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 56.dp)
                                .clickable(role = Role.Button) { onChoose(choice.id) }
                                .semantics(mergeDescendants = true) { selected = isChosen }
                                .testTag("widget-stop-${choice.id}")
                                .padding(horizontal = 16.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(choice.name, style = MaterialTheme.typography.titleMedium)
                                Text(choice.meta, style = MaterialTheme.typography.bodySmall, color = pocketColors.secondaryText)
                            }
                            if (isChosen) Icon(Icons.Default.Check, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                        }
                    }
                }
                if (!choices.isNullOrEmpty()) {
                    TextButton(onClick = onDone, modifier = Modifier.padding(horizontal = 8.dp).heightIn(min = 48.dp)) {
                        Text(stringResource(R.string.cancel))
                    }
                }
            }
        }
    }
}
