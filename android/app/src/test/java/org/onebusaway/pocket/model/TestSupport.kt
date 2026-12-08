package org.onebusaway.pocket.model

import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.coroutines.CompletableDeferred
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.AlertItem
import org.onebusaway.pocket.core.ArrivalItem
import org.onebusaway.pocket.core.ArrivalStatus
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedStatus
import org.onebusaway.pocket.core.MapRegion
import org.onebusaway.pocket.core.RealtimeCheck
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.core.RealtimeStatus
import org.onebusaway.pocket.core.SetupProgress
import org.onebusaway.pocket.core.StopArrivals
import org.onebusaway.pocket.core.StopList
import org.onebusaway.pocket.core.StopSummary
import org.onebusaway.pocket.service.AppVisibility
import org.onebusaway.pocket.service.Bounds
import org.onebusaway.pocket.service.PocketService

/** 2026-12-01 20:52 in Seattle. */
const val EVENING: Long = 1_796_187_120
val SEATTLE: ZoneId = ZoneId.of("America/Los_Angeles")
val eveningInstant: Instant = Instant.ofEpochSecond(EVENING)

/**
 * The app's English strings, read straight from res/values/strings.xml
 * (JVM tests have no Android resources), formatted as Android would.
 */
object XmlStrings : Strings {
    private val strings = mutableMapOf<String, String>()
    private val plurals = mutableMapOf<String, Map<String, String>>()
    private val stringNames: Map<Int, String> = names(R.string::class.java)
    private val pluralNames: Map<Int, String> = names(R.plurals::class.java)

    init {
        // Gradle runs unit tests in the module's directory.
        val file = File("src/main/res/values/strings.xml")
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
        val root = doc.documentElement
        val stringNodes = root.getElementsByTagName("string")
        for (i in 0 until stringNodes.length) {
            val node = stringNodes.item(i)
            strings[node.attributes.getNamedItem("name").nodeValue] = unescape(node.textContent)
        }
        val pluralNodes = root.getElementsByTagName("plurals")
        for (i in 0 until pluralNodes.length) {
            val node = pluralNodes.item(i)
            val items = mutableMapOf<String, String>()
            val children = node.childNodes
            for (j in 0 until children.length) {
                val child = children.item(j)
                if (child.nodeName == "item") {
                    items[child.attributes.getNamedItem("quantity").nodeValue] = unescape(child.textContent)
                }
            }
            plurals[node.attributes.getNamedItem("name").nodeValue] = items
        }
    }

    private fun names(type: Class<*>): Map<Int, String> =
        type.fields.associate { it.getInt(null) to it.name }

    private fun unescape(text: String): String =
        text.replace("\\n", "\n").replace("\\'", "'").replace("\\\"", "\"")

    override fun get(id: Int, vararg args: Any): String {
        val template = strings[stringNames[id]] ?: error("No string $id")
        return if (args.isEmpty()) template else String.format(Locale.US, template, *args)
    }

    override fun plural(id: Int, count: Int, vararg args: Any): String {
        val items = plurals[pluralNames[id]] ?: error("No plurals $id")
        val template = items[if (count == 1) "one" else "other"] ?: items.getValue("other")
        return String.format(Locale.US, template, *args)
    }
}

val SEATTLE_PRESET = FeedConfig(
    "https://metro.kingcounty.gov/GTFS/google_transit.zip",
    "https://s3.amazonaws.com/kcm-alerts-realtime-prod/tripupdates.pb",
    emptyList(),
)

fun stop(
    id: String,
    name: String,
    lat: Double = 47.6097,
    lon: Double = -122.3378,
    direction: String? = "S",
    code: String? = null,
    routes: List<String> = listOf("E Line"),
) = StopSummary(id, code, name, lat, lon, direction, routes)

val pike = stop("431", "3rd Ave & Pike St", code = "431")
val fourth = stop("1108", "Pike St & 4th Ave", lat = 47.6105, lon = -122.3368, direction = "E", routes = listOf("10", "11"))

private var tripCounter = 0

