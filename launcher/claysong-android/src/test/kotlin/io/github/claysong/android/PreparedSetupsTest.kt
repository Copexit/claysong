// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.android.prepare.PreparedSetups
import io.github.claysong.android.prepare.PreparedSetups.State
import io.github.claysong.android.prepare.ShaderCacheManager
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PreparedSetupsTest {
    private val drv = "driverA"
    private val live = EngineApiBridge.LiveCacheKey(1, "cur", drv, "eng1")
    private val presets = mapOf("cur" to PresetCatalog.PresetTier.SWEET_SPOT, "nat" to PresetCatalog.PresetTier.ORIGINAL)
    private val dir: File = Files.createTempDirectory("setups").toFile()

    private fun status(key: String, phase: String = "done", driver: String = drv, engine: String? = null) =
        JSONObject().apply {
            put("schema", 1); put("phase", phase); put("cache_key", key); put("driver_build_id", driver)
            put("rc", if (phase == "done") 0 else -1); put("failed_count", 0); put("programs_count", 10)
            engine?.let { put("engine_build_id", it) }
        }.toString()

    private fun cache(key: String, mtime: Long = 1000L, record: String? = null) {
        File(dir, "programs-$key.bin").apply { writeBytes(ByteArray(100)); setLastModified(mtime) }
        File(dir, "programs-$key.idx").apply { writeBytes(ByteArray(10)); setLastModified(mtime) }
        record?.let { File(dir, "setup-$key.json").writeText(it) }
    }

    private fun setupsByKey() = PreparedSetups.scan(dir, live, presets).associateBy { it.key }

    @Test
    fun classifiesReadyPartialStaleAndCurrent() {
        File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(status("cur", phase = "programs"))
        cache("cur", record = status("cur")) // prepare_status.json (in progress) wins over the older record
        cache("nat", record = status("nat"))
        cache("olddrv", record = status("olddrv", driver = "driverB"))
        cache("oldeng", record = status("oldeng", engine = "eng0"))
        cache("norecord")
        val s = setupsByKey()
        assertEquals(State.PARTIAL, s.getValue("cur").state)
        assertTrue(s.getValue("cur").current)
        assertEquals(State.READY, s.getValue("nat").state)
        assertEquals(PresetCatalog.PresetTier.ORIGINAL, s.getValue("nat").tier)
        assertFalse(s.getValue("nat").current)
        assertEquals(State.STALE, s.getValue("olddrv").state)
        assertEquals(State.STALE, s.getValue("oldeng").state)
        assertEquals(State.PARTIAL, s.getValue("norecord").state)
        assertEquals(null, s.getValue("norecord").tier)
        assertEquals(110L, s.getValue("nat").bytes)
    }

    @Test
    fun cleanupNeverTouchesCurrentOrPipelineStateLists() {
        File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(status("cur", phase = "programs"))
        cache("cur")
        cache("nat", record = status("nat"))
        cache("olddrv", record = status("olddrv", driver = "driverB"))
        cache("norecord")
        val recorded = File(dir, ShaderCacheManager.PIPELINE_STATES_FILENAME).apply { writeText("x") }
        val shipped = File(dir, ShaderCacheManager.SHIPPED_PIPELINE_STATES_FILENAME).apply { writeText("x") }
        val freed = PreparedSetups.cleanup(dir, PreparedSetups.scan(dir, live, presets))
        assertEquals(220L, freed)
        assertEquals(setOf("cur", "nat"), setupsByKey().keys)
        assertTrue(File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).isFile)
        assertTrue(recorded.isFile && shipped.isFile)
        assertFalse(File(dir, "setup-olddrv.json").exists())
    }

    @Test
    fun lruPicksOldestNonCurrentAndHousekeepingStopsWhenSpaceIsBack() {
        cache("cur", mtime = 10L, record = status("cur"))
        cache("nat", mtime = 3000L, record = status("nat"))
        cache("other", mtime = 2000L, record = status("other"))
        cache("olddrv", mtime = 5000L, record = status("olddrv", driver = "driverB"))
        assertEquals("other", PreparedSetups.lruCandidate(PreparedSetups.scan(dir, live, presets))?.key)

        val res = PreparedSetups.housekeep(dir, live, presets, freeBytes = { 0L }, minFreeBytes = 100L)
        // Stale removed first; then LRU until nothing but Current is left (free stays 0 here)
        assertEquals(110L, res.staleFreed)
        assertEquals(listOf("other", "nat"), res.lruRemoved.map { it.key })
        assertEquals(setOf("cur"), setupsByKey().keys)
    }

    @Test
    fun housekeepingWithEnoughSpaceKeepsUsableSetups() {
        cache("cur", record = status("cur"))
        cache("nat", record = status("nat"))
        val res = PreparedSetups.housekeep(dir, live, presets, freeBytes = { Long.MAX_VALUE }, minFreeBytes = 100L)
        assertEquals(0L, res.staleFreed)
        assertTrue(res.lruRemoved.isEmpty())
        assertEquals(setOf("cur", "nat"), setupsByKey().keys)
    }

    @Test
    fun housekeepingKeepsTheOnlyReadySetupWhenTheLiveDriverFailedToLoad() {
        // Incident 2026-12-13: setup "a99a" Ready with driverA; the configured driver failed to load, so the live key
        // query fell back to the stock driver: another key, another driver, nothing prepared for it.
        File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(status("a99a"))
        cache("a99a", record = status("a99a"))
        val stockLive = EngineApiBridge.LiveCacheKey(1, "stock", "driverStock", "eng1")
        assertEquals(State.STALE, PreparedSetups.scan(dir, stockLive).single().state)
        val res = PreparedSetups.housekeep(dir, stockLive, emptyMap(), freeBytes = { 0L }, minFreeBytes = 100L)
        assertEquals(0L, res.staleFreed)
        assertTrue(res.lruRemoved.isEmpty())
        assertTrue(File(dir, "programs-a99a.bin").isFile && File(dir, "programs-a99a.idx").isFile)
        assertTrue(File(dir, "setup-a99a.json").isFile && File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).isFile)
    }

    @Test
    fun housekeepingCleansAnOldStaleSetupWhenTheLiveKeyIsReady() {
        cache("cur", record = status("cur"))
        cache("olddrv", record = status("olddrv", driver = "driverB"))
        val res = PreparedSetups.housekeep(dir, live, presets, freeBytes = { Long.MAX_VALUE }, minFreeBytes = 100L)
        assertEquals(110L, res.staleFreed)
        assertEquals(setOf("cur"), setupsByKey().keys)
        assertFalse(File(dir, "setup-olddrv.json").exists())
    }

    private fun pcFolder(key: String, statusJson: String?): Map<String, () -> java.io.InputStream> = buildMap {
        put("programs-$key.bin") { ByteArray(100).inputStream() }
        put("programs-$key.idx") { ByteArray(10).inputStream() }
        statusJson?.let { put(ShaderCacheManager.PREPARE_STATUS_FILENAME) { it.byteInputStream() } }
    }

    @Test
    fun importRejectsWrongKeyAndDriverAndAcceptsAPresetKey() {
        assertEquals(PreparedSetups.ImportOutcome.BadKey, PreparedSetups.import(pcFolder("unknown", null), dir, live, presets))
        assertEquals(PreparedSetups.ImportOutcome.BadDriver,
            PreparedSetups.import(pcFolder("nat", status("nat", driver = "driverB")), dir, live, presets))
        assertEquals(PreparedSetups.ImportOutcome.NotFound, PreparedSetups.import(emptyMap(), dir, live, presets))
        assertFalse(File(dir, "programs-unknown.bin").exists())

        assertEquals(PreparedSetups.ImportOutcome.Imported("cur"),
            PreparedSetups.import(pcFolder("cur", status("cur")), dir, live, presets))
        assertEquals(State.READY, setupsByKey().getValue("cur").state)
        assertEquals("cur", ShaderCacheManager.readPrepareStatus(dir)?.cacheKey)
    }

    @Test
    fun deletingCurrentDropsItsStatusSoTheGameAsksToPrepare() {
        File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(status("cur"))
        cache("cur", record = status("cur"))
        assertEquals(110L, PreparedSetups.delete(dir, "cur"))
        assertFalse(File(dir, ShaderCacheManager.PREPARE_STATUS_FILENAME).exists())
        assertTrue(PreparedSetups.scan(dir, live, presets).isEmpty())
    }
}
