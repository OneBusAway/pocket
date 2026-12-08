package org.onebusaway.pocket.widget

import android.content.Context
import java.time.Instant
import org.onebusaway.pocket.core.Pocket
import org.onebusaway.pocket.model.ResourceStrings
import org.onebusaway.pocket.model.RiderFormats
import org.onebusaway.pocket.model.StopWidgetContent
import org.onebusaway.pocket.model.StopWidgetTimeline
import org.onebusaway.pocket.service.LivePocketService
import org.onebusaway.pocket.service.SavedStops
import org.onebusaway.pocket.service.SealedSecretStore
import org.onebusaway.pocket.service.SharedPreferencesStore

/**
 * The app's data as the widget sees it: the schedule in the shared
 * directory through `Pocket.reader` (which never writes), and My Stops.
 */
object WidgetData {
    /** Where the app keeps the schedule; see `PocketApplication`. */
    fun sharedDir(context: Context) = context.filesDir.resolve("pocket").resolve("shared")

    fun savedStopIds(context: Context): List<String> =
        SavedStops(SharedPreferencesStore(context, SAVED_STOPS)).ids.value

    /**
     * What [appWidgetId] shows now. A new reader each time, so it sees the
     * schedule as it is (the app may have updated or reset it).
     */
    suspend fun content(context: Context, appWidgetId: Int, now: Instant = Instant.now()): StopWidgetContent {
        val pocket = reader(context)
        try {
            val timeline = StopWidgetTimeline(
                pocket?.let(::LivePocketService),
                savedStopIds(context),
                ResourceStrings(context),
                RiderFormats.device(context),
            )
            return timeline.content(chosenStop(context, appWidgetId), now)
        } finally {
            pocket?.close()
        }
    }

    /**
     * The schedule as it is now, or null if there's none to read. Given
     * the app's key store: real-time needs the agency's key, if it has one.
     */
    fun reader(context: Context): Pocket? =
        runCatching { Pocket.reader(sharedDir(context).path, SealedSecretStore.forApp(context)) }.getOrNull()

    // The stop each widget shows, chosen in ChooseStopActivity.

    fun chosenStop(context: Context, appWidgetId: Int): String? =
        choices(context).getString(key(appWidgetId), null)

    fun choose(context: Context, appWidgetId: Int, stopId: String?) {
        choices(context).edit().apply {
            if (stopId == null) remove(key(appWidgetId)) else putString(key(appWidgetId), stopId)
        }.apply()
    }

    fun forget(context: Context, appWidgetIds: IntArray) {
        choices(context).edit().apply { appWidgetIds.forEach { remove(key(it)) } }.apply()
    }

    private fun choices(context: Context) = context.getSharedPreferences(CHOICES, Context.MODE_PRIVATE)

    private fun key(appWidgetId: Int) = "stop.$appWidgetId"

    /** The SharedPreferences files `PocketApplication` keeps saved stops in, and the widgets' choices. */
    const val SAVED_STOPS = "saved-stops"
    private const val CHOICES = "widgets"
}
