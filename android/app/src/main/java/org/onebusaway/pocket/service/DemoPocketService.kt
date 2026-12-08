package org.onebusaway.pocket.service

import java.time.Instant
import java.time.ZoneOffset
import kotlinx.coroutines.delay
import org.onebusaway.pocket.core.AlertItem
import org.onebusaway.pocket.core.ArrivalItem
import org.onebusaway.pocket.core.ArrivalStatus
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedStatus
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.core.KeyedRealtime
import org.onebusaway.pocket.core.MapRegion
import org.onebusaway.pocket.core.PocketException
import org.onebusaway.pocket.core.RealtimeCheck
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.core.RealtimeStatus
import org.onebusaway.pocket.core.SetupProgress
import org.onebusaway.pocket.core.StopArrivals
import org.onebusaway.pocket.core.StopList
import org.onebusaway.pocket.core.StopSummary
import org.onebusaway.pocket.model.ScheduleAge

/**
 * A [PocketService] with made-up downtown Seattle stops and buses, for UI
 * tests and screenshots: launch with `--ez demo true`. Nothing touches the
 * network or the Rust core.
 */
class DemoPocketService(setUp: Boolean = false, private val stepDelayMs: Long = 40) : PocketService {
    @Volatile private var isSetUp = setUp

    @Volatile private var canceled = false

    /** The feeds set up: the made-up agency's, until setup or Settings changes them. */
    @Volatile private var config = PRESET

    private data class Bus(val route: String, val color: String?, val headsign: String, val minutes: Long, val status: ArrivalStatus)

    override fun seattlePreset(): FeedConfig = PRESET

    override fun findFeeds(query: String, country: String?, limit: UInt): List<CatalogFeed> =
        AGENCIES.filter { "${it.name} ${it.place}".contains(query.trim(), ignoreCase = true) }.take(limit.toInt())

    override fun catalogFeedFor(staticUrl: String): CatalogFeed? = AGENCIES.firstOrNull { it.config.staticUrl == staticUrl }

    override suspend fun isSetUp(): Boolean = isSetUp

    override suspend fun savedConfig(): FeedConfig? = if (isSetUp) config else null

    override suspend fun setup(config: FeedConfig, onProgress: (SetupProgress) -> Unit): FeedStatus {
        canceled = false
        val total = 10_800_000uL
        for (step in 0..10) {
            pause()
            onProgress(SetupProgress.Downloading(total * step.toULong() / 10uL, total))
        }
        for (step in 0..10) {
            pause()
            onProgress(SetupProgress.Building(step / 10.0))
        }
        onProgress(SetupProgress.Built(STOPS.size.toULong()))
        onProgress(SetupProgress.CheckingRealtime)
        // Past building the map, setup finishes even if canceled.
        delay(stepDelayMs)
        onProgress(SetupProgress.RealtimeChecked(RealtimeStatus.Available))
        isSetUp = true
        this.config = config
        return status()
    }

    override suspend fun setRealtime(feeds: RealtimeFeeds): FeedStatus {
        if (!isSetUp) throw PocketException.NotSetUp()
        delay(stepDelayMs)
        config = config.copy(tripUpdatesUrl = feeds.tripUpdatesUrl, alertsUrl = feeds.alertsUrl, realtimeKey = feeds.key)
        return status()
    }

    private suspend fun pause() {
        delay(stepDelayMs)
        if (canceled) throw PocketException.Canceled()
    }

    override fun cancelSetup() {
        canceled = true
    }

    override suspend fun feedStatus(): FeedStatus = status()

    /** As Settings shows it: real-time just fetched, or none without a Trip Updates link. */
    private fun status(): FeedStatus {
        val now = Instant.now()
        val realtime = if (config.tripUpdatesUrl == null) RealtimeStatus.NotConfigured else RealtimeStatus.Available
        return STATUS.copy(
            config = config,
            importedAt = now.epochSecond - 3600,
            // Two months from today, so the made-up schedule never runs out.
            lastServiceDate = ScheduleAge.dateKey(now.plusSeconds(60L * 86_400), ZoneOffset.UTC),
            lastRealtime = RealtimeCheck(now.epochSecond - 12, realtime),
        )
    }

