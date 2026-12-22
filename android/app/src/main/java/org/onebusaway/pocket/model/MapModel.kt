package org.onebusaway.pocket.model

import java.time.Instant
import kotlin.math.abs
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.AlertItem
import org.onebusaway.pocket.core.MapRegion
import org.onebusaway.pocket.core.RealtimeStatus
import org.onebusaway.pocket.core.StopArrivals
import org.onebusaway.pocket.core.StopSummary
import org.onebusaway.pocket.service.Bounds
import org.onebusaway.pocket.service.KeyValueStore
import org.onebusaway.pocket.service.PocketService
import org.onebusaway.pocket.service.SavedStops

/** A point the map should move to (a search result the rider chose). */
data class MapFocus(val latitude: Double, val longitude: Double, val request: Int)

/** A saved stop and its next buses, for My Stops. */
data class BoardStop(
    val id: String,
    val title: String,
    val subtitle: String,
    val rows: List<ArrivalRow>,
    /** A service alert for the stop or its buses, in a line (the first, if there are several): opening the stop shows them all. */
    val alert: String? = null,
    /** Saved, but no longer in the schedule: the card says so, with a button that removes it. */
    val isGone: Boolean = false,
)

/** The home screen: the stop map, search, the selected stop, and My Stops. */
class MapModel(
    private val service: PocketService,
    private val savedStops: SavedStops,
    private val formatter: ArrivalFormatter,
    private val scope: CoroutineScope,
    /** Where the map was last left is kept here between launches (`null`: not kept). */
    store: KeyValueStore? = null,
    private val now: () -> Instant = Instant::now,
) {
    data class State(
        val initialRegion: MapRegion? = null,
        /** Stops in the viewport. */
        val stops: List<StopSummary> = emptyList(),
        /** More stops are in view than are drawn: zoom in to see them all. */
        val showsZoomHint: Boolean = false,
        val query: String = "",
        val searchResults: List<StopSummary> = emptyList(),
        val noResults: Boolean = false,
        /** Why the search failed. */
        val searchProblem: String? = null,
        val focus: MapFocus? = null,
        val selected: StopSummary? = null,
        /** Every bus at the selected stop in the arrival window; null until they load. */
        val selectedRows: List<ArrivalRow>? = null,
        /** Why the selected stop's buses couldn't load. */
        val selectionProblem: String? = null,
        /** Why the selected stop has no live times, when real-time failed. */
        val selectedRealtimeNote: String? = null,
        /** The selected stop's picked routes; none shows them all. */
        val selectedFilter: Set<String> = emptySet(),
        /** Service alerts for the selected stop and its buses. */
        val selectedAlerts: List<AlertItem> = emptyList(),
        val board: List<BoardStop> = emptyList(),
        val boardStatus: String = "",
        /** The schedule has run out: say so above the stops (set by AppModel). */
        val scheduleNote: String? = null,
        /** The panel under the map is pulled all the way up. */
        val sheetExpanded: Boolean = false,
        val savedIds: List<String> = emptyList(),
        /** The routes picked at saved stops. */
        val savedRoutes: Map<String, Set<String>> = emptyMap(),
    ) {
        val isSearching: Boolean get() = query.isNotBlank()

        /** The pins to draw: the viewport's stops, plus the selected stop. */
        val pins: List<StopSummary>
            get() {
                val selected = selected ?: return stops
                return if (stops.any { it.id == selected.id }) stops else stops + selected
            }

        /** Each route at the selected stop, in the order its next bus comes. */
        val selectedRoutes: List<String> get() = selectedRows.orEmpty().map { it.route }.distinct()

        /** The route filter's choices: the routes with a bus on the list, then any picked one without, so it can still be unpicked. */
        val filterRoutes: List<String> get() = selectedRoutes.let { running -> running + (selectedFilter - running.toSet()).sorted() }

        /** The selected stop's buses on the picked routes, or all of them. */
        val filteredSelectedRows: List<ArrivalRow> get() = selectedRows.orEmpty().on(selectedFilter)

        fun isSaved(id: String): Boolean = id in savedIds

        /** Without what was loaded for the selected stop: another stop, or none, is next. */
        fun withoutSelectionsTimes(): State = copy(
            selectedRows = null, selectionProblem = null, selectedRealtimeNote = null, selectedFilter = emptySet(),
            selectedAlerts = emptyList(),
        )

        /** Two buses per stop, or four with the panel pulled up. */
        fun rows(stop: BoardStop): List<ArrivalRow> =
            stop.rows.on(savedRoutes[stop.id].orEmpty()).take(if (sheetExpanded) 4 else 2)

        private fun List<ArrivalRow>.on(routes: Set<String>) = if (routes.isEmpty()) this else filter { it.route in routes }
    }

    private val strings = formatter.strings
    private val _state = MutableStateFlow(State(boardStatus = strings.get(R.string.my_stops_none_saved), savedIds = savedStops.ids.value, savedRoutes = savedStops.routes.value))
    val state: StateFlow<State> = _state.asStateFlow()

    private var pendingViewport: Job? = null
    private var pendingSearch: Job? = null
    private var pendingSelection: Job? = null
    private var focusRequests = 0

    /** The viewport last asked for, to reload its pins after Update Now. */
    private var lastBounds: Bounds? = null

    /** When the shown My Stops times were asked for: an older refresh that finishes late mustn't replace them. */
    private var boardAsOf = Instant.MIN

    /** The last My Stops refresh failed ("Couldn't get times"): the cards still showing are stale, so a save reloads them all. */
    private var boardFailed = false

    /** When the selected stop's shown times were asked for, likewise. */
    private var selectionAsOf = Instant.MIN

    /** Where the map was last left is kept here (`null`: not kept, or forgotten). */
    private var store: KeyValueStore? = store

    /** Where the map was last left, kept in [store]. */
    private var lastRegion: MapRegion?
        get() = store?.getStringList(LAST_REGION_KEY)?.takeIf { it.size == 4 }?.mapNotNull { it.toDoubleOrNull() }?.takeIf { it.size == 4 }
            ?.let { (lat, lon, latSpan, lonSpan) -> MapRegion(lat, lon, latSpan, lonSpan) }
            ?.takeIf { it.isPlaceable() }
        set(value) {
            store?.putStringList(LAST_REGION_KEY, value?.let { listOf(it.centerLat, it.centerLon, it.latSpan, it.lonSpan).map(Double::toString) })
        }

    /**
     * Where the map was left, read before the map shows: its first move (to
     * wherever it starts before it's placed) would otherwise replace it.
     */
    private val leftAt: MapRegion? = lastRegion

    /**
     * Whether the map has had somewhere to start. Stays set when a later
     * [load] can't read the agency's area, so the map keeps being kept.
     */
    private var placed = false

    /** Where the map starts, and My Stops. */
    suspend fun load() {
        // Where the map was left, if that's in the agency's area; else the whole area.
        val agency = orNull { service.mapRegion() }
        val last = leftAt
        val region = if (agency != null && last != null && agency.contains(last.centerLat, last.centerLon)) last else agency
        if (region != null) placed = true
        _state.update { it.copy(initialRegion = region) }
        // The pins and the selected stop may be from the old schedule.
        lastBounds?.let { loadStops(it) }
        refreshBoard()
        refreshSelection()
    }

    var scheduleNote: String?
        get() = _state.value.scheduleNote
        set(value) = _state.update { it.copy(scheduleNote = value) }

    fun setSheetExpanded(expanded: Boolean) = _state.update { it.copy(sheetExpanded = expanded) }

    // The viewport

    /**
     * Call as the map moves; loads its stops once it rests a moment. [shown]
     * is the part not under the search bar or panel, kept as where the map
     * was left (the map is placed back into that part).
     */
    fun viewportChanged(bounds: Bounds, shown: Bounds = bounds) {
        // Not before the map has somewhere to start: until then it's
        // wherever the map view begins, not where the rider left it.
        if (placed) {
            val region = MapRegion(
                (shown.minLat + shown.maxLat) / 2,
                (shown.minLon + shown.maxLon) / 2,
                shown.maxLat - shown.minLat,
                shown.maxLon - shown.minLon,
            )
            // Nothing shows between the search bar and the panel (a short
            // landscape screen, say): keep the last place that did.
            if (region.isPlaceable()) lastRegion = region
        }
        loadStops(bounds)
    }

    /**
     * Change Agency: forgets where the map was left, and stops keeping it,
     * so this map's last moves as it goes away aren't kept for the next
     * agency.
     */
    fun forgetPlace() {
        lastRegion = null
        store = null
    }

    private fun loadStops(bounds: Bounds) {
        lastBounds = bounds
        pendingViewport?.cancel()
        pendingViewport = scope.launch {
            delay(300)
            try {
                val found = service.stops(bounds, MAX_PINS)
                _state.update { it.copy(stops = found.stops, showsZoomHint = found.limitExceeded) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // Failed: keep the pins already drawn.
            }
        }
    }

    // Search

    fun setQuery(query: String) {
        if (query == _state.value.query) return
        _state.update { it.copy(query = query) }
        scheduleSearch()
    }

    private fun scheduleSearch() {
        pendingSearch?.cancel()
        // "No stops match" (or its failure) was about the old text.
        val text = _state.value.query.trim()
        _state.update { it.copy(noResults = false, searchProblem = null) }
        if (text.isEmpty()) {
            _state.update { it.copy(searchResults = emptyList()) }
            return
        }
        pendingSearch = scope.launch {
            delay(250)
            try {
                val found = service.searchStops(text, 5u)
                _state.update { it.copy(searchResults = found.stops, noResults = found.stops.isEmpty()) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // Don't leave the old text's results showing (and tappable)
                // under this text, and say why there are none.
                _state.update { it.copy(searchResults = emptyList(), searchProblem = riderMessage(e, strings)) }
            }
        }
    }

    /** The rider tapped a search result: centre on it and select it. */
    fun choose(stop: StopSummary) {
        setQuery("")
        focusRequests += 1
        _state.update { it.copy(focus = MapFocus(stop.lat, stop.lon, focusRequests)) }
        select(stop)
    }

    // Selection

    fun select(stop: StopSummary) {
        if (_state.value.selected?.id != stop.id) {
            _state.update { it.withoutSelectionsTimes() }
            selectionAsOf = Instant.MIN
            _state.update { it.copy(selectedFilter = savedStops.routes.value[stop.id].orEmpty()) }
        }
        _state.update { it.copy(selected = stop, sheetExpanded = false) }
        pendingSelection?.cancel()
        pendingSelection = scope.launch { refreshSelection() }
    }

    fun closeSelection() {
        pendingSelection?.cancel()
        // Back to My Stops with the map in sight.
        _state.update { it.withoutSelectionsTimes().copy(sheetExpanded = false, selected = null) }
    }

    /** Picks or unpicks [route] at the selected stop; `null` shows every route. A saved stop remembers it. */
    fun toggleRoute(route: String?) {
        val current = _state.value
        val picked = when (route) {
            null -> emptySet()
            in current.selectedFilter -> current.selectedFilter - route
            else -> current.selectedFilter + route
        }
        current.selected?.let { savedStops.setRoutes(it.id, picked) }
        _state.update { it.copy(selectedFilter = picked, savedRoutes = savedStops.routes.value) }
    }

    /** A saved stop tapped in My Stops: centre on it and select it. */
    suspend fun open(id: String) {
        val stop = orNull { service.stop(id) } ?: return
        choose(stop)
    }

    fun selectedMeta(): String = _state.value.selected?.let { stopMeta(it, strings) } ?: ""

    private suspend fun refreshSelection() {
        val stop = _state.value.selected ?: return
        val asOf = now()
        try {
            showSelected(service.arrivals(stop.id, asOf, ArrivalWindow.MINUTES), stop.id, asOf)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            showSelectionProblem(e, stop.id, asOf)
        }
    }

    /** Shows [board]'s times for the selected stop, [id]. */
    private fun showSelected(board: StopArrivals, id: String, asOf: Instant) {
        // An older refresh (a tap racing the timer) mustn't replace newer
        // times, nor times for another stop.
        if (_state.value.selected?.id != id || asOf < selectionAsOf) return
        selectionAsOf = asOf
        val realtime = board.realtime
        _state.update { current ->
            val rows = board.arrivals.map(formatter::row)
            val routes = rows.map { it.route }.distinct()
            current.copy(
                selectedRows = rows,
                selectedAlerts = board.alerts,
                // A saved stop's routes are kept while they have no bus; a
                // passing pick at another stop goes with its last one.
                selectedFilter = if (savedStops.contains(id)) current.selectedFilter else current.selectedFilter.intersect(routes.toSet()),
                selectedRealtimeNote = (realtime as? RealtimeStatus.Unavailable)?.let { realtimeProblem(it.reason) },
                selectionProblem = null,
            )
        }
    }

    private fun showSelectionProblem(e: Exception, id: String, asOf: Instant) {
        if (_state.value.selected?.id != id || asOf < selectionAsOf) return
        _state.update { it.copy(selectionProblem = riderMessage(e, strings)) }
    }

    // My Stops

    /** Saves or unsaves [id]. Unsaving drops its card; saving fetches only its times, not every saved stop's again. */
    fun toggleSave(id: String) {
        val current = _state.value
        savedStops.toggle(id, if (current.selected?.id == id) current.selectedFilter else emptySet())
        if (!savedStops.contains(id)) return removeFromBoard(id)
        _state.update { it.copy(savedIds = savedStops.ids.value, savedRoutes = savedStops.routes.value) }
        scope.launch { addToBoard(id) }
    }

    /**
     * Unsaves [id] (Remove, on a stop the schedule no longer has): its card
     * goes at once, and a second tap can't save it again as a toggle would.
     */
    fun unsave(id: String) {
        if (!savedStops.contains(id)) return
        savedStops.toggle(id)
        removeFromBoard(id)
    }

    private fun removeFromBoard(id: String) {
        val ids = savedStops.ids.value
        _state.update { current ->
            current.copy(
                savedIds = ids,
                savedRoutes = savedStops.routes.value,
                board = current.board.filter { it.id != id },
                boardStatus = if (ids.isEmpty()) strings.get(R.string.my_stops_none_saved) else current.boardStatus,
            )
        }
    }

    /** Adds the just-saved stop [id]'s card, in its place among the others. */
    private suspend fun addToBoard(id: String) {
        val others = savedStops.ids.value.filter { it != id }
        // The others' times aren't showing (not loaded yet, or they failed):
        // load them all, this one with them.
        if (others.isEmpty() || boardFailed || _state.value.board.map { it.id } != others) return refreshBoard()
        val asOf = now()
        val found = orNull { service.arrivals(listOf(id), asOf, ArrivalWindow.MINUTES) } ?: return refreshBoard()
        // Unsaved again, or My Stops changed while loading (a refresh that
        // started since includes it).
        val ids = savedStops.ids.value
        val place = ids.indexOf(id)
        if (place < 0 || boardFailed) return
        _state.update { current ->
            if (current.board.map { it.id } != ids.filter { it != id }) return@update current
            current.copy(board = current.board.toMutableList().apply { add(place, entry(id, found.firstOrNull { it.stopId == id })) })
        }
    }

    suspend fun refreshBoard() {
        refreshBoard(extra = null)
    }

    /**
     * Refreshes My Stops, fetching [extra]'s times (the selected stop) in the
     * same call: every call to the core waits its turn. Returns what came
     * back (null if it failed, with the failure) and when it was asked, or
     * null if nothing was.
     */
    private suspend fun refreshBoard(extra: String?): Fetched? {
        val ids = savedStops.ids.value
        _state.update { it.copy(savedIds = ids, savedRoutes = savedStops.routes.value) }
        if (ids.isEmpty()) {
            _state.update { it.copy(board = emptyList(), boardStatus = strings.get(R.string.my_stops_none_saved)) }
        }
        val asked = ids + listOfNotNull(extra).filter { it !in ids }
        if (asked.isEmpty()) return null
        val asOf = now()
        val fetched = try {
            Fetched(service.arrivals(asked, asOf, ArrivalWindow.MINUTES), null, asOf)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Fetched(null, e, asOf)
        }
        if (ids.isNotEmpty()) showBoard(fetched, ids)
        return fetched
    }

    /** A batch of times, or why it failed, and when it was asked. */
    private class Fetched(val boards: List<StopArrivals>?, val failure: Exception?, val asOf: Instant)

    private fun showBoard(fetched: Fetched, ids: List<String>) {
        val asOf = fetched.asOf
        val boards = fetched.boards
        if (boards == null) {
            // Not "None saved yet": there are saved stops, their times failed.
            // Nor if a newer refresh already showed times.
            if (savedStops.ids.value == ids && asOf >= boardAsOf) {
                boardFailed = true
                _state.update { current ->
                    current.copy(
                        boardStatus = strings.get(R.string.my_stops_failed),
                        // Don't keep showing a stop the rider just unsaved.
                        board = current.board.filter { it.id in ids },
                    )
                }
            }
            return
        }
        val found = boards.associateBy { it.stopId }
        // The list may have changed while loading.
        if (savedStops.ids.value != ids || asOf < boardAsOf) return
        boardAsOf = asOf
        boardFailed = false
        val entries = ids.map { entry(it, found[it]) }
        val live = ids.any { found[it]?.realtime == RealtimeStatus.Available }
        val time = formatter.time(asOf.epochSecond)
        _state.update {
            it.copy(
                board = entries,
                boardStatus = strings.get(if (live) R.string.my_stops_live else R.string.my_stops_scheduled, time),
            )
        }
    }

    /**
     * Saved stop [id]'s card. A stop the schedule no longer has gets no
     * times ([arrivals] is null): it stays listed, in the order saved, so
     * the rider can remove it.
     */
    private fun entry(id: String, arrivals: StopArrivals?): BoardStop {
        if (arrivals == null) {
            return BoardStop(
                id = id,
                title = stopNumber(id, strings),
                subtitle = strings.get(R.string.my_stops_gone),
                rows = emptyList(),
                isGone = true,
            )
        }
        return BoardStop(
            id = id,
            title = arrivals.stopName,
            subtitle = stopMeta(arrivals.stopCode ?: id, arrivals.direction, strings),
            rows = arrivals.arrivals.map(formatter::row),
            alert = arrivals.alerts.firstOrNull()?.title,
        )
    }

    /** Refreshes My Stops and the selected stop, in one call to the core. */
    suspend fun refresh() {
        val selectedId = _state.value.selected?.id
        val fetched = refreshBoard(extra = selectedId) ?: return
        if (selectedId == null) return
        val boards = fetched.boards
        val board = boards?.firstOrNull { it.stopId == selectedId }
        when {
            board != null -> showSelected(board, selectedId, fetched.asOf)
            boards == null -> showSelectionProblem(fetched.failure!!, selectedId, fetched.asOf)
            // Left out as gone from the schedule: asked alone, the core says why.
            else -> refreshSelection()
        }
    }

    /** Refreshes My Stops and the selected stop every 30 seconds until canceled (when the map leaves the screen). */
    suspend fun autoRefresh() {
        while (true) {
            delay(REFRESH_INTERVAL_MS)
            refresh()
        }
    }

    companion object {
        /** The most pins drawn at once. */
        const val MAX_PINS: UInt = 150u
        const val REFRESH_INTERVAL_MS = 30_000L
        const val LAST_REGION_KEY = "lastMapRegion"
    }
}

/** Whether the map can be placed on the region: a real area, on the globe. */
private fun MapRegion.isPlaceable(): Boolean =
    latSpan.isFinite() && lonSpan.isFinite() && latSpan > 0 && lonSpan > 0 &&
        centerLat - latSpan / 2 >= -90 && centerLat + latSpan / 2 <= 90 && centerLon.isFinite()

/** Whether the point is inside the region. */
fun MapRegion.contains(lat: Double, lon: Double): Boolean =
    abs(lat - centerLat) <= latSpan / 2 && abs(lon - centerLon) <= lonSpan / 2