fun item(
    route: String = "E Line",
    headsign: String = "Downtown Seattle",
    scheduled: Long = EVENING,
    predicted: Long? = null,
    minutes: Long = 0,
    status: ArrivalStatus = ArrivalStatus.Scheduled,
    color: String? = null,
    textColor: String? = null,
    trip: String = "trip-${tripCounter++}",
) = ArrivalItem(trip, route, route, color, textColor, headsign, scheduled, predicted, minutes, status)

/** A [PocketService] the tests script and inspect. */
class FakePocketService(stops: List<StopSummary> = emptyList(), setUp: Boolean = false) : PocketService {
    var isSetUp = setUp
    var savedConfig: FeedConfig? = null
    var feedStatus = status()
    var region: MapRegion? = MapRegion(47.6097, -122.3378, 0.02, 0.02)
    var stops: List<StopSummary> = stops
    var boundsLimitExceeded = false
    val boundsQueries = mutableListOf<Bounds>()
    val searches = mutableListOf<String>()
    val arrivals = mutableMapOf<String, List<ArrivalItem>>()
    var realtime: RealtimeStatus = RealtimeStatus.Available
    val alerts = mutableMapOf<String, List<AlertItem>>()
    val arrivalCalls = mutableListOf<String>()
    val multiArrivalCalls = mutableListOf<List<String>>()
    val stopLookups = mutableListOf<String>()
    val setupConfigs = mutableListOf<FeedConfig>()
    var cancels = 0
    var resets = 0
    var failure: Exception? = null

    /** Stops whose times fail to load (asked for with others, they fail the lot). */
    val failingStops = mutableSetOf<String>()

    /** What `setup` does; by default, reports a normal setup and succeeds. */
    var setupScript: suspend (FeedConfig, (SetupProgress) -> Unit) -> FeedStatus = { _, report ->
        report(SetupProgress.Downloading(0uL, 10_800_000uL))
        report(SetupProgress.Downloading(10_800_000uL, 10_800_000uL))
        report(SetupProgress.Building(0.5))
        report(SetupProgress.Building(1.0))
        report(SetupProgress.Built(6268uL))
        report(SetupProgress.CheckingRealtime)
        report(SetupProgress.RealtimeChecked(RealtimeStatus.Available))
        status()
    }

    private fun failIfAsked() {
        failure?.let { throw it }
    }

    override fun seattlePreset(): FeedConfig = SEATTLE_PRESET

    /** What the list was asked for: (query, country, limit). */
    val feedSearches = mutableListOf<Triple<String, String?, UInt>>()

    /** The list that comes with the app. */
    var catalog = listOf(CatalogFeed("mdb-1", "Example Transit", "Springfield", "CA", false, FeedConfig("https://gtfs.example.org/feed.zip", null, emptyList())))

    override fun findFeeds(query: String, country: String?, limit: UInt): List<CatalogFeed> {
        feedSearches += Triple(query, country, limit)
        return catalog
    }

    override fun catalogFeedFor(staticUrl: String): CatalogFeed? = catalog.firstOrNull { it.config.staticUrl == staticUrl }

    /** The real-time Settings saved. */
    val realtimeFeeds = mutableListOf<RealtimeFeeds>()

    /** How the check of saved real-time goes; null for "none" without a Trip Updates link, else working. */
    var realtimeCheck: RealtimeStatus? = null

    /** What `setRealtime` throws, having saved nothing. */
    var realtimeFailure: Exception? = null

    override suspend fun setRealtime(feeds: RealtimeFeeds): FeedStatus {
        realtimeFailure?.let { throw it }
        realtimeFeeds += feeds
        val config = feedStatus.config.copy(tripUpdatesUrl = feeds.tripUpdatesUrl, alertsUrl = feeds.alertsUrl, realtimeKey = feeds.key)
        val status = realtimeCheck
            ?: if (feeds.tripUpdatesUrl == null) RealtimeStatus.NotConfigured else RealtimeStatus.Available
        savedConfig = config
        feedStatus = feedStatus.copy(config = config, lastRealtime = RealtimeCheck(EVENING, status))
        return feedStatus
    }

