// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.android.prepare.CacheKeyGuard
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files

/**
 * Rule: a settings change that moves the shader cache key to a key without a prepared cache asks
 * first; Cancel keeps the old value. The engine's key is stood in for by one derived from the candidate env's
 * translator-stamp value that Original changes (RX_VK_W78_BOUNDED_SAM_F16).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CacheKeyGuardTest {

    private val keyPhone = "a1b2c3d4e5f60708"
    private val keyOriginal = "1122334455667788"

    @After
    fun tearDown() {
        EngineApiBridge.testCacheKeyProvider = null
    }

    private fun installEnvKey() {
        EngineApiBridge.testCacheKeyProvider = { path ->
            val original = File(path).readText().lines().contains("RX_VK_W78_BOUNDED_SAM_F16=0")
            JSONObject().apply {
                put("schema", 1)
                put("cache_key", if (original) keyOriginal else keyPhone)
                put("driver_build_id", ShaderCacheManager.PINNED_DRIVER_SHA256)
                put("engine_build_id", "test")
            }.toString()
        }
    }

    private fun prepared(cacheDir: File, key: String, current: Boolean = true, engine: String = "test") {
        cacheDir.mkdirs()
        ShaderCacheManager.programCacheFile(cacheDir, key).writeBytes(ByteArray(64) { 1 })
        val status = JSONObject().apply {
            put("schema", 1); put("phase", "done"); put("cache_key", key)
            put("driver_build_id", ShaderCacheManager.PINNED_DRIVER_SHA256)
            put("programs_count", 10); put("gfx_built", 10); put("cs_built", 10); put("failed_count", 0); put("rc", 0)
            if (!current) put("engine_build_id", engine)
        }.toString()
        // (a finished prepare of another key: PreparedSetups' setup-<key>.json)
        File(cacheDir, if (current) ShaderCacheManager.PREPARE_STATUS_FILENAME else "setup-$key.json").writeText(status)
    }

    private fun candidate(store: ClaysongSettingsStore, dataDir: File): String =
        store.renderEnvTxt(targetDir = dataDir, displayRefreshHz = 120, isInnerFoldScreen = false)

    private fun setup(): Triple<ClaysongSettingsStore, File, File> {
        val store = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
        val dataDir = Files.createTempDirectory("guard").toFile()
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME)
        installEnvKey()
        store.applyPresetTier(PresetCatalog.PresetTier.SWEET_SPOT)
        prepared(cacheDir, keyPhone)
        return Triple(store, dataDir, cacheDir)
    }

    @Test
    fun sameKey_noDialog() {
        val (store, dataDir, _) = setup()
        // Potato shares Sweet Spot's key (no switch that feeds it differs)
        store.applyPresetTier(PresetCatalog.PresetTier.POTATO)
        assertEquals(CacheKeyGuard.Decision.APPLY, CacheKeyGuard.check(dataDir, candidate(store, dataDir)))
        assertFalse(File(dataDir, CacheKeyGuard.CANDIDATE_ENV_FILENAME).exists())
    }

    @Test
    fun sameKey_noDialog_optimizedLossy() {
        val (store, dataDir, _) = setup()
        // Optimized lossy shares Sweet Spot's exact cache key: switching either way asks no re-prepare dialog
        store.applyPresetTier(PresetCatalog.PresetTier.OPTIMIZED_LOSSY)
        val lossyEnv = candidate(store, dataDir)
        assertTrue(lossyEnv.lines().contains("RX_VK_PRESET=optimized-lossy"))
        assertEquals(CacheKeyGuard.Decision.APPLY, CacheKeyGuard.check(dataDir, lossyEnv))
        assertFalse(File(dataDir, CacheKeyGuard.CANDIDATE_ENV_FILENAME).exists())

        store.applyPresetTier(PresetCatalog.PresetTier.SWEET_SPOT)
        val sweetSpotEnv = candidate(store, dataDir)
        assertFalse(sweetSpotEnv.lines().any { it.startsWith("RX_VK_PRESET=") })
        assertEquals(CacheKeyGuard.Decision.APPLY, CacheKeyGuard.check(dataDir, sweetSpotEnv))
        assertFalse(File(dataDir, CacheKeyGuard.CANDIDATE_ENV_FILENAME).exists())
    }

    @Test
    fun otherKeyWithPreparedCache_noDialog_applied() {
        val (store, dataDir, cacheDir) = setup()
        prepared(cacheDir, keyOriginal, current = false)
        store.applyPresetTier(PresetCatalog.PresetTier.ORIGINAL)
        assertEquals(CacheKeyGuard.Decision.APPLY, CacheKeyGuard.check(dataDir, candidate(store, dataDir)))
        assertEquals(PresetCatalog.PresetTier.ORIGINAL, store.preset)
    }

    @Test
    fun otherKeyWithoutPreparedCache_dialog_cancelKeepsOldValue() {
        val (store, dataDir, _) = setup()
        val before = store.snapshot()
        store.applyPresetTier(PresetCatalog.PresetTier.ORIGINAL)
        assertEquals(
            CacheKeyGuard.Decision.CONFIRM,
            CacheKeyGuard.check(dataDir, candidate(store, dataDir), freeBytes = { Long.MAX_VALUE })
        )
        assertEquals(
            CacheKeyGuard.Decision.CONFIRM_REPLACE,
            CacheKeyGuard.check(dataDir, candidate(store, dataDir), freeBytes = { 0L })
        )
        store.restore(before)   // (the dialog's Cancel)
        assertEquals(PresetCatalog.PresetTier.SWEET_SPOT, store.preset)
        assertEquals(768, store.shadowRes)
    }

    @Test
    fun nonKeySetting_doesNotQueryTheCacheKey() {
        val (store, dataDir, _) = setup()
        File(dataDir, EngineConfigWriter.ENV_FILENAME).writeText(candidate(store, dataDir))
        var queries = 0
        val provider = EngineApiBridge.testCacheKeyProvider!!
        EngineApiBridge.testCacheKeyProvider = { queries++; provider(it) }
        store.perfHudLevel = PresetCatalog.PerfHudLevel.FULL
        assertEquals(CacheKeyGuard.Decision.APPLY, CacheKeyGuard.check(dataDir, candidate(store, dataDir)))
        assertEquals(0, queries)
        // (a preset change can move the key: the engine is asked)
        store.applyPresetTier(PresetCatalog.PresetTier.ORIGINAL)
        CacheKeyGuard.check(dataDir, candidate(store, dataDir))
        assertEquals(1, queries)
    }

    private fun live(key: String, engine: String = "test") =
        EngineApiBridge.LiveCacheKey(1, key, ShaderCacheManager.PINNED_DRIVER_SHA256, engine)

    @Test
    fun prune_keepsThePreparedPresetsCachesUnlessSpaceIsShort_andDropsStaleOnes() {
        val (_, _, cacheDir) = setup()
        prepared(cacheDir, keyOriginal, current = false)
        prepared(cacheDir, "5555555555555555", current = false, engine = "older-build")   // Stale: another engine build
        ShaderCacheManager.programCacheFile(cacheDir, "deadbeefdeadbeef").writeBytes(ByteArray(8))   // unfinished
        // room: the prepared Original stays; the unfinished and the Stale caches go
        assertEquals(2, ShaderCacheManager.pruneOldProgramCaches(cacheDir, keyPhone, live(keyPhone), freeBytes = { Long.MAX_VALUE }))
        assertTrue(ShaderCacheManager.isKeyPrepared(cacheDir, live(keyOriginal)))
        assertFalse(ShaderCacheManager.programCacheFile(cacheDir, "5555555555555555").exists())
        assertFalse(ShaderCacheManager.programCacheFile(cacheDir, "deadbeefdeadbeef").exists())
        assertTrue(File(cacheDir, "setup-$keyPhone.json").isFile)   // (recorded by the prune)
        // no room: the other prepared cache goes too, least recently used first; the kept key never
        assertEquals(1, ShaderCacheManager.pruneOldProgramCaches(cacheDir, keyPhone, live(keyPhone), freeBytes = { 0L }))
        assertFalse(ShaderCacheManager.isKeyPrepared(cacheDir, live(keyOriginal)))
        assertTrue(ShaderCacheManager.isKeyPrepared(cacheDir, live(keyPhone)))
    }

    @Test
    fun readiness_acceptsAPreparedPresetFromItsSetupRecord() {
        val (_, dataDir, cacheDir) = setup()
        prepared(cacheDir, keyOriginal, current = false)
        val internal = Files.createTempDirectory("guard_internal").toFile()
        File(internal, ShaderCacheManager.MESA_CACHE_DIRNAME).apply { mkdirs() }.resolve("entry").writeBytes(ByteArray(4))
        val env = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_W78_BOUNDED_SAM_F16=0\n") }
        // prepare_status.json names Sweet Spot's key; the live key is Original's, ready from setup-<key>.json
        val check = ShaderCacheManager.checkPrePlayReady(dataDir, internal, env, cacheDir)
        assertTrue(check.reason, check.ready)
        // made by another engine build: Stale, a prepare is needed
        prepared(cacheDir, keyOriginal, current = false, engine = "older-build")
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internal, env, cacheDir).ready)
    }
}
