package org.onebusaway.pocket.ui.map

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MyLocation
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.BottomSheetScaffold
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberBottomSheetScaffoldState
import androidx.compose.material3.rememberStandardBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.traversalIndex
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.launch
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.MapModel
import org.onebusaway.pocket.ui.Links
import org.onebusaway.pocket.ui.openLink
import org.onebusaway.pocket.ui.theme.pocketColors

/** The home screen: the stop map, with search on top and My Stops (or the selected stop) below. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MapScreen(app: AppModel, map: MapModel) {
    val state by map.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()
    val focusManager = LocalFocusManager.current
    val searchFocus = remember { FocusRequester() }
    var searchFocused by remember { mutableStateOf(false) }
    var located by rememberSaveable { mutableStateOf(false) }
    var target by remember { mutableStateOf<CameraTarget?>(null) }
    var targets by remember { mutableIntStateOf(0) }
    var showsCredits by remember { mutableStateOf(false) }
    val location = rememberLocationPermission()

    // My Stops and the selected stop refresh every 30 seconds while the map
    // is on screen, and at once when the rider comes back.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(map, lifecycle) {
        var first = true
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            if (!first) map.refresh()
            first = false
            map.autoRefresh()
        }
    }
    // On launch and each time the rider comes back: a week-old schedule
    // updates by itself. Not canceled with the screen: it's Update Now.
    LifecycleStartEffect(app) {
        app.launch { updateScheduleIfOld() }
        onStopOrDispose {}
    }

    fun locate() {
        location.locate { here ->
            located = true
            targets += 1
            target = CameraTarget(here.latitude, here.longitude, 16.0, targets)
        }
    }

    val sheetState = rememberStandardBottomSheetState(initialValue = SheetValue.PartiallyExpanded, skipHiddenState = true)
    val scaffoldState = rememberBottomSheetScaffoldState(bottomSheetState = sheetState)
    // The panel pulled up or down by the rider, or by the model (a stop
    // closed brings it back half way).
    LaunchedEffect(sheetState.currentValue) { map.setSheetExpanded(sheetState.currentValue == SheetValue.Expanded) }
    LaunchedEffect(state.sheetExpanded) {
        val expanded = sheetState.currentValue == SheetValue.Expanded
        if (state.sheetExpanded && !expanded) sheetState.expand()
        if (!state.sheetExpanded && expanded) sheetState.partialExpand()
    }

    BackHandler(enabled = searchFocused || state.isSearching) {
        map.setQuery("")
        focusManager.clearFocus()
    }
    BackHandler(enabled = !searchFocused && !state.isSearching && state.selected != null, onBack = map::closeSelection)
    BackHandler(enabled = !searchFocused && !state.isSearching && state.selected == null && state.sheetExpanded) {
        map.setSheetExpanded(false)
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val screenHeight = maxHeight
        val screenHeightPx = constraints.maxHeight.toFloat()
        val peek = screenHeight * 0.42f
        var searchHeightPx by remember { mutableIntStateOf(0) }
        var controlsHeightPx by remember { mutableIntStateOf(0) }

        BottomSheetScaffold(
            scaffoldState = scaffoldState,
            sheetPeekHeight = peek,
            sheetContainerColor = pocketColors.panel,
            sheetShadowElevation = 8.dp,
            sheetContent = {
                Column(Modifier.fillMaxWidth().heightIn(min = peek)) {
                    val selected = state.selected
                    if (selected != null) {
                        SelectedStopHeader(
                            selected, map.selectedMeta(), state.isSaved(selected.id),
                            onToggleSave = { map.toggleSave(selected.id) },
                            onClose = map::closeSelection,
                        )
                        SelectedStopContent(state, map::toggleRoute, app::openSettings) { app.setWantMore(true) }
                    } else {
                        MyStopsHeader(state) { map.setSheetExpanded(!state.sheetExpanded) }
                        MyStopsContent(
                            state, located,
                            locate = ::locate,
                            open = { id -> scope.launch { map.open(id) } },
                            remove = map::unsave,
                            openSettings = app::openSettings,
                            wantMore = { app.setWantMore(true) },
                        )
                    }
                }
            },
        ) {
            Box(Modifier.fillMaxSize()) {
                StopMap(
                    initialRegion = state.initialRegion,
                    pins = state.pins,
                    savedIds = state.savedIds,
                    selectedId = state.selected?.id,
                    focus = state.focus,
                    target = target,
                    showsUserLocation = location.isAllowed,
                    dark = pocketColors.isDark,
                    topPaddingPx = searchHeightPx,
                    bottomPaddingPx = with(density) { peek.roundToPx() },
                    onViewportChanged = map::viewportChanged,
                    onSelect = { stop ->
                        focusManager.clearFocus()
                        map.select(stop)
                    },
                    modifier = Modifier.fillMaxSize().semantics { traversalIndex = 1f },
                )
                // Above the panel, wherever it's pulled to.
                Controls(
                    showsZoomHint = state.showsZoomHint,
                    onLocate = ::locate,
                    onCredits = { showsCredits = true },
                    modifier = Modifier
                        .onSizeChanged { controlsHeightPx = it.height }
                        .offset {
                            val sheetTop = runCatching { sheetState.requireOffset() }.getOrDefault(screenHeightPx)
                            IntOffset(0, (sheetTop - controlsHeightPx).toInt().coerceAtLeast(searchHeightPx))
                        },
                )
            }
        }

        // Search, over the map and the panel.
        Column(Modifier.fillMaxWidth().statusBarsPadding().imePadding().semantics { traversalIndex = -1f }) {
            SearchArea(
                query = state.query,
                onQuery = map::setQuery,
                onFocus = { searchFocused = it },
                onSearch = { focusManager.clearFocus() },
                openSettings = app::openSettings,
                focusRequester = searchFocus,
                modifier = Modifier.onSizeChanged { searchHeightPx = it.height },
            )
            if (state.isSearching) {
                SearchResults(
                    query = state.query,
                    results = state.searchResults,
                    noResults = state.noResults,
                    problem = state.searchProblem,
                    onChoose = { stop ->
                        focusManager.clearFocus()
                        map.choose(stop)
                    },
                    modifier = Modifier.weight(1f, fill = false).padding(bottom = 8.dp),
                )
            }
        }
    }

    if (location.showsLocationOff) {
        AlertDialog(
            onDismissRequest = { location.showsLocationOff = false },
            title = { Text(stringResource(R.string.location_off_title)) },
            text = { Text(stringResource(R.string.location_off_message)) },
            confirmButton = { TextButton(onClick = location::openAppSettings) { Text(stringResource(R.string.open_settings)) } },
            dismissButton = { TextButton(onClick = { location.showsLocationOff = false }) { Text(stringResource(R.string.not_now)) } },
        )
    }
    if (location.showsLocationFailed) {
        AlertDialog(
            onDismissRequest = { location.showsLocationFailed = false },
            title = { Text(stringResource(R.string.location_failed_title)) },
            text = { Text(stringResource(R.string.location_failed_message)) },
            confirmButton = {
                TextButton(onClick = { location.showsLocationFailed = false }) { Text(stringResource(android.R.string.ok)) }
            },
        )
    }
    if (showsCredits) {
        AlertDialog(
            onDismissRequest = { showsCredits = false },
            title = { Text(stringResource(R.string.map_credits_title)) },
            text = { Text(stringResource(R.string.map_credits_body)) },
            confirmButton = { TextButton(onClick = { showsCredits = false }) { Text(stringResource(R.string.close)) } },
            dismissButton = {
                TextButton(onClick = {
                    showsCredits = false
                    context.openLink(Links.OSM_COPYRIGHT)
                }) { Text(stringResource(R.string.map_credits_link)) }
            },
        )
    }
}

/** Over the map, above the panel: the zoom hint and the map's credit, and the locate button. */
@Composable
private fun Controls(showsZoomHint: Boolean, onLocate: () -> Unit, onCredits: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.Bottom,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (showsZoomHint) {
                Surface(shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.surface, shadowElevation = 2.dp) {
                    Text(
                        stringResource(R.string.zoom_in_hint),
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
            }
            val creditAction = stringResource(R.string.map_attribution_action)
            Surface(
                shape = RoundedCornerShape(50),
                color = MaterialTheme.colorScheme.surface.copy(alpha = 0.9f),
                modifier = Modifier.widthIn(max = 240.dp),
            ) {
                Box(
                    Modifier
                        .clickable(role = Role.Button, onClickLabel = creditAction, onClick = onCredits)
                        .heightIn(min = 48.dp)
                        .padding(horizontal = 12.dp)
                        .testTag("map-credits"),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        stringResource(R.string.map_attribution),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
        }
        Spacer(Modifier.size(0.dp))
        Surface(shape = CircleShape, color = MaterialTheme.colorScheme.surface, shadowElevation = 3.dp) {
            IconButton(onClick = onLocate, modifier = Modifier.size(52.dp).testTag("locate")) {
                Icon(Icons.Default.MyLocation, contentDescription = stringResource(R.string.show_my_location), tint = MaterialTheme.colorScheme.primary)
            }
        }
    }
}