    override suspend fun mapRegion(): MapRegion = MapRegion(47.6100, -122.3380, 0.006, 0.006)

    override suspend fun stops(bounds: Bounds, maxCount: UInt): StopList {
        val inside = STOPS.map { it.first }.filter { bounds.contains(it.lat, it.lon) }
        return StopList(inside.take(maxCount.toInt()), inside.size > maxCount.toInt())
    }

    override suspend fun searchStops(query: String, limit: UInt): StopList {
        val found = STOPS.map { it.first }.filter { it.name.contains(query, ignoreCase = true) || it.id.startsWith(query) }
        return StopList(found.take(limit.toInt()), found.size > limit.toInt())
    }

    override suspend fun stop(id: String): StopSummary? = STOPS.firstOrNull { it.first.id == id }?.first

    override suspend fun arrivals(stopId: String, now: Instant, windowMinutes: UInt): StopArrivals {
        val (stop, buses) = STOPS.firstOrNull { it.first.id == stopId }
            ?: throw PocketException.UnknownStop(stopId)
        return StopArrivals(
            stop.id,
            stop.name,
            stop.code,
            stop.direction,
            buses.mapIndexed { index, bus -> item(bus, index, now) },
            RealtimeStatus.Available,
            ALERTS[stop.id].orEmpty(),
        )
    }

    override suspend fun arrivals(stopIds: List<String>, now: Instant, windowMinutes: UInt): List<StopArrivals> =
        stopIds.mapNotNull { id -> runCatching { arrivals(id, now, windowMinutes) }.getOrNull() }

    override suspend fun reset() {
        isSetUp = false
        config = PRESET
    }

