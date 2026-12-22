package org.onebusaway.pocket

import android.app.Application
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import org.onebusaway.pocket.core.Pocket
import org.onebusaway.pocket.core.setHttpTransport
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.ResourceStrings
import org.onebusaway.pocket.model.RiderFormats
import org.onebusaway.pocket.model.riderMessage
import org.onebusaway.pocket.net.AndroidHttpTransport
import org.onebusaway.pocket.service.ActivityVisibility
import org.onebusaway.pocket.service.DemoPocketService
import org.onebusaway.pocket.service.LivePocketService
import org.onebusaway.pocket.service.MemoryStore
import org.onebusaway.pocket.service.SavedStops
import org.onebusaway.pocket.service.SharedPreferencesStore
import org.onebusaway.pocket.widget.WidgetData
import org.onebusaway.pocket.widget.WidgetRefresh

/**
 * OneBusAway Pocket: installs the core's HTTPS, and holds the app model,
 * which outlives activities (a rotation, or the rider leaving and coming
 * back mid-setup).
 */
class PocketApplication : Application() {
    /** Work that outlives any screen: setup, Update Now, Change Agency. */
    val scope: CoroutineScope = MainScope()
    lateinit var visibility: ActivityVisibility
        private set

    private var app: Result<AppModel>? = null

    override fun onCreate() {
        super.onCreate()
        // Before any Pocket is made: the core fetches feeds through Android's own HTTPS.
        setHttpTransport(AndroidHttpTransport())
        visibility = ActivityVisibility(this)
    }

    /**
     * The app model, made on first use and started. With [demo] (UI tests,
     * screenshots: `--ez demo true`), made-up Seattle data, and saved stops
     * kept only in memory.
     */
    fun appModel(demo: Boolean): Result<AppModel> {
        app?.let { return it }
        val strings = ResourceStrings(this)
        val made = runCatching {
            val (service, savedStops, updates) = if (demo) {
                Triple(DemoPocketService(), SavedStops(MemoryStore()), null)
            } else {
                val root = filesDir.resolve("pocket")
                val pocket = Pocket.withDirectories(root.resolve("work").path, root.resolve("shared").path)
                Triple(
                    LivePocketService(pocket),
                    SavedStops(SharedPreferencesStore(this, WidgetData.SAVED_STOPS)),
                    SharedPreferencesStore(this, "updates"),
                )
            }
            if (!demo) {
                // The widget shows My Stops: redraw it when they, or their routes, change.
                scope.launch {
                    combine(savedStops.ids, savedStops.routes, ::Pair).drop(1).collect { WidgetRefresh.now(this@PocketApplication) }
                }
            }
            AppModel(
                service, savedStops, strings, RiderFormats.device(this), scope,
                visibility = visibility, updateStore = updates,
                onScheduleChanged = { if (!demo) WidgetRefresh.now(this) },
            ).also { model -> scope.launch { model.start() } }
        }.recoverCatching { throw StartupException(riderMessage(it, strings)) }
        app = made
        return made
    }

    private var language: String? = null

    /** Rewrites the model's text when the activity comes back in another language. */
    fun noticeLanguage(tags: String) {
        val previous = language
        language = tags
        // Service alerts come in the rider's language, when the agency writes them in it.
        if (previous != tags) app?.getOrNull()?.setLanguages(tags.split(',').filter { it.isNotBlank() })
        if (previous != null && previous != tags) app?.getOrNull()?.languageChanged()
    }

    class StartupException(message: String) : Exception(message)
}
