package org.onebusaway.pocket.ui.map

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.EventBusy
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.AlertItem
import org.onebusaway.pocket.core.StopSummary
import org.onebusaway.pocket.model.ArrivalWindow
import org.onebusaway.pocket.model.BoardStop
import org.onebusaway.pocket.model.MapModel
import org.onebusaway.pocket.ui.PanelCard
import org.onebusaway.pocket.ui.PrimaryButton
import org.onebusaway.pocket.ui.isLargeText
import org.onebusaway.pocket.ui.openLink
import org.onebusaway.pocket.ui.theme.pocketColors

/** The panel's header: always in sight, at the top of the panel. */
@Composable
fun MyStopsHeader(state: MapModel.State, onToggle: () -> Unit) {
    val label = stringResource(if (state.sheetExpanded) R.string.my_stops_collapse else R.string.my_stops_expand)
    val title = @Composable {
        Text(
            stringResource(R.string.my_stops),
            style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold),
        )
    }
    val status = @Composable { modifier: Modifier ->
        Text(
            state.boardStatus,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = modifier.testTag("panel-subtitle"),
        )
    }
    val modifier = Modifier
        .fillMaxWidth()
        .heightIn(min = 48.dp)
        .clickable(role = Role.Button, onClickLabel = label, onClick = onToggle)
        .semantics(mergeDescendants = true) { heading() }
        .testTag("my-stops")
        .padding(horizontal = 16.dp, vertical = 6.dp)
    if (isLargeText()) {
        Column(modifier) {
            title()
            status(Modifier)
        }
    } else {
        Row(modifier, verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { title() }
            status(Modifier.padding(start = 8.dp))
        }
    }
}

/** The panel under the map with no stop selected: the rider's saved stops. */
@Composable
fun MyStopsContent(
    state: MapModel.State,
    located: Boolean,
    locate: () -> Unit,
    open: (String) -> Unit,
    remove: (String) -> Unit,
    openSettings: () -> Unit,
    wantMore: () -> Unit,
) {
    PanelColumn {
        state.scheduleNote?.let { ScheduleNote(it, openSettings) }
        if (state.board.isEmpty()) {
            PanelCard {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        stringResource(R.string.my_stops_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = pocketColors.secondaryText,
                    )
                    if (!located) {
                        PrimaryButton(onClick = locate, modifier = Modifier.testTag("stops-near-me")) {
                            Text(stringResource(R.string.show_stops_near_me))
                        }
                    }
                }
            }
        }
        state.board.forEach { stop ->
            if (stop.isGone) {
                GoneStopCard(stop) { remove(stop.id) }
            } else {
                BoardCard(stop, state.rows(stop)) { open(stop.id) }
            }
        }
        if (state.sheetExpanded) {
            PanelCard { WantMoreLink(R.string.want_more_my_stops, wantMore) }
        }
    }
}

/** A saved stop in My Stops, with its next buses. */
@Composable
private fun BoardCard(stop: BoardStop, rows: List<org.onebusaway.pocket.model.ArrivalRow>, open: () -> Unit) {
    val action = stringResource(R.string.saved_stop_action)
    PanelCard {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .clickable(onClickLabel = action, role = Role.Button, onClick = open)
                .testTag("saved-stop-${stop.id}")
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text(stop.title, style = MaterialTheme.typography.titleMedium)
                Text(stop.subtitle, style = MaterialTheme.typography.bodySmall, color = pocketColors.secondaryText)
                stop.alert?.let { AlertLine(it, maxLines = 2, modifier = Modifier.padding(top = 2.dp)) }
            }
            Icon(
                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                contentDescription = null,
                tint = pocketColors.secondaryText,
            )
        }
        if (rows.isEmpty()) {
            HorizontalDivider()
            Text(
                ArrivalWindow.noBuses(stringsOf()),
                style = MaterialTheme.typography.bodyMedium,
                color = pocketColors.secondaryText,
                modifier = Modifier.padding(16.dp),
            )
        }
        rows.forEach { row ->
            HorizontalDivider()
            ArrivalRowView(row, Modifier.padding(horizontal = 16.dp, vertical = 2.dp))
        }
    }
}

/** A saved stop the schedule no longer has: nothing to open, only removed. */
@Composable
private fun GoneStopCard(stop: BoardStop, remove: () -> Unit) {
    PanelCard {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.semantics(mergeDescendants = true) {}) {
                Text(stop.title, style = MaterialTheme.typography.titleMedium)
                Text(stop.subtitle, style = MaterialTheme.typography.bodySmall, color = pocketColors.secondaryText)
            }
            TextButton(onClick = remove, modifier = Modifier.testTag("remove-stop-${stop.id}")) {
                Text(stringResource(R.string.remove_gone_stop))
            }
        }
    }
}

