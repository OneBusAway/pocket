package org.onebusaway.pocket.model

import java.time.Duration
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedStatus
import org.onebusaway.pocket.core.configWithRealtime
import org.onebusaway.pocket.core.keyedFeeds
import org.onebusaway.pocket.service.AppVisibility
import org.onebusaway.pocket.service.KeyValueStore
import org.onebusaway.pocket.service.PocketService
import org.onebusaway.pocket.service.SavedStops

/** The app: which screen is showing, and the models behind each. */
class AppModel(
    private val service: PocketService,
    private val savedStops: SavedStops,
    private val strings: Strings,
    private val formats: RiderFormats,
    private val scope: CoroutineScope,
    private val now: () -> Instant = Instant::now,
    private val deviceZone: ZoneId = ZoneId.systemDefault(),
    private val visibility: AppVisibility = AppVisibility.AlwaysForeground,
    /** Where the last automatic update's time is kept between launches. */
    private val updateStore: KeyValueStore? = null,
    /** The schedule was set up, updated or deleted: the home screen widget redraws. */
    private val onScheduleChanged: () -> Unit = {},
) {
    enum class Screen {
        /** Checking whether the app is set up. */
        Launching,
        Welcome,

        /** "Find Your Agency". */
        Agencies,

        /** An agency from the list whose real-time needs a key. */
        AgencyKey,

        /** "Your Agency's Feeds". */
        Feeds,

        /** "Building your map". */
        Building,

        /** The home screen. */
        Map,
    }

    data class State(
        val screen: Screen = Screen.Launching,
        val feedForm: FeedForm = FeedForm(),
        /** The form was submitted with problems: show them. */
        val showsFeedErrors: Boolean = false,
        /** The agency chosen from the list whose real-time needs a key, and the key typed for it. */
        val keyedAgency: CatalogFeed? = null,
        val agencyKey: String = "",
        /** Download was asked for without a key: say so. */
        val showsAgencyKeyError: Boolean = false,
        val setup: SetupModel? = null,
        val map: MapModel? = null,
        /** Settings, while it's open. */
        val settings: SettingsModel? = null,
        /** The "Want more?" screen. */
        val showsWantMore: Boolean = false,
        val problem: String? = null,
        /** Change Agency is deleting the schedule: don't start an update. */
        val isChangingAgency: Boolean = false,
    )

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()
    private val current: State get() = _state.value

    var setupJob: Job? = null
        private set

    /** Undoes a canceled setup that finished anyway. */
    var cleanupJob: Job? = null
        private set

    /** The last Settings opened: reopened as is while its Update Now runs. */
    private var lastSettings: SettingsModel? = null

    /** [showMap] is under way (a double tap on Show the Map). */
    private var showingMap = false

    /** A stop a link (the widget) asked to open before the map showed. */
    private var pendingStopId: String? = null

    /** Where Cancel on "Building your map" goes back to. */
    private var setupOrigin = Screen.Welcome
    private var feedConfig: FeedConfig? = null

    /** The schedule on the map, read when the map shows and after each update. */
    private var feedStatus: FeedStatus? = null

    /** When the schedule last started updating by itself, kept between launches. */
    private var lastAutomaticUpdate: Instant? =
        updateStore?.getLong(LAST_AUTOMATIC_UPDATE_KEY)?.let(Instant::ofEpochMilli)
        set(value) {
            field = value
            updateStore?.putLong(LAST_AUTOMATIC_UPDATE_KEY, value?.toEpochMilli())
        }

    suspend fun start() {
        if (orNull { service.isSetUp() } == true) {
            showMap()
        } else {
            _state.update { it.copy(screen = Screen.Welcome) }
        }
    }

    /**
     * Whether the agency is King County Metro, which already has a full
     * OneBusAway (Want more? says so). Before setup, Welcome offers it; on
     * the map with the agency's links unreadable, don't claim it's Seattle.
     */
    val isSeattle: Boolean
        get() = feedConfig?.let { it == service.seattlePreset() } ?: (current.map == null)

    // Setup

    fun trySeattle() = startSetup(service.seattlePreset(), Screen.Welcome)

    fun showAgencies() = _state.update { it.copy(screen = Screen.Agencies) }

    /** The agencies matching [query], those in [country] (the phone's region) first. */
    fun agencies(query: String, country: String?): List<CatalogFeed> = service.findFeeds(query, country, 200u)

    /** Sets [agency] up, or first asks for its key if its real-time needs one. */
    fun choose(agency: CatalogFeed) {
        if (agency.keyedRealtime == null) return startSetup(agency.config, Screen.Agencies)
        _state.update {
            // Back from the list to the same agency: the key typed is still there.
            val key = if (it.keyedAgency?.id == agency.id) it.agencyKey else ""
            it.copy(keyedAgency = agency, agencyKey = key, showsAgencyKeyError = false, screen = Screen.AgencyKey)
        }
    }

    fun updateAgencyKey(key: String) = _state.update { it.copy(agencyKey = key) }

    /** Starts setup with the agency's real-time and the key typed for it, or says a key is needed. */
    fun submitAgencyKey(): Boolean {
        val agency = current.keyedAgency ?: return false
        val keyed = agency.keyedRealtime ?: return false
        val key = current.agencyKey
        if (key.isBlank()) {
            _state.update { it.copy(showsAgencyKeyError = true) }
            return false
        }
        startSetup(configWithRealtime(agency.config, keyedFeeds(keyed, key)), Screen.AgencyKey)
        return true
    }

    /** Starts setup with the agency's schedule alone: a key can be added in Settings. */
    fun useScheduledTimesOnly() {
        val agency = current.keyedAgency ?: return
        startSetup(agency.config, Screen.AgencyKey)
    }

    fun showFeedForm() = _state.update { it.copy(showsFeedErrors = false, screen = Screen.Feeds) }

    fun backToWelcome() = _state.update { it.copy(screen = Screen.Welcome) }

    fun updateFeedForm(form: FeedForm) = _state.update { it.copy(feedForm = form) }

    /** Starts setup with the form's links, or shows its problems. */
    fun submitFeeds(): Boolean {
        val config = current.feedForm.config
        if (config == null) {
            _state.update { it.copy(showsFeedErrors = true) }
            return false
        }
        startSetup(config, Screen.Feeds)
        return true
    }

    fun cancelSetup() {
        val canceled = current.setup
        _state.update { it.copy(screen = setupOrigin, setup = null) }
        canceled ?: return
        canceled.cancel()
        // Cancel is hidden once the map is built, but progress reaches the
        // screen a moment late and the core's final indexing can't be
        // interrupted, so a cancel can still come too late. The rider asked
        // to stop: undo it, even if they've started another setup since,
        // which waits for this (that one may fail, and mustn't leave this
        // agency installed).
        val running = setupJob
        cleanupJob = scope.launch {
            running?.join()
            val state = canceled.state.value
            val finished = state.finishedDespiteCancel || state.phase == SetupModel.Phase.Finished
            if (!finished || current.screen == Screen.Map) return@launch
            orNull { service.reset() }
            onScheduleChanged()
        }
    }

    fun retrySetup() {
        val setup = current.setup ?: return
        setupJob = scope.launch { setup.run() }
    }

    private fun startSetup(config: FeedConfig, origin: Screen) {
        setupOrigin = origin
        val setup = SetupModel(config, service, strings, formats, visibility)
        _state.update { it.copy(setup = setup, screen = Screen.Building) }
        // A canceled setup's undo may be resetting: let it finish first, or
        // the reset would cancel this setup.
        val cleanup = cleanupJob
        setupJob = scope.launch {
            cleanup?.join()
            setup.run()
        }
    }

    // The map

    /** Shows the map, in the agency's time zone. */
    suspend fun showMap() {
        if (showingMap) return
        showingMap = true
        try {
            val status = orNull { service.feedStatus() }
            feedConfig = status?.config ?: orNull { service.savedConfig() }
            feedStatus = status
            val formatter = ArrivalFormatter(status?.zone ?: deviceZone, strings, formats)
            val map = MapModel(service, savedStops, formatter, scope, store = updateStore, now = now)
            _state.update { it.copy(map = map, setup = null, screen = Screen.Map) }
            showScheduleAge()
            onScheduleChanged()
            map.load()
            pendingStopId?.let { id ->
                pendingStopId = null
                map.open(id)
            }
        } finally {
            showingMap = false
        }
    }

    /**
     * Opens [stopId]'s panel on the map, as the widget's link asks: now if
     * the map is showing, else once it shows. Settings and Want More close.
     */
    fun openStop(stopId: String) {
        _state.update { it.copy(settings = null, showsWantMore = false) }
        val map = current.map
        if (map == null || current.screen != Screen.Map) {
            pendingStopId = stopId
            return
        }
        scope.launch { map.open(stopId) }
    }

    // Keeping the schedule current

    /**
     * Downloads a new schedule if the one on the map is a week old or about
     * to run out, as Update Now would (Settings shows its progress). Run
     * when the map shows and whenever the app comes back.
     */
    suspend fun updateScheduleIfOld() {
        if (current.screen != Screen.Map) return
        // Unreadable when the map showed: try again, or it'd never update.
        if (feedStatus == null && canUpdateAutomatically) {
            feedStatus = orNull { service.feedStatus() }
        }
        // Its last day may have passed since the map showed: say so even
        // while an update is already under way.
        showScheduleAge()
        val status = feedStatus
        if (!canUpdateAutomatically || status == null) return
        if (!ScheduleAge(status, now()).needsUpdate) return
        val last = lastAutomaticUpdate
        if (last != null && Duration.between(last, now()) < AUTOMATIC_UPDATE_INTERVAL) return
        lastAutomaticUpdate = now()
        // Settings' model, so opening Settings shows the update under way.
        val settings = current.settings ?: lastSettings ?: makeSettings()
        lastSettings = settings
        settings.updateNow()
    }

    /** On the map, with no update or Change Agency under way. */
    private val canUpdateAutomatically: Boolean
        get() = current.screen == Screen.Map && !current.isChangingAgency && lastSettings?.isUpdating != true

    /** Warns on the map once the schedule has run out. */
    private fun showScheduleAge() {
        val status = feedStatus ?: return
        val age = ScheduleAge(status, now())
        val day = age.lastServiceDay
        current.map?.scheduleNote = if (age.hasEnded && day != null) {
            strings.get(R.string.schedule_ran_out, formats.shortDay(day))
        } else {
            null
        }
    }

    /** The rider's languages, most wanted first (BCP 47): what service alerts are shown in. */
    fun setLanguages(tags: List<String>) = service.setLanguages(tags)

    /**
     * The rider chose another language (or clock setting): text already
     * written in the old one (times, "2 minutes ago") is written again.
     */
    fun languageChanged() {
        showScheduleAge()
        onScheduleChanged()
        scope.launch {
            current.map?.refresh()
            current.settings?.load()
        }
    }

    // Settings

    fun openSettings() {
        _state.update { it.copy(problem = null) }
        // Reopened as is while Update Now runs, or to show why it failed.
        val last = lastSettings
        if (last != null && (last.isUpdating || last.state.value.updateFailure != null)) {
            _state.update { it.copy(settings = last) }
            return
        }
        val settings = makeSettings()
        lastSettings = settings
        _state.update { it.copy(settings = settings) }
    }

    fun closeSettings() = _state.update { it.copy(settings = null) }

    fun setWantMore(shown: Boolean) = _state.update { it.copy(showsWantMore = shown) }

    private fun makeSettings(): SettingsModel {
        val settings = SettingsModel(service, strings, formats, now, deviceZone, visibility)
        settings.onUpdated = {
            // Unreadable just now: keep the old one, so updates by itself
            // and the ran-out warning carry on.
            orNull { service.feedStatus() }?.let { feedStatus = it }
            showScheduleAge()
            onScheduleChanged()
            current.map?.load()
        }
        return settings
    }

    /** "Change Agency (Start Over)": deletes the schedule and saved stops. */
    suspend fun changeAgency() {
        if (current.isChangingAgency) return
        _state.update { it.copy(isChangingAgency = true, problem = null) }
        try {
            try {
                service.reset()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // Failed before anything was gone: still set up, so say why
                // and stay. Failed partway: the map can't work without its
                // files, so finish starting over (setup clears what's left).
                if (service.isSetUp()) {
                    // Its files may have changed even so.
                    onScheduleChanged()
                    _state.update { it.copy(problem = riderMessage(e, strings)) }
                    return
                }
            }
            savedStops.removeAll()
            // Starting over: the next agency opens on its whole area.
            current.map?.forgetPlace()
            updateStore?.putStringList(MapModel.LAST_REGION_KEY, null)
            onScheduleChanged()
            lastSettings = null
            feedConfig = null
            feedStatus = null
            _state.update {
                it.copy(
                    settings = null, map = null, feedForm = FeedForm(),
                    keyedAgency = null, agencyKey = "", showsAgencyKeyError = false,
                    screen = Screen.Welcome,
                )
            }
        } finally {
            _state.update { it.copy(isChangingAgency = false) }
        }
    }

    /** Runs [block] in the app's scope, outliving any screen. */
    fun launch(block: suspend AppModel.() -> Unit): Job = scope.launch { block() }

    companion object {
        /** Waits this long between updates the app starts by itself, so a feed that's down isn't downloaded on every visit. */
        val AUTOMATIC_UPDATE_INTERVAL: Duration = Duration.ofHours(1)
        const val LAST_AUTOMATIC_UPDATE_KEY = "lastAutomaticUpdate"
    }
}
