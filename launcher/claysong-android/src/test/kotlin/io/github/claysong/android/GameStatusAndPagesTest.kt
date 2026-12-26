// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.provider.Settings
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.GameStatus
import io.github.claysong.android.ui.HomeTabBuilder
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.android.ui.SavesPageBuilder
import io.github.claysong.android.ui.UpdateState
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.File

/** The honest status model behind Home's main action, and the small parsers the revamped pages rely on. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GameStatusAndPagesTest {

    @After
    fun tearDown() {
        EngineApiBridge.testCacheKeyProvider = null
        io.github.claysong.android.ui.GameStatus.testLocalDevBundledOverride = null
    }

    @Test
    fun gameStatus_engineTruthReadinessTransitionsFromNeedsPrepareToReady() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "status_a4_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }

        val key = "1234567890abcdef"
        val driver = ShaderCacheManager.PINNED_DRIVER_SHA256
        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"$key","driver_build_id":"$driver","engine_build_id":"b38567a9"}"""
        }

        val before = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertEquals(
            GameStatus.NEEDS_PREPARE,
            HomeTabBuilder.resolveStatus(hasGameLibrary = true, prePlayReady = before.ready),
        )

        ShaderCacheManager.programCacheFile(cacheDir, key).writeBytes(ByteArray(2048) { 0x11 })
        File(File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME), "db").apply {
            parentFile?.mkdirs()
            writeBytes(ByteArray(2048) { 0x22 })
        }
        File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(
            JSONObject().apply {
                put("schema", 1)
                put("phase", "done")
                put("done", 500)
                put("total", 500)
                put("cache_key", key)
                put("driver_build_id", driver)
                put("programs_count", 500)
                put("pipeline_states_count", 500)
                put("gfx_built", 400)
                put("cs_built", 100)
                put("failed_count", 0)
                put("rc", 0)
                put("error", JSONObject.NULL)
                put("updated_ms", System.currentTimeMillis())
            }.toString(),
            Charsets.UTF_8,
        )

        val after = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertEquals(
            GameStatus.READY,
            HomeTabBuilder.resolveStatus(hasGameLibrary = true, prePlayReady = after.ready),
        )
        root.deleteRecursively()
    }

    @Test
    fun gameStatus_neverClaimsReadyWithoutAnInstalledGame() {
        io.github.claysong.android.ui.GameStatus.testLocalDevBundledOverride = false   // nothing set up, also on localDev
        val ctx = RuntimeEnvironment.getApplication()
        val settings = ClaysongSettingsStore(ctx)
        val dataDir = File(ctx.cacheDir, "status_${System.nanoTime()}").apply { mkdirs() }

        assertEquals(GameStatus.DUMP_MISSING, GameStatus.resolve(settings, dataDir))
        settings.onboardingComplete = true
        assertEquals(GameStatus.DUMP_MISSING, GameStatus.resolve(settings, dataDir))

        val dump = File(dataDir, "game.nup").apply { writeText("x") }
        settings.dumpPath = dump.absolutePath
        assertEquals("Verified files but no build is not ready", GameStatus.NEEDS_BUILD, GameStatus.resolve(settings, dataDir))

        dump.delete()
        assertEquals("A vanished file falls back to asking for files", GameStatus.DUMP_MISSING, GameStatus.resolve(settings, dataDir))
        dataDir.deleteRecursively()
    }

    @Test
    fun resolveStatus_enforcesStrictRecompiaPriorityAndNoLocalDevShortcut() {
        // 1) Missing storage permission always wins
        assertEquals(
            GameStatus.NO_PERMISSION,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = false,
                hasGameLibrary = true,
                prePlayReady = true,
            )
        )

        // 2) Active prepare job -> PREPARING; thermal paused -> PAUSED_THERMAL; user paused/interrupted -> PAUSED
        val runningJob = PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.RUNNING, percent = 35)
        assertEquals(
            GameStatus.PREPARING,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                jobState = runningJob,
            )
        )
        val thermalPausedJob = PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.PAUSED_THERMAL, percent = 40)
        assertEquals(
            GameStatus.PAUSED_THERMAL,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                jobState = thermalPausedJob,
            )
        )
        val userPausedJob = PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.PAUSED_USER, percent = 40)
        assertEquals(
            GameStatus.PAUSED,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                jobState = userPausedJob,
            )
        )
        val interruptedJob = PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.INTERRUPTED, percent = 40)
        assertEquals(
            GameStatus.PAUSED,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                jobState = interruptedJob,
            )
        )

        // 3) No game library -> DUMP_MISSING or NEEDS_BUILD
        assertEquals(
            GameStatus.DUMP_MISSING,
            HomeTabBuilder.resolveStatus(hasStoragePermission = true, hasGameLibrary = false, hasDump = false)
        )
        assertEquals(
            GameStatus.NEEDS_BUILD,
            HomeTabBuilder.resolveStatus(hasStoragePermission = true, hasGameLibrary = false, hasDump = true)
        )

        // 4) Stale library -> NEEDS_REBUILD
        assertEquals(
            GameStatus.NEEDS_REBUILD,
            HomeTabBuilder.resolveStatus(hasStoragePermission = true, hasGameLibrary = true, libraryStale = true, prePlayReady = true)
        )

        // 4b) Missing shader seed (!prePlayReady && missingShaderSeed) -> NEEDS_REBUILD even if a prior prepare FAILED or was INTERRUPTED
        val failedJob = PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.FAILED, errorMessage = "OOM")
        assertEquals(
            GameStatus.NEEDS_REBUILD,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                missingShaderSeed = true,
            )
        )
        assertEquals(
            GameStatus.NEEDS_REBUILD,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                missingShaderSeed = true,
                jobState = failedJob,
            )
        )
        assertEquals(
            GameStatus.NEEDS_REBUILD,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                missingShaderSeed = true,
                jobState = interruptedJob,
            )
        )

        // 4c) Already READY cache stays READY even if missingShaderSeed flag were true (reclaimed seed)
        assertEquals(
            GameStatus.READY,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = true,
                missingShaderSeed = true,
            )
        )

        // 5) Retryable failed prepare job (seed present) -> FAILED
        assertEquals(
            GameStatus.FAILED,
            HomeTabBuilder.resolveStatus(
                hasStoragePermission = true,
                hasGameLibrary = true,
                prePlayReady = false,
                missingShaderSeed = false,
                jobState = failedJob,
            )
        )

        // 6) Even on localDev (hasGameLibrary = true), !prePlayReady MUST return NEEDS_PREPARE (NO READY shortcut!)
        assertEquals(
            GameStatus.NEEDS_PREPARE,
            HomeTabBuilder.resolveStatus(hasStoragePermission = true, hasGameLibrary = true, prePlayReady = false)
        )

        // 7) READY only when hasStoragePermission && hasGameLibrary && !libraryStale && prePlayReady && no active/failed job
        assertEquals(
            GameStatus.READY,
            HomeTabBuilder.resolveStatus(hasStoragePermission = true, hasGameLibrary = true, prePlayReady = true)
        )
    }

    @Test
    fun updateState_roundTripsThroughSavedState() {
        for (state in listOf(UpdateState.Idle, UpdateState.Current, UpdateState.Available("0.2.0"),
            UpdateState.Blocked("bad signature"), UpdateState.Offline("timeout"))) {
            assertEquals(state, UpdateState.decode(state.encode()))
        }
        assertEquals("A check in flight is not restored as still running", UpdateState.Idle, UpdateState.decode(UpdateState.Checking.encode()))
    }

    @Test
    fun backupStamp_parsesUtcAndRejectsGarbage() {
        assertEquals(1796383232000L, SavesPageBuilder.stampMillis("20261204T112032Z"))
        assertNotNull(SavesPageBuilder.stampMillis("20250101T000000Z"))
        assertNull(SavesPageBuilder.stampMillis("not-a-stamp"))
    }

    @Test
    fun languageSetting_keepsEverySupportedLocale() {
        val settings = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
        for (tag in listOf("en", "es", "fr", "de", "pt", "it", "ja")) {
            settings.language = tag
            assertEquals(tag, settings.language)
        }
        settings.language = "xx"
        assertEquals("system", settings.language)
    }

    @Test
    fun allFilesAccess_mapsToNoPermissionAndBuildsManageStorageIntents() {
        try {
            // Default on Robolectric API 34 without MANAGE_EXTERNAL_STORAGE is false -> NO_PERMISSION
            GameStatus.testAllFilesAccessOverride = null
            assertFalse(GameStatus.hasAllFilesAccess())
            assertEquals(
                GameStatus.NO_PERMISSION,
                HomeTabBuilder.resolveStatus(
                    hasStoragePermission = GameStatus.hasAllFilesAccess(),
                    hasGameLibrary = false,
                ),
            )

            GameStatus.testAllFilesAccessOverride = true
            assertTrue(GameStatus.hasAllFilesAccess())
            assertEquals(
                GameStatus.DUMP_MISSING,
                HomeTabBuilder.resolveStatus(
                    hasStoragePermission = GameStatus.hasAllFilesAccess(),
                    hasGameLibrary = false,
                ),
            )
        } finally {
            GameStatus.testAllFilesAccessOverride = null
        }

        val appIntent = MainLauncherActivity.buildManageAllFilesAccessIntent("io.github.claysong")
        assertEquals(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, appIntent.action)
        assertEquals("package:io.github.claysong", appIntent.dataString)

        val fallbackIntent = MainLauncherActivity.buildManageAllFilesAccessFallbackIntent()
        assertEquals(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION, fallbackIntent.action)
    }
}