/** The panel's header for the stop the rider tapped: its name, Save, and Close. */
@Composable
fun SelectedStopHeader(stop: StopSummary, meta: String, isSaved: Boolean, onToggleSave: () -> Unit, onClose: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.Top) {
        Column(Modifier.weight(1f).padding(top = 4.dp)) {
            Text(
                stop.name,
                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold),
                modifier = Modifier.semantics { heading() }.testTag("selected-stop-name"),
            )
            Text(meta, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.testTag("panel-subtitle"))
        }
        SaveStopButton(isSaved, onToggleSave)
        val closeAction = stringResource(R.string.close_stop_action)
        IconButton(
            onClick = onClose,
            modifier = Modifier.testTag("close-stop").semantics { onClick(label = closeAction) { onClose(); true } },
        ) {
            Icon(
                Icons.Default.Close,
                contentDescription = stringResource(R.string.close),
                tint = pocketColors.secondaryText,
                modifier = Modifier.size(28.dp).background(MaterialTheme.colorScheme.surfaceVariant, CircleShape).padding(4.dp),
            )
        }
    }
}

/** Save beside Close: an outlined star, filled once the stop is in My Stops. */
@Composable
private fun SaveStopButton(isSaved: Boolean, onClick: () -> Unit) {
    val haptics = LocalHapticFeedback.current
    val action = stringResource(if (isSaved) R.string.unsave_stop_action else R.string.save_stop_action)
    val label = stringResource(if (isSaved) R.string.saved else R.string.save_stop)
    IconButton(
        onClick = {
            haptics.performHapticFeedback(HapticFeedbackType.ToggleOn)
            onClick()
        },
        modifier = Modifier.testTag("save-stop").semantics {
            contentDescription = label
            stateDescription = ""
            onClick(label = action) { onClick(); true }
        },
    ) {
        Box(
            Modifier
                .size(32.dp)
                .clip(CircleShape)
                .background(if (isSaved) pocketColors.brandFill else MaterialTheme.colorScheme.surfaceVariant),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                if (isSaved) Icons.Default.Star else Icons.Outlined.StarOutline,
                contentDescription = null,
                tint = if (isSaved) pocketColors.onBrandFill else MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** Keeps the alert being read when the activity is made again. Nothing saved: none was open. */
private val AlertSaver = listSaver<AlertItem?, String?>(
    save = { alert -> alert?.let { listOf(it.id, it.title, it.body, it.url) } ?: emptyList() },
    restore = { saved ->
        val id = saved.getOrNull(0)
        val title = saved.getOrNull(1)
        if (id == null || title == null) null else AlertItem(id, title, saved.getOrNull(2), saved.getOrNull(3))
    },
)

/** Every bus in the next 35 minutes, for the stop the rider tapped. */
@Composable
fun SelectedStopContent(state: MapModel.State, onToggleRoute: (String?) -> Unit, openSettings: () -> Unit, wantMore: () -> Unit) {
    val routes = state.filterRoutes
    val rows = state.filteredSelectedRows
    // Kept as it was opened, as on iPhone, and here rather than in the
    // alerts' card: a refresh that drops the alert (or finds none at all,
    // which takes the card away) mustn't close it while it's being read.
    // Nor must turning the phone, which makes the activity again.
    var readingAlert by rememberSaveable(stateSaver = AlertSaver) { mutableStateOf<AlertItem?>(null) }
    readingAlert?.let { alert -> AlertDetail(alert) { readingAlert = null } }
    PanelColumn {
        state.scheduleNote?.let { ScheduleNote(it, openSettings) }
        if (state.selectedAlerts.isNotEmpty()) AlertsCard(state.selectedAlerts) { readingAlert = it }
        // Once the buses are in, so the picked routes don't show alone first.
        if (state.selectedRows != null && (routes.size > 1 || state.selectedFilter.isNotEmpty())) RouteFilter(routes, state.selectedFilter, onToggleRoute)
        PanelCard {
            Column(Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
                if (rows.isEmpty()) {
                    val text = state.selectionProblem
                        ?: if (state.selectedRows == null) stringResource(R.string.finding_buses) else ArrivalWindow.noBuses(stringsOf())
                    Box(Modifier.fillMaxWidth().heightIn(min = 48.dp), contentAlignment = Alignment.CenterStart) {
                        Text(
                            text,
                            style = MaterialTheme.typography.bodyMedium,
                            color = pocketColors.secondaryText,
                            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        )
                    }
                }
                rows.forEachIndexed { index, row ->
                    if (index > 0) HorizontalDivider()
                    ArrivalRowView(row, Modifier.testTag("arrival-row"))
                }
            }
        }
        PanelCard {
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                val note = MaterialTheme.typography.bodySmall
                Text(stringResource(R.string.buses_window, ArrivalWindow.MINUTES.toInt()), style = note, color = pocketColors.secondaryText)
                state.selectedRealtimeNote?.let { Text(it, style = note, color = pocketColors.secondaryText) }
                // The last refresh failed: the rows above are from before.
                if (state.selectionProblem != null && rows.isNotEmpty()) {
                    Text(
                        state.selectionProblem,
                        style = note,
                        color = pocketColors.secondaryText,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            }
            HorizontalDivider()
            WantMoreLink(R.string.want_more_stop, wantMore)
        }
    }
}

/** A service alert in a line: a warning sign and the agency's words. */
@Composable
private fun AlertLine(title: String, maxLines: Int, modifier: Modifier = Modifier) {
    val label = stringResource(R.string.alert_label, title)
    Row(
        modifier.clearAndSetSemantics { contentDescription = label },
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.Warning, contentDescription = null, tint = pocketColors.early, modifier = Modifier.size(20.dp))
        Text(title, style = MaterialTheme.typography.bodyMedium, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
    }
}

/** The selected stop's service alerts, above its buses: each opens in full. */
@Composable
private fun AlertsCard(alerts: List<AlertItem>, read: (AlertItem) -> Unit) {
    val action = stringResource(R.string.alert_action)
    PanelCard {
        alerts.forEachIndexed { index, alert ->
            if (index > 0) HorizontalDivider()
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clickable(onClickLabel = action, role = Role.Button) { read(alert) }
                    .testTag("alert-${alert.id}")
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AlertLine(alert.title, maxLines = 3, modifier = Modifier.weight(1f))
                Icon(
                    Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    tint = pocketColors.secondaryText,
                )
            }
        }
    }
}

/** A service alert in full: the agency's words, and its link for more. */
@Composable
private fun AlertDetail(alert: AlertItem, close: () -> Unit) {
    val context = LocalContext.current
    AlertDialog(
        onDismissRequest = close,
        modifier = Modifier.testTag("alert-detail"),
        // Both in the part that scrolls: an agency may put the whole alert
        // in its title, and Done must stay in reach.
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    alert.title,
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.semantics { heading() },
                )
                alert.body?.let { Text(it) }
            }
        },
        confirmButton = {
            TextButton(onClick = close, modifier = Modifier.testTag("alert-done")) { Text(stringResource(R.string.done)) }
        },
        dismissButton = alert.url?.let { url ->
            {
                TextButton(onClick = { context.openLink(url) }, modifier = Modifier.testTag("alert-link")) {
                    Text(stringResource(R.string.more_information))
                }
            }
        },
    )
}

