package org.onebusaway.pocket.service

import java.time.Instant
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedStatus
import org.onebusaway.pocket.core.MapRegion
import org.onebusaway.pocket.core.Pocket
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.core.SetupListener
import org.onebusaway.pocket.core.SetupProgress
import org.onebusaway.pocket.core.StopArrivals
import org.onebusaway.pocket.core.StopList
import org.onebusaway.pocket.core.StopSummary

/** A map viewport, in degrees. */
data class Bounds(
    val minLat: Double,
    val maxLat: Double,
    val minLon: Double,
    val maxLon: Double,
) {
    fun contains(lat: Double, lon: Double): Boolean =
        lat in minLat..maxLat && lon in minLon..maxLon
}

/**
 * Everything the app asks of OneBusAway Pocket's core. The app talks to
 * this, not to [Pocket], so its models can be tested with a fake.
 *
 * Every call may block on disk or network, so they all suspend: callers on
 * the main thread stay responsive.
 */
interface PocketService {
    /** King County Metro (Seattle), the ready-made agency on Welcome. */
    fun seattlePreset(): FeedConfig

    /**
     * Agencies in the list that comes with the app whose name or place has every word of [query]: those in
     * [country] (an ISO 3166-1 code) first.
     */
    fun findFeeds(query: String, country: String?, limit: UInt): List<CatalogFeed>

    /**
     * The agency in that list whose schedule is at [staticUrl], if it's one:
     * how Settings knows an agency already set up has real-time for a key.
     */
    fun catalogFeedFor(staticUrl: String): CatalogFeed?

    /** The rider's languages, most wanted first (BCP 47), for what the agency writes in several. */
    fun setLanguages(tags: List<String>) {}

    suspend fun isSetUp(): Boolean

    suspend fun savedConfig(): FeedConfig?

    /**
     * Sets up (or updates) [config]'s agency. [onProgress] is called in
     * order, possibly from a background thread.
     */
    suspend fun setup(config: FeedConfig, onProgress: (SetupProgress) -> Unit): FeedStatus

    /**
     * Stops a setup in progress, which then throws `PocketException.Canceled`
     * (unless it has already built the map: then it finishes).
     */
    fun cancelSetup()

    suspend fun feedStatus(): FeedStatus

    /**
     * Gives the agency already set up [feeds] as its real-time links and key
     * (or none), without downloading its schedule again. Checks Trip Updates
     * once (up to 20 seconds): the result's `lastRealtime` says how that
     * went. The feeds are saved even when the check fails.
     */
    suspend fun setRealtime(feeds: RealtimeFeeds): FeedStatus

    suspend fun mapRegion(): MapRegion?

    suspend fun stops(bounds: Bounds, maxCount: UInt): StopList

    suspend fun searchStops(query: String, limit: UInt): StopList

    suspend fun stop(id: String): StopSummary?

    suspend fun arrivals(stopId: String, now: Instant, windowMinutes: UInt): StopArrivals

    suspend fun arrivals(stopIds: List<String>, now: Instant, windowMinutes: UInt): List<StopArrivals>

    suspend fun reset()
}

/** [PocketService] backed by the Rust core. Each call runs on [Dispatchers.IO], since [Pocket]'s methods block. */
class LivePocketService(private val pocket: Pocket) : PocketService {
    override fun seattlePreset(): FeedConfig = org.onebusaway.pocket.core.seattlePreset()

    override fun findFeeds(query: String, country: String?, limit: UInt): List<CatalogFeed> =
        org.onebusaway.pocket.core.findFeeds(query, country, limit)

    override fun catalogFeedFor(staticUrl: String): CatalogFeed? = org.onebusaway.pocket.core.catalogFeedFor(staticUrl)

    override fun setLanguages(tags: List<String>) = pocket.setLanguages(tags)

    override suspend fun isSetUp(): Boolean = io { pocket.isSetUp() }

    override suspend fun savedConfig(): FeedConfig? = io { pocket.savedConfig() }

    override suspend fun setup(config: FeedConfig, onProgress: (SetupProgress) -> Unit): FeedStatus = io {
        pocket.setup(
            config,
            object : SetupListener {
                override fun onProgress(progress: SetupProgress) = onProgress(progress)
            },
        )
    }

    override fun cancelSetup() = pocket.cancelSetup()

    override suspend fun feedStatus(): FeedStatus = io { pocket.feedStatus() }

    override suspend fun setRealtime(feeds: RealtimeFeeds): FeedStatus = io { pocket.setRealtime(feeds) }

    override suspend fun mapRegion(): MapRegion? = io { pocket.mapRegion() }

    override suspend fun stops(bounds: Bounds, maxCount: UInt): StopList = io {
        pocket.stopsInBounds(bounds.minLat, bounds.maxLat, bounds.minLon, bounds.maxLon, maxCount)
    }

    override suspend fun searchStops(query: String, limit: UInt): StopList = io { pocket.searchStops(query, limit) }

    override suspend fun stop(id: String): StopSummary? = io { pocket.stop(id) }

    override suspend fun arrivals(stopId: String, now: Instant, windowMinutes: UInt): StopArrivals = io {
        pocket.arrivals(stopId, now.epochSecond, windowMinutes)
    }

    override suspend fun arrivals(stopIds: List<String>, now: Instant, windowMinutes: UInt): List<StopArrivals> = io {
        pocket.arrivalsForStops(stopIds, now.epochSecond, windowMinutes)
    }

    override suspend fun reset() = io { pocket.reset() }

    private suspend fun <T> io(block: () -> T): T = withContext(Dispatchers.IO) { block() }
}
