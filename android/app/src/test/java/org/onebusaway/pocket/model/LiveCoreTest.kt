package org.onebusaway.pocket.model

import java.io.File
import java.nio.file.Files
import java.time.Instant
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedKey
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.core.Pocket
import org.onebusaway.pocket.core.PocketException
import org.onebusaway.pocket.core.RealtimeStatus
import org.onebusaway.pocket.core.SetupProgress
import org.onebusaway.pocket.service.LivePocketService
import org.onebusaway.pocket.service.MemorySealedValues
import org.onebusaway.pocket.service.MemoryStore
import org.onebusaway.pocket.service.ReversingSealer
import org.onebusaway.pocket.service.SavedStops
import org.onebusaway.pocket.service.SealedSecretStore

/**
 * The app's models against the real Rust core, built for this computer by
 * scripts/build-android.sh (`mise run android-core`) and loaded through
 * JNA, with the repo's GTFS fixture feed.
 */
class LiveCoreTest {
    private val dir: File = Files.createTempDirectory("pocket").toFile()

    @After fun cleanUp() {
        dir.deleteRecursively()
    }

    /** crates/oba-pocket-db/tests/fixtures/gtfs, zipped. */
    private fun fixtureZip(): File {
        val gtfs = File("../../crates/oba-pocket-db/tests/fixtures/gtfs")
        val zip = File(dir, "gtfs.zip")
        ZipOutputStream(zip.outputStream()).use { out ->
            gtfs.listFiles { f -> f.name.endsWith(".txt") }!!.forEach { file ->
                out.putNextEntry(ZipEntry(file.name))
                file.inputStream().use { it.copyTo(out) }
                out.closeEntry()
            }
        }
        return zip
    }

    @Test fun setsUpSearchesAndShowsArrivals() = runTest {
        val service = LivePocketService(Pocket.withDirectories(File(dir, "work").path, File(dir, "shared").path))
        // The list of agencies that comes with the app.
        val seattle = service.findFeeds("king county metro seattle", "US", 5u).first()
        assertTrue(seattle.hasRealtime && seattle.config.staticUrl.startsWith("https://"))
        assertTrue(!service.isSetUp())
        val reports = mutableListOf<SetupProgress>()
        val config = FeedConfig("file://${fixtureZip().absolutePath}", null, emptyList())
        val status = service.setup(config) { synchronized(reports) { reports += it } }
        assertEquals("Metro Transit", status.agencyName)
        assertTrue(service.isSetUp())
        assertEquals(SetupProgress.RealtimeChecked(RealtimeStatus.NotConfigured), reports.last())

        // The models, with the live core.
        val formatter = ArrivalFormatter(status.zone, XmlStrings, RiderFormats.US)
        // 2026-11-30 (a Monday) 14:00 in Seattle, when the fixture's buses run.
        val map = MapModel(service, SavedStops(MemoryStore()), formatter, modelScope()) { Instant.ofEpochSecond(1_796_076_000) }
        map.load()
        val found = service.searchStops("pike", 10u).stops
        assertEquals("3rd Ave & Pike St", found.first().name)
        map.toggleSave("1000")
        map.refreshBoard()
        val board = map.state.value.board.single()
        assertEquals("3rd Ave & Pike St", board.title)
        assertTrue(board.rows.any { it.route == "E Line" && it.minutes == "8 min" })
        assertEquals("Scheduled times · 2:00 PM", map.state.value.boardStatus)

        try {
            service.arrivals("no-such-stop", Instant.ofEpochSecond(1_796_076_000), 35u)
            fail("an unknown stop should fail")
        } catch (e: PocketException.UnknownStop) {
            assertEquals("Stop no-such-stop isn't in this agency's schedule.", riderMessage(e, XmlStrings).replace('’', '\''))
        }

        service.reset()
        assertTrue(!service.isSetUp())
    }

    @Test fun keepsTheRealtimeKeyInTheSecretStoreNotWithTheLinks() = runTest {
        val sealed = MemorySealedValues()
        val secrets = SealedSecretStore(sealed, ReversingSealer())
        val work = File(dir, "work").path
        val shared = File(dir, "shared")
        val service = LivePocketService(Pocket.withDirectories(work, shared.path, secrets))
        val key = FeedKey(KeyPlacement.HEADER, "Authorization", "s3cret-value")
        val config = FeedConfig(
            "file://${fixtureZip().absolutePath}", "file://${dir.absolutePath}/missing.pb", emptyList(),
            realtimeKey = key,
        )
        service.setup(config) {}

        val links = File(shared, "state.json").readText()
        assertTrue(links.contains("Authorization") && !links.contains("s3cret-value"))
        assertTrue(sealed.saved.values.single().contains("s3cret-value".reversed()))
        // The app opened again, and its widget: both read the key back.
        Pocket.withDirectories(work, shared.path, secrets).use { assertEquals(key, it.savedConfig()?.realtimeKey) }
        Pocket.reader(shared.path, secrets).use { assertEquals(key, it.savedConfig()?.realtimeKey) }

        service.reset()
        assertTrue(sealed.saved.isEmpty())
    }
}
