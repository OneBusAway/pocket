package org.onebusaway.pocket.model

import java.net.URI
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedStatus
import org.onebusaway.pocket.core.RealtimeCheck
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.core.RealtimeProblem
import org.onebusaway.pocket.core.RealtimeStatus
import org.onebusaway.pocket.service.AppVisibility
import org.onebusaway.pocket.service.PocketService

/** Settings: the feed's status, its real-time links and key, Update Now, and storage. */
class SettingsModel(
    private val service: PocketService,
    private val strings: Strings,
    private val formats: RiderFormats,
    private val now: () -> Instant = Instant::now,
    /** The phone's time zone: when the schedule was downloaded is the rider's day. */
    private val deviceZone: ZoneId = ZoneId.systemDefault(),
    private val visibility: AppVisibility = AppVisibility.AlwaysForeground,
) {
    /** "Real-Time": the agency's real-time links and key, being changed. */
    data class RealtimeEdit(
        val form: RealtimeForm,
        /** Where the agency gives out keys, if the list that comes with the app says. */
        val keyInfoUrl: String? = null,
        /** Save was asked for with problems: show them. */
        val showsErrors: Boolean = false,
        /** Saving, and checking that Trip Updates work. */
        val isSaving: Boolean = false,
        /** Why what was saved doesn't work, or couldn't be saved. */
        val problem: String? = null,
    )

    data class State(
        val agencyName: String = "",
        /** The links set up, as of load. */
        val config: FeedConfig? = null,
        /** The last real-time fetch, as of load; [realtimeLine] words it. */
        val lastRealtime: RealtimeCheck? = null,
        val loaded: Boolean = false,
        val scheduleLine: String = "",
        val storage: String = "",
        val problem: String? = null,
        /** The update in progress, if any. */
        val update: SetupModel? = null,
        /** Why the last update failed. */
        val updateFailure: String? = null,
        /** "Real-Time", while it's open. */
        val realtimeEdit: RealtimeEdit? = null,
    ) {
        val isUpdating: Boolean get() = update != null

        /** Real-time is set up (working or not): it's changed, not added. */
        val hasRealtime: Boolean
            get() = lastRealtime?.let { it.status != RealtimeStatus.NotConfigured } ?: (config?.tripUpdatesUrl != null)
    }

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()

    val isUpdating: Boolean get() = _state.value.isUpdating

    /** Called after Update Now succeeds or the real-time links change, so the map reloads; the update ends once it returns. */
    var onUpdated: suspend () -> Unit = {}

    suspend fun load() {
        try {
            show(service.feedStatus())
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            _state.update { it.copy(problem = riderMessage(e, strings)) }
        }
    }

    private fun show(status: FeedStatus) {
        val name = status.agencyName
            ?: runCatching { URI(status.config.staticUrl).host }.getOrNull()
            ?: strings.get(R.string.settings_your_agency)
        _state.update {
            it.copy(
                agencyName = name,
                config = status.config,
                lastRealtime = status.lastRealtime,
                loaded = true,
                scheduleLine = updatedText(status.importedAt),
                storage = fileSize(status.storageBytes.toLong(), strings, formats),
                problem = null,
            )
        }
    }

    // Real-time

    /**
     * Opens "Real-Time" on the links and key set up. An agency without
     * real-time whose entry in the list that comes with the app has it for a
     * key starts with that entry's links, and where to get a key.
     */
    fun editRealtime() {
        val state = _state.value
        val config = state.config ?: return
        if (state.isUpdating || state.realtimeEdit != null) return
        val catalog = if (config.tripUpdatesUrl == null) service.catalogFeedFor(config.staticUrl) else null
        val edit = RealtimeEdit(RealtimeForm.of(config, catalog), keyInfoUrl = catalog?.keyedRealtime?.infoUrl)
        _state.update { it.copy(realtimeEdit = edit) }
    }

    fun updateRealtime(form: RealtimeForm) = editing { it.copy(form = form) }

    /** Closes "Real-Time", unless it's saving: the check's answer is still to come. */
    fun closeRealtime() {
        if (_state.value.realtimeEdit?.isSaving == true) return
        _state.update { it.copy(realtimeEdit = null) }
    }

    /**
     * Saves the form's links and key, and checks them: "Real-Time" closes if
     * they work (or there are none now), and stays to say why if they don't.
     * They're saved either way. False if the form has problems to fix first.
     */
    suspend fun saveRealtime(): Boolean {
        val edit = _state.value.realtimeEdit ?: return true
        if (edit.isSaving) return true
        val feeds = edit.form.feeds
        if (feeds == null) {
            editing { it.copy(showsErrors = true) }
            return false
        }
        editing { it.copy(isSaving = true, problem = null) }
        try {
            val status = service.setRealtime(feeds)
            show(status)
            val unavailable = status.lastRealtime?.status as? RealtimeStatus.Unavailable
            if (unavailable == null) {
                _state.update { it.copy(realtimeEdit = null) }
            } else {
                editing { it.copy(problem = savedProblem(unavailable.reason, feeds)) }
            }
            // Saved even if they don't work: times on the map are no longer
            // from the old links.
            onUpdated()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            editing { it.copy(problem = riderMessage(e, strings)) }
        } finally {
            editing { it.copy(isSaving = false) }
        }
        return true
    }

    /** Why the links just saved don't work: a key the server turned down is named as that. */
    private fun savedProblem(reason: RealtimeProblem, feeds: RealtimeFeeds): String {
        val refused = reason is RealtimeProblem.ServerError && (reason.status.toInt() == 401 || reason.status.toInt() == 403)
        return if (refused && feeds.key != null) strings.get(R.string.realtime_key_refused) else realtimeProblem(reason)
    }

    private fun editing(change: (RealtimeEdit) -> RealtimeEdit) =
        _state.update { state -> state.copy(realtimeEdit = state.realtimeEdit?.let(change)) }

    /** Downloads the schedule again with the saved links. */
    suspend fun updateNow() {
        if (isUpdating) return
        val config = orNull { service.savedConfig() } ?: return
        // Checked again after the wait: a second tap may have started one.
        if (isUpdating) return
        val setup = SetupModel(config, service, strings, formats, visibility)
        _state.update { it.copy(update = setup, updateFailure = null) }
        try {
            setup.run()
            when (val phase = setup.phase) {
                is SetupModel.Phase.Failed -> _state.update { it.copy(updateFailure = phase.message) }
                SetupModel.Phase.Finished -> onUpdated()
                else -> {}
            }
        } finally {
            _state.update { it.copy(update = null) }
        }
        load()
    }

    /**
     * "Real-time working · fetched 2 minutes ago", as of now: call it again
     * as time passes (the screen does, each second) to keep it current.
     */
    fun realtimeLine(): String = _state.value.let { if (it.loaded) realtimeText(it.lastRealtime) else "" }

    private fun realtimeText(check: RealtimeCheck?): String {
        if (check == null) return strings.get(R.string.settings_realtime_not_checked)
        val checked = Instant.ofEpochSecond(check.checkedAt)
        // A fetch this second (or a moment ahead of the phone's clock).
        val justNow = checked.epochSecond - now().epochSecond > -1
        val elapsed = timeAgo(checked, now(), strings, formats)
        return when (val status = check.status) {
            RealtimeStatus.Available -> if (justNow) {
                strings.get(R.string.settings_realtime_working_just_now)
            } else {
                strings.get(R.string.settings_realtime_working, elapsed)
            }
            is RealtimeStatus.Unavailable -> if (justNow) {
                strings.get(R.string.settings_realtime_problem_just_now, realtimeProblem(status.reason))
            } else {
                strings.get(R.string.settings_realtime_problem, realtimeProblem(status.reason), elapsed)
            }
            RealtimeStatus.NotConfigured -> strings.get(R.string.settings_realtime_none)
        }
    }

    /** "Updated today, 3:12 AM", "Updated yesterday, 3:12 AM", "Updated Nov 21, 3:12 AM". */
    private fun updatedText(unix: Long): String {
        val time = formats.time(unix, deviceZone)
        val day = Instant.ofEpochSecond(unix).atZone(deviceZone).toLocalDate()
        val today = now().atZone(deviceZone).toLocalDate()
        return when (day) {
            today -> strings.get(R.string.settings_updated_today, time)
            today.minusDays(1) -> strings.get(R.string.settings_updated_yesterday, time)
            else -> strings.get(R.string.settings_updated_day, formats.shortDay(day), time)
        }
    }
}