    private companion object {
        val PRESET = FeedConfig(
            "https://metro.kingcounty.gov/GTFS/google_transit.zip",
            "https://s3.amazonaws.com/kcm-alerts-realtime-prod/tripupdates.pb",
            emptyList(),
        )

        /** Three agencies to find: one with predicted times, one without, one with them for a key. */
        val AGENCIES = listOf(
            CatalogFeed("demo-kcm", "King County Metro", "Seattle, Washington", "US", true, PRESET),
            CatalogFeed(
                "demo-keyed",
                "Harbor Transit",
                "Bremerton, Washington",
                "US",
                false,
                FeedConfig("https://example.com/harbor.zip", null, emptyList()),
                KeyedRealtime("https://example.com/harbor/tripupdates.pb", null, KeyPlacement.HEADER, "x-api-key", "https://example.com/keys"),
            ),
            CatalogFeed(
                "demo-ferry",
                "Vashon Island Ferry",
                "Vashon, Washington",
                "US",
                false,
                FeedConfig("https://example.com/ferry.zip", null, emptyList()),
            ),
        )
        const val RAPID_RIDE = "B21E28"

        /** A made-up detour at 3rd Ave & Pike St, in the agency's words. */
        val ALERTS = mapOf(
            "431" to listOf(
                AlertItem(
                    "demo",
                    "Route 21 is on detour near 35th Ave SW",
                    "Until further notice, Route 21 buses toward Westwood Village use SW Avalon Way between SW Genesee St and SW Alaska St. Board at the stop on SW Avalon Way & SW Yancy St.",
                    "https://onebusaway.org",
                ),
            ),
        )

        fun stop(id: String, name: String, lat: Double, lon: Double, direction: String, routes: List<String>) =
            StopSummary(id, id, name, lat, lon, direction, routes)

        val STOPS: List<Pair<StopSummary, List<Bus>>> = listOf(
            stop("431", "3rd Ave & Pike St", 47.6098, -122.3381, "S", listOf("E Line", "D Line", "C Line", "21")) to listOf(
                Bus("E Line", RAPID_RIDE, "Downtown Seattle", 0, ArrivalStatus.Early(3u)),
                Bus("D Line", RAPID_RIDE, "Uptown", 5, ArrivalStatus.Early(2u)),
                Bus("C Line", RAPID_RIDE, "West Seattle Alaska Junction", 5, ArrivalStatus.Late(2u)),
                Bus("21", null, "Westwood Village via 35th Ave SW", 15, ArrivalStatus.Late(5u)),
                Bus("D Line", RAPID_RIDE, "Uptown", 20, ArrivalStatus.Canceled),
                Bus("21", null, "Westwood Village via 35th Ave SW", 30, ArrivalStatus.Scheduled),
            ),
            stop("575", "3rd Ave & Pike St", 47.6101, -122.3377, "N", listOf("E Line")) to listOf(
                Bus("E Line", RAPID_RIDE, "Aurora Village", 3, ArrivalStatus.OnTime),
                Bus("E Line", RAPID_RIDE, "Aurora Village", 13, ArrivalStatus.Late(1u)),
                Bus("E Line", RAPID_RIDE, "Aurora Village", 23, ArrivalStatus.Scheduled),
            ),
            stop("1108", "Pike St & 4th Ave", 47.6105, -122.3368, "E", listOf("10", "11", "49")) to listOf(
                Bus("10", null, "Capitol Hill", 4, ArrivalStatus.OnTime),
                Bus("11", null, "Madison Park", 9, ArrivalStatus.Late(3u)),
                Bus("49", null, "University District", 16, ArrivalStatus.Scheduled),
                Bus("10", null, "Capitol Hill", 19, ArrivalStatus.Early(1u)),
            ),
            stop("1086", "3rd Ave & Pine St", 47.6113, -122.3393, "S", listOf("E Line", "21")) to listOf(
                Bus("E Line", RAPID_RIDE, "Downtown Seattle", 1, ArrivalStatus.Early(1u)),
                Bus("21", null, "Westwood Village via 35th Ave SW", 14, ArrivalStatus.Late(4u)),
            ),
            stop("1110", "Pine St & 4th Ave", 47.6119, -122.3381, "W", listOf("10", "11")) to listOf(
                Bus("10", null, "Downtown Seattle", 7, ArrivalStatus.OnTime),
                Bus("11", null, "Downtown Seattle", 12, ArrivalStatus.OnTime),
            ),
            stop("1053", "2nd Ave & Pike St", 47.6090, -122.3399, "N", listOf("13")) to listOf(
                Bus("13", null, "Seattle Pacific University", 6, ArrivalStatus.Late(2u)),
            ),
            stop("1140", "3rd Ave & Union St", 47.6086, -122.3366, "S", listOf("C Line", "21")) to listOf(
                Bus("C Line", RAPID_RIDE, "West Seattle Alaska Junction", 6, ArrivalStatus.Late(2u)),
                Bus("21", null, "Westwood Village via 35th Ave SW", 16, ArrivalStatus.Late(5u)),
            ),
        )

        val STATUS = FeedStatus(
            config = PRESET,
            agencyName = "King County Metro",
            timezone = "America/Los_Angeles",
            importedAt = 0,
            lastServiceDate = null,
            stopCount = STOPS.size.toULong(),
            routeCount = 9uL,
            storageBytes = 51_300_000uL,
            lastRealtime = null,
        )

        fun item(bus: Bus, index: Int, now: Instant): ArrivalItem {
            val predicted = now.epochSecond + bus.minutes * 60
            val deviation = when (val s = bus.status) {
                is ArrivalStatus.Early -> -s.minutes.toLong()
                is ArrivalStatus.Late -> s.minutes.toLong()
                else -> 0
            }
            val live = bus.status is ArrivalStatus.Early || bus.status is ArrivalStatus.Late || bus.status == ArrivalStatus.OnTime
            return ArrivalItem(
                tripId = "${bus.route}-$index",
                routeId = bus.route,
                routeName = bus.route,
                routeColor = bus.color,
                routeTextColor = if (bus.color == null) null else "FFFFFF",
                headsign = bus.headsign,
                scheduledTime = predicted - deviation * 60,
                predictedTime = if (live) predicted else null,
                minutesUntil = bus.minutes,
                status = bus.status,
            )
        }
    }
}