/** The panel's scrolling content, with the room under it the navigation bar takes. */
@Composable
private fun PanelColumn(content: @Composable () -> Unit) {
    Column(
        Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp)
            .padding(top = 4.dp, bottom = 16.dp)
            .navigationBarsPadding(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) { content() }
}

/** The schedule has run out: a warning above the buses that opens Settings. */
@Composable
private fun ScheduleNote(text: String, openSettings: () -> Unit) {
    PanelCard(Modifier.clip(MaterialTheme.shapes.medium).clickable(role = Role.Button, onClick = openSettings).testTag("schedule-note")) {
        Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Default.EventBusy, contentDescription = null, tint = pocketColors.early)
            Text(text, style = MaterialTheme.typography.bodyMedium, color = pocketColors.early)
        }
    }
}

/** A sentence ending in "Get the full OneBusAway", which opens Want More. */
@Composable
private fun WantMoreLink(sentence: Int, onClick: () -> Unit) {
    val link = stringResource(R.string.want_more_link)
    val text = buildAnnotatedString {
        withStyle(SpanStyle(color = pocketColors.secondaryText)) { append(stringResource(sentence)) }
        append(" ")
        withStyle(SpanStyle(color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)) { append(link) }
    }
    Text(
        text,
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClickLabel = link, onClick = onClick)
            .padding(12.dp),
    )
}

@Composable
private fun stringsOf(): org.onebusaway.pocket.model.Strings {
    val context = androidx.compose.ui.platform.LocalContext.current
    return androidx.compose.runtime.remember(context) { org.onebusaway.pocket.model.ResourceStrings(context) }
}