    override suspend fun isSetUp(): Boolean = isSetUp

    override suspend fun savedConfig(): FeedConfig? = savedConfig

    override suspend fun setup(config: FeedConfig, onProgress: (SetupProgress) -> Unit): FeedStatus {
        setupConfigs += config
        val status = setupScript(config, onProgress)
        isSetUp = true
        savedConfig = config
        return status
    }

    override fun cancelSetup() {
        cancels += 1
    }

    override suspend fun feedStatus(): FeedStatus {
        failIfAsked()
        return feedStatus
    }

    override suspend fun mapRegion(): MapRegion? = region

    override suspend fun stops(bounds: Bounds, maxCount: UInt): StopList {
        failIfAsked()
        boundsQueries += bounds
        val inside = stops.filter { bounds.contains(it.lat, it.lon) }
        return StopList(inside.take(maxCount.toInt()), boundsLimitExceeded)
    }

    override suspend fun searchStops(query: String, limit: UInt): StopList {
        failIfAsked()
        searches += query
        val found = stops.filter { it.name.contains(query, ignoreCase = true) || (it.code ?: it.id).startsWith(query) }
        return StopList(found.take(limit.toInt()), found.size > limit.toInt())
    }

    override suspend fun stop(id: String): StopSummary? {
        stopLookups += id
        return stops.firstOrNull { it.id == id }
    }

    override suspend fun arrivals(stopId: String, now: Instant, windowMinutes: UInt): StopArrivals {
        failIfAsked()
        arrivalCalls += stopId
        val stop = stops.firstOrNull { it.id == stopId }
        return StopArrivals(stopId, stop?.name ?: stopId, stop?.code, stop?.direction, arrivals[stopId].orEmpty(), realtime, alerts[stopId].orEmpty())
    }

    override suspend fun arrivals(stopIds: List<String>, now: Instant, windowMinutes: UInt): List<StopArrivals> {
        failIfAsked()
        multiArrivalCalls += stopIds
        if (stopIds.any { it in failingStops }) throw org.onebusaway.pocket.core.PocketException.Storage("disk full")
        return stopIds.mapNotNull { id ->
            val stop = stops.firstOrNull { it.id == id } ?: return@mapNotNull null
            StopArrivals(id, stop.name, stop.code, stop.direction, arrivals[id].orEmpty(), realtime, alerts[id].orEmpty())
        }
    }

    override suspend fun reset() {
        resets += 1
        isSetUp = false
        savedConfig = null
    }

    companion object {
        fun status(agency: String? = "King County Metro") = FeedStatus(
            config = SEATTLE_PRESET,
            agencyName = agency,
            timezone = "America/Los_Angeles",
            importedAt = EVENING - 3600,
            lastServiceDate = 20271231,
            stopCount = 6268uL,
            routeCount = 150uL,
            storageBytes = 51_300_000uL,
            lastRealtime = RealtimeCheck(EVENING - 12, RealtimeStatus.Available),
        )
    }
}

/** An [AppVisibility] the tests send to the background and back. */
class FakeVisibility : AppVisibility {
    override var backgroundCount: Long = 0
    override var isForeground: Boolean = true
    var waits = 0
    private var back = CompletableDeferred<Unit>()

    fun leave() {
        backgroundCount += 1
        isForeground = false
        back = CompletableDeferred()
    }

    fun comeBack() {
        isForeground = true
        back.complete(Unit)
    }

    override suspend fun awaitForeground() {
        waits += 1
        if (!isForeground) back.await()
    }
}

/**
 * A scope for the models on the test's dispatcher, so `advanceUntilIdle`
 * runs their work (it skips `backgroundScope`'s), but not the test's child:
 * work left waiting at the end doesn't hold the test up.
 */
fun kotlinx.coroutines.test.TestScope.modelScope(): kotlinx.coroutines.CoroutineScope =
    kotlinx.coroutines.CoroutineScope(coroutineContext + kotlinx.coroutines.SupervisorJob())
