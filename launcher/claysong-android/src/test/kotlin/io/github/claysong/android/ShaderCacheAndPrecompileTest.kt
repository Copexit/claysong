// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import io.github.claysong.android.prepare.NativeBuilderBridge
import io.github.claysong.android.prepare.NativePrepareBuilderBackend
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.PrepareBuilderBackend
import io.github.claysong.android.prepare.PrepareEtaEstimator
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.PreparedSetups
import io.github.claysong.android.prepare.SamplePrepareBuilder
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.prepare.ShaderPrepareLogParser
import io.github.claysong.android.prepare.ShaderPreparePhase
import io.github.claysong.android.prepare.ShaderPrepareProgress
import io.github.claysong.android.ui.GameStatus
import io.github.claysong.android.ui.HomeTabBuilder
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.launchercore.PrepareCoordinator
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.ByteArrayInputStream
import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShaderCacheAndPrecompileTest {

    companion object {
        private const val TEST_KEY_A = "a1b2c3d4e5f60708"
        private const val TEST_KEY_B = "1122334455667788"
        private const val TEST_DRIVER_A = ShaderCacheManager.PINNED_DRIVER_SHA256
        private const val TEST_DRIVER_B = "0000000000000000000000000000000000000000000000000000000000000001"
        private const val TEST_ENGINE_BUILD = "b38567a9"
    }

    @After
    fun tearDown() {
        EngineApiBridge.testCacheKeyProvider = null
        NativeBuilderBridge.testBuildSeedProvider = null
    }

    private fun installLiveKey(
        cacheKey: String = TEST_KEY_A,
        driverBuildId: String = TEST_DRIVER_A,
        engineBuildId: String = TEST_ENGINE_BUILD,
    ) {
        EngineApiBridge.testCacheKeyProvider = {
            JSONObject().apply {
                put("schema", 1)
                put("cache_key", cacheKey)
                put("driver_build_id", driverBuildId)
                put("engine_build_id", engineBuildId)
            }.toString()
        }
    }

    private fun writePrepareStatus(
        cacheDir: File,
        schema: Int = 1,
        phase: String = "done",
        done: Int = 100,
        total: Int = 100,
        cacheKey: String = TEST_KEY_A,
        driverBuildId: String = TEST_DRIVER_A,
        programsCount: Int = 100,
        pipelineStatesCount: Int = 100,
        gfxBuilt: Int = 800,
        csBuilt: Int = 200,
        failedCount: Int = 0,
        rc: Int = 0,
        error: String? = null,
        updatedMs: Long = System.currentTimeMillis(),
        cutShort: Int = 0,
    ): File {
        cacheDir.mkdirs()
        val file = File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
        file.writeText(
            JSONObject().apply {
                put("schema", schema)
                put("phase", phase)
                put("done", done)
                put("total", total)
                put("cache_key", cacheKey)
                put("driver_build_id", driverBuildId)
                put("programs_count", programsCount)
                put("pipeline_states_count", pipelineStatesCount)
                put("gfx_built", gfxBuilt)
                put("cs_built", csBuilt)
                put("failed_count", failedCount)
                if (cutShort > 0) {
                    put("cut_short", cutShort)
                    put("cut_short_step", "pipelines")
                }
                put("rc", rc)
                put("error", error ?: JSONObject.NULL)
                put("updated_ms", updatedMs)
            }.toString(2),
            Charsets.UTF_8,
        )
        return file
    }

    private fun populateValidCacheArtifacts(
        cacheDir: File,
        internalDir: File,
        cacheKey: String = TEST_KEY_A,
        driverBuildId: String = TEST_DRIVER_A,
        gfxBuilt: Int = 800,
        csBuilt: Int = 200,
    ) {
        cacheDir.mkdirs()
        ShaderCacheManager.programCacheFile(cacheDir, cacheKey).writeBytes(ByteArray(4096) { 0x23 })
        File(cacheDir, ShaderCacheManager.CLAYSONG_PIPELINES_FILENAME).writeBytes(ByteArray(4096) { 0x24 })
        val mesaDir = File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME).apply { mkdirs() }
        File(mesaDir, "a1b2c3.bin").writeBytes(ByteArray(512) { 0x33 })
        writePrepareStatus(
            cacheDir = cacheDir,
            cacheKey = cacheKey,
            driverBuildId = driverBuildId,
            gfxBuilt = gfxBuilt,
            csBuilt = csBuilt,
        )
    }

    @Test
    fun a4EngineTruthReadiness_validReadyAndAllFailClosedConditions() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "a4_truth_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }

        // 1) Valid prepare_status.json + matching key/driver + programs-<key>.bin + mesa_cache -> READY
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)
        populateValidCacheArtifacts(cacheDir, internalDir, TEST_KEY_A, TEST_DRIVER_A, gfxBuilt = 900, csBuilt = 150)

        val readyCheck = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertTrue("Expected READY, got: ${readyCheck.reason}", readyCheck.ready)
        assertFalse(readyCheck.driverChanged)
        assertFalse(readyCheck.keyChanged)
        assertEquals(TEST_KEY_A, readyCheck.liveCacheKey?.cacheKey)
        assertEquals(900, readyCheck.statusSnapshot?.gfxBuilt)
        assertEquals(150, readyCheck.statusSnapshot?.csBuilt)
        assertEquals(
            GameStatus.READY,
            HomeTabBuilder.resolveStatus(hasGameLibrary = true, prePlayReady = readyCheck.ready),
        )
        assertEquals(ShaderCacheManager.ShaderCacheState.READY, ShaderCacheManager.inspect(dataDir, internalDir, envFile).state)

        // 2) cache_key mismatch -> NEEDS_PREPARE (keyChanged = true)
        installLiveKey(TEST_KEY_B, TEST_DRIVER_A)
        val keyMismatch = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(keyMismatch.ready)
        assertTrue(keyMismatch.keyChanged)
        assertFalse(keyMismatch.driverChanged)
        assertEquals(
            GameStatus.NEEDS_PREPARE,
            HomeTabBuilder.resolveStatus(hasGameLibrary = true, prePlayReady = keyMismatch.ready),
        )

        // 3) driver_build_id mismatch -> NEEDS_PREPARE (driverChanged = true) & DRIVER_MISMATCH in inspect()
        installLiveKey(TEST_KEY_A, TEST_DRIVER_B)
        val driverMismatch = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(driverMismatch.ready)
        assertTrue(driverMismatch.driverChanged)
        assertEquals(
            GameStatus.NEEDS_PREPARE,
            HomeTabBuilder.resolveStatus(hasGameLibrary = true, prePlayReady = driverMismatch.ready),
        )
        assertEquals(ShaderCacheManager.ShaderCacheState.DRIVER_MISMATCH, ShaderCacheManager.inspect(dataDir, internalDir, envFile).state)

        // Restore matching key/driver for remaining fail-closed checks
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // 4) failed_count > 0 -> fail closed
        writePrepareStatus(cacheDir, failedCount = 1)
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)

        // 4b) a step cut short by the engine's memory floor (done, rc 0) -> fail closed, and not a finished setup
        writePrepareStatus(cacheDir, cutShort = 1)
        val cut = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(cut.ready)
        assertTrue(cut.reason, cut.reason.contains("cut short"))
        assertEquals(1, cut.statusSnapshot?.cutShort)
        assertEquals("pipelines", cut.statusSnapshot?.cutShortStep)
        assertNull(ShaderCacheManager.preparedCacheKey(cacheDir))
        PreparedSetups.recordFinished(cacheDir)
        assertFalse(File(cacheDir, "setup-$TEST_KEY_A.json").exists())

        // 5) rc != 0 -> fail closed
        writePrepareStatus(cacheDir, rc = 2)
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)

        // 6) phase != "done" -> fail closed
        writePrepareStatus(cacheDir, phase = "precompiling", rc = 0)
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)

        // 7) gfx_built == 0 -> fail closed
        writePrepareStatus(cacheDir, gfxBuilt = 0, csBuilt = 200)
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)

        // 8) cs_built == 0 -> fail closed
        writePrepareStatus(cacheDir, gfxBuilt = 800, csBuilt = 0)
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)

        // Restore valid status
        writePrepareStatus(cacheDir)
        assertTrue(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)

        // 9) Missing programs-<key>.bin -> fail closed
        val programsFile = ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_A)
        programsFile.delete()
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)
        programsFile.writeBytes(ByteArray(4096) { 0x23 })

        // 10) Empty / missing mesa_cache -> fail closed
        File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME).deleteRecursively()
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir).ready)
        File(File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME), "db").apply {
            parentFile?.mkdirs()
            writeBytes(ByteArray(512) { 0x33 })
        }

        // 11) nativeQueryCacheKey == null -> fail closed
        EngineApiBridge.testCacheKeyProvider = { null }
        val nullKey = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(nullKey.ready)
        assertNull(nullKey.liveCacheKey)

        root.deleteRecursively()
    }

    @Test
    fun shaderCacheManager_inspectsMissingIncompleteReadyDriverMismatchAndClear() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "shader_mgr_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // 1) MISSING when empty
        val missing = ShaderCacheManager.inspect(dataDir, internalDir, envFile)
        assertEquals(ShaderCacheManager.ShaderCacheState.MISSING, missing.state)
        assertFalse(missing.hasPipelineCache)
        assertFalse(missing.hasMesaCache)

        // 2) INCOMPLETE when files exist without valid prepare_status.json
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_A).writeBytes(ByteArray(4096) { 0x11 })
        File(cacheDir, ShaderCacheManager.CLAYSONG_PIPELINES_FILENAME).writeBytes(ByteArray(4096) { 0x22 })
        val mesaDir = File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME).apply { mkdirs() }
        File(mesaDir, "a1b2c3.bin").writeBytes(ByteArray(512) { 0x33 })
        val incomplete = ShaderCacheManager.inspect(dataDir, internalDir, envFile)
        assertEquals(ShaderCacheManager.ShaderCacheState.INCOMPLETE, incomplete.state)
        assertTrue(incomplete.hasPipelineCache)
        assertTrue(incomplete.hasMesaCache)

        // 3) READY once valid prepare_status.json matches live cache_key & driver_build_id
        writePrepareStatus(cacheDir, gfxBuilt = 1000, csBuilt = 234)
        val ready = ShaderCacheManager.inspect(dataDir, internalDir, envFile)
        assertEquals(ShaderCacheManager.ShaderCacheState.READY, ready.state)
        assertEquals(1234, ready.compiledCount)
        assertEquals(TEST_DRIVER_A, ready.driverName)

        // 4) DRIVER_MISMATCH on different live driver_build_id
        installLiveKey(TEST_KEY_A, TEST_DRIVER_B)
        val mismatch = ShaderCacheManager.inspect(dataDir, internalDir, envFile)
        assertEquals(ShaderCacheManager.ShaderCacheState.DRIVER_MISMATCH, mismatch.state)

        // 5) clearCache resets to MISSING
        ShaderCacheManager.clearCache(dataDir, internalDir)
        val cleared = ShaderCacheManager.inspect(dataDir, internalDir, envFile)
        assertEquals(ShaderCacheManager.ShaderCacheState.MISSING, cleared.state)
        assertEquals(0L, cleared.totalBytes)

        root.deleteRecursively()
    }

    @Test
    fun shaderCacheManager_rejectsZipSlipAndImportsValidArchive() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "shader_zip_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // 1) Zip-slip archive MUST be rejected
        val evilZip = File(root, "evil.zip")
        ZipOutputStream(FileOutputStream(evilZip)).use { zos ->
            zos.putNextEntry(ZipEntry("cache/../../pwned.txt"))
            zos.write("bad".toByteArray())
            zos.closeEntry()
        }
        val evilResult = ShaderCacheManager.importFromZip(evilZip, dataDir, internalDir, envFile)
        assertTrue("Expected zip-slip rejection, got $evilResult", evilResult is ShaderCacheManager.ImportResult.Failed)
        assertFalse(File(root, "pwned.txt").exists())

        // 2) Valid shader cache archive with prepare_status.json + programs-<key>.bin + mesa_cache -> READY
        val validZip = File(root, "shaders.zip")
        val statusBytes = JSONObject().apply {
            put("schema", 1)
            put("phase", "done")
            put("done", 100)
            put("total", 100)
            put("cache_key", TEST_KEY_A)
            put("driver_build_id", TEST_DRIVER_A)
            put("programs_count", 100)
            put("pipeline_states_count", 100)
            put("gfx_built", 80)
            put("cs_built", 20)
            put("failed_count", 0)
            put("rc", 0)
            put("error", JSONObject.NULL)
            put("updated_ms", System.currentTimeMillis())
        }.toString().toByteArray(Charsets.UTF_8)

        ZipOutputStream(FileOutputStream(validZip)).use { zos ->
            zos.putNextEntry(ZipEntry("cache/programs-$TEST_KEY_A.bin"))
            zos.write(ByteArray(4096) { 0x3C })
            zos.closeEntry()
            zos.putNextEntry(ZipEntry("cache/longshot_pipelines.bin"))
            zos.write(ByteArray(4096) { 0x4B })
            zos.closeEntry()
            zos.putNextEntry(ZipEntry("cache/prepare_status.json"))
            zos.write(statusBytes)
            zos.closeEntry()
            zos.putNextEntry(ZipEntry("mesa_cache/index"))
            zos.write(ByteArray(256) { 0x7E })
            zos.closeEntry()
        }
        val okResult = ShaderCacheManager.importFromZip(validZip, dataDir, internalDir, envFile)
        assertTrue("Expected valid import Success, got $okResult", okResult is ShaderCacheManager.ImportResult.Success)
        val success = okResult as ShaderCacheManager.ImportResult.Success
        assertEquals(4, success.extractedFiles)
        assertEquals(ShaderCacheManager.ShaderCacheState.READY, success.report.state)
        assertTrue(File(dataDir, "cache/programs-$TEST_KEY_A.bin").isFile)
        assertTrue(File(dataDir, "cache/longshot_pipelines.bin").isFile)
        assertTrue(File(internalDir, "mesa_cache/index").isFile)

        root.deleteRecursively()
    }

    @Test
    fun prepareJobService_emitsSection11RequestHonorsExitCodesAndPrunesOldProgramCaches() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "shader_job_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)
        File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(64) { 0x5A })

        // Seed an older key file to verify A5 pruning ONLY after rc == 0
        val oldProgramFile = ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_B).apply {
            writeBytes(ByteArray(2048) { 0x09 })
        }

        // 1) Exit code 2 -> CANCELLED / resumable WITHOUT wiping caches
        val mesaFile = File(File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME), "db").apply {
            parentFile?.mkdirs()
            writeBytes(ByteArray(1024) { 0x55 })
        }
        val cancelSnap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner { path ->
                val reqJson = JSONObject(File(path).readText(Charsets.UTF_8))
                assertEquals(1, reqJson.getInt("schema"))
                assertEquals("most", reqJson.getString("mode"))
                assertEquals(File(dataDir, "user").absolutePath, reqJson.getString("user_dir"))
                assertEquals(cacheDir.absolutePath, reqJson.getString("cache_dir"))
                assertEquals(File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME).absolutePath, reqJson.getString("mesa_cache_dir"))
                assertEquals(dataDir.absolutePath, reqJson.getString("chdir_dir"))
                assertEquals(File(dataDir, EngineConfigWriter.ENV_FILENAME).absolutePath, reqJson.getString("env_path"))
                assertEquals(File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).absolutePath, reqJson.getString("status_path"))
                assertEquals(File(cacheDir, ShaderCacheManager.PREPARE_PAUSE_FLAG_FILENAME).absolutePath, reqJson.getString("pause_flag_path"))
                assertEquals(File(cacheDir, ShaderCacheManager.PREPARE_CANCEL_FLAG_FILENAME).absolutePath, reqJson.getString("cancel_flag_path"))
                // The only env entry is the live thermal status file (9f67d4a); settings still come from env_path.
                val env = reqJson.getJSONObject("env")
                assertEquals(listOf("RX_VK_PREPARE_THERMAL_FILE"), env.keys().asSequence().toList())
                2
            },
        )
        assertEquals(PrepareCoordinator.State.IDLE, cancelSnap.phase)
        assertEquals(PrepareJobService.JobStatus.CANCELLED, PrepareJobService.readPersistedState(dataDir)?.status)
        assertTrue("rc=2 must not wipe mesa_cache", mesaFile.isFile)
        assertTrue("rc=2 must not prune old programs-<key>.bin", oldProgramFile.isFile)

        // 2) Fatal error (rc=1) -> FAILED(error) WITHOUT wiping caches
        val failSnap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                writePrepareStatus(cacheDir, phase = "error", rc = 1, error = "Disk full")
                1
            },
        )
        assertEquals(PrepareCoordinator.State.FAILED, failSnap.phase)
        assertEquals("Disk full", failSnap.statusMessage)
        assertEquals(PrepareJobService.JobStatus.FAILED, PrepareJobService.readPersistedState(dataDir)?.status)
        assertTrue("rc=1 must not wipe mesa_cache", mesaFile.isFile)
        assertTrue("rc=1 must not prune old programs-<key>.bin", oldProgramFile.isFile)

        // 3) Success (rc=0) producing valid Section 11.3 prepare_status.json + programs-<key>.bin + mesa_cache
        //    -> verified READY, transitions to COMPLETED, and prunes old programs-<old>.bin
        val okSnap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                populateValidCacheArtifacts(cacheDir, internalDir, TEST_KEY_A, TEST_DRIVER_A, gfxBuilt = 350, csBuilt = 70)
                0
            },
        )
        assertEquals(PrepareCoordinator.State.COMPLETE, okSnap.phase)
        assertEquals(100, okSnap.percentComplete)
        assertEquals(PrepareJobService.JobStatus.COMPLETED, PrepareJobService.readPersistedState(dataDir)?.status)
        assertEquals(ShaderCacheManager.ShaderCacheState.READY, ShaderCacheManager.inspect(dataDir, internalDir).state)
        assertTrue("Current programs-<key>.bin must be preserved", ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_A).isFile)
        assertFalse("A verified prepare removes the seed (the engine needs it no more)", ShaderCacheManager.hasShaderSeed(dataDir))
        assertFalse("Old programs-<old_key>.bin must be pruned after rc=0", oldProgramFile.exists())

        // 4) Short-circuit when already READY: shaderRunner is NOT invoked again
        var invokedWhenReady = false
        val shortCircuitSnap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                invokedWhenReady = true
                0
            },
        )
        assertFalse("Should short-circuit when already READY", invokedWhenReady)
        assertEquals(PrepareCoordinator.State.COMPLETE, shortCircuitSnap.phase)

        // 5) Thermal CRITICAL pauses when not ready (the verified prepare above removed the seed: a fresh one, as Setup rebuilds it)
        ShaderCacheManager.clearCache(dataDir, internalDir)
        File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(64) { 0x5A })
        val thermalSnap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner { 0 },
            thermalStatusProvider = { PowerManager.THERMAL_STATUS_CRITICAL },
        )
        assertEquals(PrepareCoordinator.State.PAUSED_THERMAL, thermalSnap.phase)

        root.deleteRecursively()
    }

    @Test
    fun prepareJobService_seamlessPackBuildRunsShaderPrecompileAutomatically() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "seamless_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)
        var shaderRunnerCalled = false

        val result = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = SamplePrepareBuilder(stepCount = 3),
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner { path ->
                shaderRunnerCalled = true
                val json = JSONObject(File(path).readText(Charsets.UTF_8))
                val cDir = File(json.getString("cache_dir")).apply { mkdirs() }
                populateValidCacheArtifacts(cDir, internalDir, TEST_KEY_A, TEST_DRIVER_A, gfxBuilt = 80, csBuilt = 20)
                0
            },
        )
        assertTrue(result is PrepareBuilderBackend.BuildResult.Completed)
        assertTrue("Shader pre-compile should run automatically after pack build", shaderRunnerCalled)
        assertEquals(PrepareCoordinator.State.COMPLETE, PrepareJobService.state.value.phase)
        assertEquals(ShaderCacheManager.ShaderCacheState.READY, ShaderCacheManager.inspect(dataDir, internalDir).state)

        root.deleteRecursively()
    }

    @Test
    fun prepareJobService_actionStartShadersIntentRunsForegroundService() {
        val prevRunner = PrepareJobService.activeShaderRunner
        try {
            PrepareJobService.activeShaderRunner = PrepareJobService.ShaderPrecompileRunner { 0 }
            val controller = Robolectric.buildService(PrepareJobService::class.java).create()
            val intent = Intent(PrepareJobService.ACTION_START_SHADERS).apply {
                putExtra(PrepareJobService.EXTRA_DRIVER_NAME, ShaderCacheManager.DEFAULT_BUNDLED_DRIVER)
            }
            controller.startCommand(0, 1)
            controller.get().onStartCommand(intent, 0, 2)
            assertEquals(PrepareJobService.ACTION_START_SHADERS, intent.action)
            controller.destroy()
        } finally {
            PrepareJobService.activeShaderRunner = prevRunner
        }
    }

    @Test
    fun shaderCacheManager_recommendedPrepareWorkersAndSpotlessFp32Parity() {
        val gb12 = 12L * 1024L * 1024L * 1024L
        val gb16 = 16L * 1024L * 1024L * 1024L
        // (tiers: the engine's memory floor bounds the prepare, so workers follow the phone's RAM class)
        val gb8 = 8L * 1024L * 1024L * 1024L
        val gb11 = 11L * 1024L * 1024L * 1024L   // (a 12 GB phone as Android reports it)
        assertEquals(2, ShaderCacheManager.recommendedPrepareWorkers(0L))
        assertEquals(4, ShaderCacheManager.recommendedPrepareWorkers(gb8))
        assertEquals(6, ShaderCacheManager.recommendedPrepareWorkers(gb11))
        assertEquals(6, ShaderCacheManager.recommendedPrepareWorkers(gb12))
        assertEquals(6, ShaderCacheManager.recommendedPrepareWorkers(gb16))

        val preset = PresetCatalog.presetFor(
            deviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
            tier = PresetCatalog.PresetTier.SWEET_SPOT,
            refreshHz = 120,
        )
        val parsedEnv = EngineConfigWriter.parseEnvTxt(EngineConfigWriter.serialize(preset))
        for ((k, v) in ShaderCacheManager.SPOTLESS_FP32_ENV) {
            if (k == "RX_VK_PRECOMPILE") {
                assertEquals("Gameplay env.txt must set RX_VK_PRECOMPILE=0", "0", parsedEnv[k])
            } else {
                assertEquals("EngineConfigWriter parity mismatch for $k", v, parsedEnv[k])
            }
        }
        assertEquals("0", parsedEnv["RX_VK_NO_STATE_LIST"])   // (play records the pipeline states it uses: the phone list)
        assertEquals("4G", parsedEnv["MESA_SHADER_CACHE_MAX_SIZE"])
    }

    @Test
    fun shaderCacheManager_preparedMarkerAndReclaimSeedSafety() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "shader_seed_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        val seedFile = File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME)
        seedFile.writeBytes(ByteArray(4096) { 0x42 })
        val shippedFile = File(dataDir, ShaderCacheManager.SHIPPED_PIPELINE_STATES_FILENAME)
        shippedFile.writeBytes(ByteArray(1024) { 0x24 })

        val beforeReport = ShaderCacheManager.inspect(dataDir, internalDir)
        assertEquals(ShaderCacheManager.ShaderCacheState.MISSING, beforeReport.state)
        assertFalse(beforeReport.hasPreparedMarker)
        assertTrue(beforeReport.hasShaderSeed)
        assertEquals(4096L, beforeReport.seedBytes)
        assertTrue(beforeReport.hasShippedPipelineStates)
        assertEquals(0L, ShaderCacheManager.reclaimShaderSeedIfPrepared(dataDir))
        assertTrue("Seed file must not be deleted before prepared", seedFile.isFile)

        // Writing claysong_prepared.bin alone must NEVER shortcut READY
        File(dataDir, ShaderCacheManager.PREPARED_MARKER_FILENAME).writeBytes(byteArrayOf(0x01, 0x02))
        val markerOnlyReport = ShaderCacheManager.inspect(dataDir, internalDir)
        assertTrue(markerOnlyReport.hasPreparedMarker)
        assertFalse("prepared.bin marker alone must not shortcut READY", markerOnlyReport.state == ShaderCacheManager.ShaderCacheState.READY)

        val reclaimed = ShaderCacheManager.reclaimShaderSeedIfPrepared(dataDir)
        assertEquals(4096L, reclaimed)
        assertFalse(seedFile.exists())
        assertEquals(0L, ShaderCacheManager.reclaimShaderSeedIfPrepared(dataDir))

        root.deleteRecursively()
    }

    @Test
    fun shaderCacheManager_autoMigratesLegacyCacheFilenamesWithZeroDataLoss() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "legacy_migrate_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        val programsPayload = ByteArray(8192) { (it % 251).toByte() }
        val pipelinesPayload = ByteArray(80_000) { ((it * 7) % 251).toByte() }
        val pipeNotesPayload = ByteArray(4096) { ((it * 13) % 251).toByte() }
        val preparedPayload = byteArrayOf(0x43, 0x53, 0x01, 0x02)

        File(cacheDir, "longshot_programs.bin").writeBytes(programsPayload)
        File(cacheDir, "longshot_vk_pipelines.bin").writeBytes(pipelinesPayload)
        File(cacheDir, "longshot_pipelines.bin").writeBytes(pipeNotesPayload)
        File(cacheDir, "longshot_prepared.bin").writeBytes(preparedPayload)

        val report = ShaderCacheManager.inspect(dataDir, internalDir)
        assertEquals(ShaderCacheManager.ShaderCacheState.INCOMPLETE, report.state)
        assertTrue(report.hasPreparedMarker)
        assertTrue(report.hasPipelineCache)

        val newPrograms = File(cacheDir, ShaderCacheManager.PROGRAMS_CACHE_FILENAME)
        val newPipelines = File(cacheDir, ShaderCacheManager.PIPELINE_CACHE_FILENAME)
        val newPrepared = File(cacheDir, ShaderCacheManager.PREPARED_MARKER_FILENAME)
        val preservedPipeNotes = File(cacheDir, ShaderCacheManager.CLAYSONG_PIPELINES_FILENAME)
        assertTrue(newPrograms.isFile)
        assertTrue(newPipelines.isFile)
        assertTrue(newPrepared.isFile)
        assertTrue("longshot_pipelines.bin must NOT be renamed", preservedPipeNotes.isFile)
        assertTrue(programsPayload.contentEquals(newPrograms.readBytes()))
        assertTrue(pipelinesPayload.contentEquals(newPipelines.readBytes()))
        assertTrue(pipeNotesPayload.contentEquals(preservedPipeNotes.readBytes()))
        assertTrue(preparedPayload.contentEquals(newPrepared.readBytes()))
        assertEquals(0, ShaderCacheManager.migrateLegacyCacheFilenames(dataDir))

        root.deleteRecursively()
    }

    @Test
    fun a5PerArtifactInvalidation_wipesMesaOnlyOnDriverChangeAndPrunesOldProgramsOnly() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "a5_invalidation_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }

        val mesaFile = File(File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME), "db").apply {
            parentFile?.mkdirs()
            writeBytes(ByteArray(1024) { 0x11 })
        }
        val currentPrograms = ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_A).apply { writeBytes(ByteArray(2048) { 0x22 }) }
        val oldPrograms = ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_B).apply { writeBytes(ByteArray(2048) { 0x23 }) }
        val statesFile = File(cacheDir, ShaderCacheManager.PIPELINE_STATES_FILENAME).apply { writeBytes(ByteArray(256) { 0x33 }) }
        val longshotNotes = File(cacheDir, ShaderCacheManager.CLAYSONG_PIPELINES_FILENAME).apply { writeBytes(ByteArray(256) { 0x34 }) }
        val claysongNotes = File(cacheDir, ShaderCacheManager.LEGACY_PIPELINE_CACHE_FILENAME).apply { writeBytes(ByteArray(256) { 0x35 }) }
        val builtMarker = File(cacheDir, "longshot_pipelines.bin.built").apply { writeBytes(byteArrayOf(1)) }

        // 1) driverChanged = false: preserves mesa_cache, programs, and pipeline inputs; cleans transient markers
        ShaderCacheManager.cleanStalePrepareArtifacts(dataDir, internalDir, driverChanged = false, cacheDir = cacheDir)
        assertTrue("mesa_cache must be preserved when driverChanged=false", mesaFile.isFile)
        assertTrue(currentPrograms.isFile)
        assertTrue(oldPrograms.isFile)
        assertTrue(statesFile.isFile)
        assertTrue(longshotNotes.isFile)
        assertTrue(claysongNotes.isFile)
        assertFalse("Transient .built marker must be wiped", builtMarker.exists())

        // 2) driverChanged = true: wipes mesa_cache ONLY, preserves programs & pipeline inputs
        ShaderCacheManager.cleanStalePrepareArtifacts(dataDir, internalDir, driverChanged = true, cacheDir = cacheDir)
        assertFalse("mesa_cache must be wiped when driverChanged=true", mesaFile.exists())
        assertTrue(currentPrograms.isFile)
        assertTrue(oldPrograms.isFile)
        assertTrue(statesFile.isFile)
        assertTrue(longshotNotes.isFile)
        assertTrue(claysongNotes.isFile)

        // 3) pruneOldProgramCaches(keepKey) deletes ONLY old programs-<old>.bin and preserves programs-<current>.bin
        val pruned = ShaderCacheManager.pruneOldProgramCaches(cacheDir, TEST_KEY_A)
        assertEquals(1, pruned)
        assertTrue("Current programs-<key>.bin must be preserved", currentPrograms.isFile)
        assertFalse("Old programs-<old>.bin must be deleted", oldPrograms.exists())
        assertTrue(statesFile.isFile)
        assertTrue(longshotNotes.isFile)
        assertTrue(claysongNotes.isFile)

        root.deleteRecursively()
    }

    @Test
    fun prepareJobService_persistedStateRoundTripInterruptedRecoveryAndThermalAutoResume() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "job_state_ipc_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }

        val running = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.SHADERS,
            phase = PrepareCoordinator.State.PRECOMPILING.name,
            percent = 57,
            detail = "Compiling graphics shaders",
            gfxBuilt = 1234,
            csBuilt = 89,
            failedCount = 0,
            updatedAtMs = System.currentTimeMillis(),
            pid = 999999,
        )
        PrepareJobService.writePersistedState(dataDir, running)
        val loaded = PrepareJobService.readPersistedState(dataDir)
        assertNotNull(loaded)
        assertEquals(running, loaded)

        val stillRunning = PrepareJobService.restoreIfInterrupted(ctx, dataDir, isPidAliveOverride = { true })
        assertEquals(PrepareJobService.JobStatus.RUNNING, stillRunning?.status)

        val interrupted = PrepareJobService.restoreIfInterrupted(ctx, dataDir, isPidAliveOverride = { false })
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, interrupted?.status)
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, PrepareJobService.readPersistedState(dataDir)?.status)

        // Thermal CRITICAL sets <cache_dir>/prepare.pause; cooling to SEVERE hysteresis-resumes and deletes it
        PrepareJobService.handleThermalStatusChange(PowerManager.THERMAL_STATUS_CRITICAL, dataDir, maxCores = 8)
        assertEquals(PrepareCoordinator.State.PAUSED_THERMAL, PrepareJobService.state.value.phase)
        assertTrue("Thermal CRITICAL must set pause flag", PrepareJobService.isPauseFlagSet(dataDir))
        assertTrue(File(File(dataDir, ShaderCacheManager.CACHE_DIRNAME), ShaderCacheManager.PREPARE_PAUSE_FLAG_FILENAME).isFile)

        PrepareJobService.handleThermalStatusChange(PowerManager.THERMAL_STATUS_SEVERE, dataDir, maxCores = 8)
        assertFalse("Cooling to SEVERE must clear pause flag (hysteresis resume)", PrepareJobService.isPauseFlagSet(dataDir))
        assertEquals(PrepareJobService.ThermalPolicyAction.THROTTLE_TWO_WORKERS, PrepareJobService.state.value.thermalAction)
        assertEquals(2, PrepareJobService.state.value.activeJobs)

        root.deleteRecursively()
    }

    @Test
    fun prepareJobService_thermalPolicyTiersHysteresisResumeAndStallWatchdog() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "thermal_policy_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }

        assertEquals(
            PrepareJobService.ThermalPolicyAction.FULL_SPEED,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_NONE)
        )
        assertEquals(
            PrepareJobService.ThermalPolicyAction.FULL_SPEED,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_LIGHT)
        )
        assertEquals(
            PrepareJobService.ThermalPolicyAction.THROTTLE_HALF_CORES,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_MODERATE)
        )
        assertEquals(4, PrepareJobService.recommendedJobCount(8, PrepareJobService.ThermalPolicyAction.THROTTLE_HALF_CORES, false))
        assertEquals(
            PrepareJobService.ThermalPolicyAction.THROTTLE_TWO_WORKERS,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_SEVERE)
        )
        assertEquals(2, PrepareJobService.recommendedJobCount(8, PrepareJobService.ThermalPolicyAction.THROTTLE_TWO_WORKERS, false))
        assertEquals(
            PrepareJobService.ThermalPolicyAction.PAUSE_FOR_HEAT,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_CRITICAL)
        )

        val critSnap = PrepareJobService.handleThermalStatusChange(PowerManager.THERMAL_STATUS_CRITICAL, dataDir, maxCores = 8)
        assertEquals(PrepareCoordinator.State.PAUSED_THERMAL, critSnap.phase)
        assertEquals(0, critSnap.activeJobs)
        assertTrue(PrepareJobService.isPauseFlagSet(dataDir))

        var resumeCallbackInvoked = false
        val resumedSnap = PrepareJobService.handleThermalStatusChange(
            status = PowerManager.THERMAL_STATUS_SEVERE,
            dataDir = dataDir,
            maxCores = 8,
            onResumed = { resumeCallbackInvoked = true },
        )
        assertTrue(resumeCallbackInvoked)
        assertFalse(PrepareJobService.isPauseFlagSet(dataDir))
        assertEquals(2, resumedSnap.activeJobs)

        // Stall watchdog paused during thermal/user pause
        val t0 = 1_700_000_000_000L
        val watchdog = PrepareJobService.StallWatchdog(
            timeoutMs = PrepareJobService.NO_PROGRESS_TIMEOUT_MS,
            initialNowMs = t0,
        )
        val afterLongPause = t0 + (PrepareJobService.NO_PROGRESS_TIMEOUT_MS * 2L)
        assertFalse(watchdog.evaluate(afterLongPause, isPaused = true))
        assertEquals(afterLongPause, watchdog.lastProgressWallMs)

        val resumeWall = afterLongPause + 1_000L
        watchdog.onResume(resumeWall)
        assertFalse(watchdog.evaluate(resumeWall + 30_000L, isPaused = false))
        assertTrue(watchdog.evaluate(resumeWall + PrepareJobService.NO_PROGRESS_TIMEOUT_MS, isPaused = false))

        root.deleteRecursively()
    }

    @Test
    fun shaderPrepareLogParser_parsesNonLinearPhasesAndSignals() {
        var state = ShaderPrepareProgress()
        assertNull(ShaderPrepareLogParser.parseLine("info: unrelated engine message", state))
        state = ShaderPrepareLogParser.parseLine("@@stage shaders Preparing shader programs", state)!!
        assertEquals(ShaderPreparePhase.COMPUTE_VARIANTS, state.phase)
        state = ShaderPrepareLogParser.parseLine("@@progress 0.050", state)!!
        assertEquals(5, state.percentComplete)
        state = ShaderPrepareLogParser.parseLine("@@stage pipelines Linking pipelines", state)!!
        assertEquals(ShaderPreparePhase.PIPELINE_PRECOMPILE, state.phase)
        state = ShaderPrepareLogParser.parseLine("@@done pipelines", state)!!
        assertEquals(ShaderPreparePhase.COMPLETE, state.phase)
        assertEquals(100, state.percentComplete)
        assertTrue(state.isDone)
    }

    @Test
    fun generatedEngineConfigSpec_singleSourceParityForbiddenKnobsAndCacheKeyFallback() {
        assertEquals(
            GeneratedEngineConfigSpec.TRANSLATOR_STAMP_PREFIX_ENV,
            EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV,
        )
        assertEquals(
            GeneratedEngineConfigSpec.MESA_ENV["MESA_SHADER_CACHE_MAX_SIZE"],
            ShaderCacheManager.SPEC_MESA_SHADER_CACHE_MAX_SIZE,
        )
        assertEquals(
            GeneratedEngineConfigSpec.PINNED_DRIVER_SHA256,
            ShaderCacheManager.PINNED_DRIVER_SHA256,
        )

        val preset = PresetCatalog.presetFor(
            deviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
            tier = PresetCatalog.PresetTier.SWEET_SPOT,
            refreshHz = 120,
        )
        val parsed = EngineConfigWriter.parseEnvTxt(EngineConfigWriter.serialize(preset))
        for (forbidden in GeneratedEngineConfigSpec.FORBIDDEN_KNOBS) {
            assertNull("Forbidden knob $forbidden must never be emitted", parsed[forbidden])
        }
        assertEquals("1", parsed["MESA_DISK_CACHE_MULTI_FILE"])
        assertEquals("0", parsed["MESA_DISK_CACHE_SINGLE_FILE"])
        assertEquals("4G", parsed["MESA_SHADER_CACHE_MAX_SIZE"])
        assertEquals("false", parsed["MESA_SHADER_CACHE_DISABLE"])
        assertEquals("0", parsed["RX_VK_W153_RT_UBWC_FIX"])

        // Section 11.1 JNI hook degrades cleanly to null when native library is not loaded
        assertNull(EngineApiBridge.queryCacheKey("/nonexistent/env.txt"))
    }

    @Test
    fun prepareStatus_parsesFd1fae6FieldsAndAllFivePhases() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "fd1fae6_status_${System.nanoTime()}").apply { mkdirs() }
        val cacheDir = File(root, "cache").apply { mkdirs() }

        val cases = listOf(
            Triple("scanning", "shaders", Pair(1, 5)),
            Triple("translating", "programs", Pair(2, 5)),
            Triple("predicting", "states", Pair(3, 5)),
            Triple("precompiling", "pipelines", Pair(4, 5)),
            Triple("finalizing", "items", Pair(5, 5)),
        )
        for ((phase, unit, step) in cases) {
            val statusFile = File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
            statusFile.writeText(
                JSONObject().apply {
                    put("schema", 1)
                    put("phase", phase)
                    put("done", 812)
                    put("total", 4333)
                    put("step_idx", step.first)
                    put("step_total", step.second)
                    put("unit", unit)
                    put("cache_key", TEST_KEY_A)
                    put("driver_build_id", TEST_DRIVER_A)
                    put("programs_count", 4333)
                    put("pipeline_states_count", 7976)
                    put("gfx_built", 120)
                    put("cs_built", 40)
                    put("failed_count", 0)
                    put("rc", 0)
                    put("error", JSONObject.NULL)
                    put("updated_ms", 123456789L)
                }.toString(2),
                Charsets.UTF_8,
            )
            val snap = ShaderCacheManager.readPrepareStatus(cacheDir)
            assertNotNull("Expected snapshot for phase $phase", snap)
            assertEquals(phase, snap!!.phase)
            assertEquals(step.first, snap.stepIdx)
            assertEquals(step.second, snap.stepTotal)
            assertEquals(unit, snap.unit)
            assertEquals(812, snap.done)
            assertEquals(4333, snap.total)
        }

        // PersistedJobState round-trip for new fd1fae6 fields
        val persisted = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.SHADERS,
            phase = PrepareCoordinator.State.PRECOMPILING.name,
            percent = 26,
            detail = "Building pipelines 2,100 / 7,976 (26%), ~6 min left",
            stepIdx = 4,
            stepTotal = 5,
            done = 2100,
            total = 7976,
            unit = "pipelines",
            etaSeconds = 360L,
            phaseName = "precompiling",
        )
        val roundTripped = PrepareJobService.PersistedJobState.fromJson(persisted.toJson())
        assertEquals(4, roundTripped.stepIdx)
        assertEquals(5, roundTripped.stepTotal)
        assertEquals(2100, roundTripped.done)
        assertEquals(7976, roundTripped.total)
        assertEquals("pipelines", roundTripped.unit)
        assertEquals(360L, roundTripped.etaSeconds)
        assertEquals("precompiling", roundTripped.phaseName)

        root.deleteRecursively()
    }

    @Test
    fun prepareEtaEstimator_slidingWindowMinSamplesAndRateLimitedRedraw() {
        val eta = PrepareEtaEstimator()
        val t0 = 1_000_000L

        // total <= 0 always returns null
        assertNull(eta.update("scanning", 100L, 0L, t0))

        // Fewer than 3 samples / < 60s elapsed -> null
        assertNull(eta.update("translating", 0L, 1000L, t0))
        assertNull(eta.update("translating", 100L, 1000L, t0 + 30_000L))
        // Still < 60s elapsed even with 3 samples -> null
        assertNull(eta.update("translating", 150L, 1000L, t0 + 50_000L))

        // At 60s elapsed with >= 3 samples: moved 200 in 60s -> 800 left -> 240s (240_000 ms)
        val firstEtaMs = eta.update("translating", 200L, 1000L, t0 + 60_000L)
        assertNotNull(firstEtaMs)
        assertEquals(240_000L, firstEtaMs!!)

        // Redraw rate-limited (< 15s since shownAt): returns cached 240_000 ms even though rate changed
        val throttledEtaMs = eta.update("translating", 400L, 1000L, t0 + 70_000L)
        assertEquals(240_000L, throttledEtaMs)

        // After >= 15s (at t0 + 75s): redraws with updated rate (moved 500 in 75s -> 500 left -> 75s)
        val updatedEtaMs = eta.update("translating", 500L, 1000L, t0 + 75_000L)
        assertEquals(75_000L, updatedEtaMs)

        // Changing step resets ETA back to null
        assertNull(eta.update("precompiling", 10L, 500L, t0 + 80_000L))
    }

    @Test
    fun prepareProgressFormatting_handlesUpfrontCounterDeterminateEtaAndHomeLine() {
        val ctx = RuntimeEnvironment.getApplication()

        // 1) done == 0 && total == 0 -> upfront expectation message
        val upfront = PrepareJobService.formatShaderProgressLine(
            context = ctx,
            phaseName = "scanning",
            done = 0,
            total = 0,
        )
        assertEquals(ctx.getString(R.string.prepare_upfront_expectation), upfront)
        assertTrue(upfront.contains("about 2 to 3 hours"))

        // 2) total == 0 && done > 0 -> running counter ("Checking game files · 1,234 found")
        val scanningCounter = PrepareJobService.formatShaderProgressLine(
            context = ctx,
            phaseName = "scanning",
            done = 1234,
            total = 0,
            unit = "shaders",
        )
        assertTrue("Expected scanning counter, got: $scanningCounter", scanningCounter.contains(ctx.getString(R.string.prepare_phase_scanning)))
        assertTrue("Expected 1,234 in $scanningCounter", scanningCounter.contains("1,234"))
        assertTrue("Expected 'found' in $scanningCounter", scanningCounter.contains("found"))

        val predictingCounter = PrepareJobService.formatShaderProgressLine(
            context = ctx,
            phaseName = "predicting",
            done = 412,
            total = 0,
            unit = "pipelines",
        )
        assertTrue("Expected predicting counter, got: $predictingCounter", predictingCounter.contains(ctx.getString(R.string.prepare_phase_predicting)))
        assertTrue("Expected 412 in $predictingCounter", predictingCounter.contains("412"))

        // 3) total > 0 without ETA -> determinate ("Preparing graphics · 812 of 4,333 (18%)")
        val translatingNoEta = PrepareJobService.formatShaderProgressLine(
            context = ctx,
            phaseName = "translating",
            done = 812,
            total = 4333,
            unit = "programs",
            etaSeconds = -1L,
        )
        assertTrue(translatingNoEta.contains(ctx.getString(R.string.prepare_phase_translating)))
        assertTrue(translatingNoEta.contains("812 of 4,333"))
        assertTrue(translatingNoEta.contains("(18%)"))
        assertFalse(translatingNoEta.contains("left"))

        // 4) total > 0 with ETA -> includes "about 6 min left"
        val translatingWithEta = PrepareJobService.formatShaderProgressLine(
            context = ctx,
            phaseName = "translating",
            done = 812,
            total = 4333,
            unit = "programs",
            etaSeconds = 360L,
        )
        assertTrue(translatingWithEta.contains(ctx.getString(R.string.prepare_phase_translating)))
        assertTrue(translatingWithEta.contains("812 of 4,333"))
        assertTrue(translatingWithEta.contains("about 6 min left"))

        // 5) Home tab preparing line -> "Optimizing for your phone · 2,100 of 7,976"
        val homeLine = PrepareJobService.formatHomePreparingLine(
            ctx,
            PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                phaseName = "precompiling",
                done = 2100,
                total = 7976,
                unit = "pipelines",
                etaSeconds = -1L,
            ),
        )
        assertEquals(
            ctx.getString(R.string.prepare_progress_home_counted, ctx.getString(R.string.prepare_phase_precompiling), "2,100", "7,976"),
            homeLine,
        )
    }

    @Test
    fun reconcileLivenessAndState_doneButCutShortBecomesInterruptedNotCompleted() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "cut_short_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        writePrepareStatus(cacheDir, cutShort = 2)
        PrepareJobService.writePersistedState(
            dataDir,
            PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                phase = PrepareCoordinator.State.PRECOMPILING.name,
                done = 50,
                total = 100,
                pid = 12367,
            ),
        )
        val reconciled = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            nowMs = System.currentTimeMillis(),
            isPidAliveOverride = { false },
        )
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, reconciled?.status)
        assertEquals(2, reconciled?.cutShort)
        assertEquals(ctx.getString(R.string.preplay_status_cut_short), reconciled?.detail)
        assertEquals(2, PrepareJobService.readPersistedState(dataDir)?.cutShort)
        assertEquals(GameStatus.PAUSED, HomeTabBuilder.resolveStatus(hasGameLibrary = true, prePlayReady = false, jobState = reconciled))
        root.deleteRecursively()
    }

    @Test
    fun reconcileLivenessAndState_rule2DeadPidBecomesFailedOrInterruptedImmediately() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "rule2_dead_pid_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val nowMs = 1_750_000_000_000L

        // Case A: Dead PID with 0 progress (exact test phone pid 12366 stuck-spinner bug) -> FAILED with preplay_err_process_died
        val stuckAtZero = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.SHADERS,
            phase = PrepareCoordinator.State.PRECOMPILING.name,
            percent = 0,
            done = 0,
            total = 0,
            updatedAtMs = nowMs,
            lastProgressUpdatedMs = nowMs,
            pid = 12366,
            phaseName = "scanning",
        )
        PrepareJobService.writePersistedState(dataDir, stuckAtZero)
        val reconciledZero = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            nowMs = nowMs + 2_000L,
            isPidAliveOverride = { false },
        )
        assertNotNull(reconciledZero)
        assertEquals(PrepareJobService.JobStatus.FAILED, reconciledZero!!.status)
        assertEquals(ctx.getString(R.string.preplay_err_process_died), reconciledZero.errorMessage)
        assertTrue(reconciledZero.technicalDetail.contains("12366"))
        assertEquals(PrepareJobService.JobStatus.FAILED, PrepareJobService.readPersistedState(dataDir)?.status)

        // Case B: Dead PID with partial progress (done > 0) -> INTERRUPTED (resumable)
        val partialProgress = stuckAtZero.copy(done = 250, total = 1000, percent = 25)
        PrepareJobService.writePersistedState(dataDir, partialProgress)
        val reconciledPartial = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            nowMs = nowMs + 4_000L,
            isPidAliveOverride = { false },
        )
        assertNotNull(reconciledPartial)
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, reconciledPartial!!.status)
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, PrepareJobService.readPersistedState(dataDir)?.status)

        root.deleteRecursively()
    }

    @Test
    fun reconcileLivenessAndState_rule3TenMinuteWatchdogTransitionsRunningToInterruptedAndIgnoresThermalPause() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "rule3_watchdog_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val t0 = 1_750_000_000_000L

        // RUNNING with alive PID and no progress for 10 minutes -> INTERRUPTED + kills hung PID
        val running = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.SHADERS,
            phase = PrepareCoordinator.State.PRECOMPILING.name,
            percent = 12,
            done = 120,
            total = 1000,
            updatedAtMs = t0,
            lastProgressUpdatedMs = t0,
            pid = 42424,
            phaseName = "translating",
        )
        PrepareJobService.writePersistedState(dataDir, running)
        var killedPid = -1
        val tripped = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            nowMs = t0 + PrepareJobService.NO_PROGRESS_TIMEOUT_MS,
            isPidAliveOverride = { true },
            killPidOverride = { pid -> killedPid = pid },
        )
        assertNotNull(tripped)
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, tripped!!.status)
        assertEquals(42424, killedPid)
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, PrepareJobService.readPersistedState(dataDir)?.status)

        // PAUSED_THERMAL with alive PID after 30 minutes MUST NOT trip the watchdog
        val thermalPaused = running.copy(
            status = PrepareJobService.JobStatus.PAUSED_THERMAL,
            phase = PrepareCoordinator.State.PAUSED_THERMAL.name,
        )
        PrepareJobService.writePersistedState(dataDir, thermalPaused)
        var killedDuringThermal = false
        val stillThermal = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            nowMs = t0 + 30L * 60L * 1000L,
            isPidAliveOverride = { true },
            killPidOverride = { killedDuringThermal = true },
        )
        assertNotNull(stillThermal)
        assertEquals(PrepareJobService.JobStatus.PAUSED_THERMAL, stillThermal!!.status)
        assertFalse("Thermal pause must be immune from no-progress watchdog", killedDuringThermal)

        root.deleteRecursively()
    }

    @Test
    fun reconcileAndSync_rule4ZeroProgramsZeroPipelinesIsAlwaysFailedNeverReady() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "rule4_zero_prep_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }

        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"$TEST_KEY_A","driver_build_id":"$TEST_DRIVER_A","engine_build_id":"b38567a9"}"""
        }

        // Write prepare_status.json with phase="done", rc=0, but 0 programs & 0 pipelines
        File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(
            JSONObject().apply {
                put("schema", 1)
                put("phase", "done")
                put("done", 0)
                put("total", 0)
                put("cache_key", TEST_KEY_A)
                put("driver_build_id", TEST_DRIVER_A)
                put("programs_count", 0)
                put("pipeline_states_count", 0)
                put("gfx_built", 0)
                put("cs_built", 0)
                put("failed_count", 0)
                put("rc", 0)
                put("error", JSONObject.NULL)
                put("updated_ms", System.currentTimeMillis())
            }.toString(),
            Charsets.UTF_8,
        )

        // 1) checkPrePlayReady must be FALSE
        val check = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse("0 programs / 0 pipelines must never be READY", check.ready)

        // 2) reconcileLivenessAndState with dead PID must transition to FAILED (never COMPLETED)
        PrepareJobService.writePersistedState(
            dataDir,
            PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                pid = 77777,
                updatedAtMs = System.currentTimeMillis(),
            ),
        )
        val reconciled = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            internalFilesDir = internalDir,
            envFile = envFile,
            isPidAliveOverride = { false },
        )
        assertNotNull(reconciled)
        assertEquals(PrepareJobService.JobStatus.FAILED, reconciled!!.status)
        assertTrue(reconciled.technicalDetail.contains("0 programs"))

        // 3) runShaderPrecompileSync exiting rc=0 with 0 programs / 0 pipelines must transition to FAILED
        File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(64) { 0x5A })
        val syncSnap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner { 0 },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
        )
        assertEquals(PrepareCoordinator.State.FAILED, syncSnap.phase)
        assertEquals(PrepareJobService.JobStatus.FAILED, PrepareJobService.readPersistedState(dataDir)?.status)

        root.deleteRecursively()
    }

    @Test
    fun prepareNotificationIntent_targetsMainLauncherActivityNotSeparatePrepareActivity() {
        val ctx = RuntimeEnvironment.getApplication()
        val intent = PrepareJobService.buildOpenHomeIntent(ctx)
        assertEquals(
            io.github.claysong.android.ui.MainLauncherActivity::class.java.name,
            intent.component?.className,
        )
        assertTrue(intent.flags and android.content.Intent.FLAG_ACTIVITY_SINGLE_TOP != 0)
        assertTrue(intent.flags and android.content.Intent.FLAG_ACTIVITY_CLEAR_TOP != 0)
        val pendingIntent = PrepareJobService.createOpenHomePendingIntent(ctx)
        assertNotNull(pendingIntent)
    }

    @Test
    fun missingShaderSeed_routesToNeedsRebuildWhileReadyWithoutSeedStaysReady() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "seed_rebuild_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // 1) No seed (or 0-byte seed) -> hasShaderSeed == false, missingShaderSeed == true -> NEEDS_REBUILD
        assertFalse(ShaderCacheManager.hasShaderSeed(dataDir))
        val emptySeed = File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME).apply { writeBytes(ByteArray(0)) }
        assertFalse("0-byte seed must not count as present", ShaderCacheManager.hasShaderSeed(dataDir))
        emptySeed.delete()

        // Simulate prior unseeded prepare that ended with 0 graphics pipelines
        writePrepareStatus(cacheDir, programsCount = 0, gfxBuilt = 0, csBuilt = 0, rc = 0)
        val unseededCheck = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(unseededCheck.ready)
        assertTrue("Unseeded !ready check must set missingShaderSeed=true", unseededCheck.missingShaderSeed)
        assertFalse(
            "User-visible reason must not contain removed 'missing shader seed or pipeline list' wording",
            unseededCheck.reason.contains("missing shader seed or pipeline list"),
        )
        val priorFailedJob = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.FAILED,
            errorMessage = ctx.getString(R.string.home_note_failed),
        )
        assertEquals(
            GameStatus.NEEDS_REBUILD,
            HomeTabBuilder.resolveStatus(
                hasGameLibrary = true,
                prePlayReady = unseededCheck.ready,
                missingShaderSeed = unseededCheck.missingShaderSeed,
                jobState = priorFailedJob,
            ),
        )

        // 2) Legacy longshot_shaders.bin in dataDir/data counts as seed ONLY when dataDir/data/image.bin exists
        val nestedDir = File(dataDir, ShaderCacheManager.DATA_SUBDIRNAME).apply { mkdirs() }
        val nestedLegacySeed = File(nestedDir, ShaderCacheManager.LEGACY_SHADER_SEED_FILENAME).apply {
            writeBytes(ByteArray(64) { 0x5A })
        }
        assertFalse(
            "data/longshot_shaders.bin must be ignored when data/image.bin is absent",
            ShaderCacheManager.hasShaderSeed(dataDir),
        )
        val nestedImage = File(nestedDir, ShaderCacheManager.GAME_IMAGE_FILENAME).apply {
            writeBytes(byteArrayOf(0x43, 0x53, 0x01, 0x00))
        }
        assertTrue(ShaderCacheManager.hasShaderSeed(dataDir))
        val seededCheck = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(seededCheck.ready)
        assertFalse("Seeded !ready check must keep missingShaderSeed=false", seededCheck.missingShaderSeed)
        assertEquals(
            GameStatus.FAILED,
            HomeTabBuilder.resolveStatus(
                hasGameLibrary = true,
                prePlayReady = seededCheck.ready,
                missingShaderSeed = seededCheck.missingShaderSeed,
                jobState = priorFailedJob,
            ),
        )

        // 3) Already READY cache stays READY even after shader seed is reclaimed/deleted
        populateValidCacheArtifacts(cacheDir, internalDir, TEST_KEY_A, TEST_DRIVER_A, gfxBuilt = 800, csBuilt = 200)
        nestedLegacySeed.delete()
        nestedImage.delete()
        File(nestedDir, ShaderCacheManager.SHADER_SEED_FILENAME).delete()
        assertFalse(ShaderCacheManager.hasShaderSeed(dataDir))
        val readyAfterReclaim = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertTrue("Already-prepared cache must remain READY without seed", readyAfterReclaim.ready)
        assertFalse("READY check must keep missingShaderSeed=false", readyAfterReclaim.missingShaderSeed)
        assertEquals(
            GameStatus.READY,
            HomeTabBuilder.resolveStatus(
                hasGameLibrary = true,
                prePlayReady = readyAfterReclaim.ready,
                missingShaderSeed = readyAfterReclaim.missingShaderSeed,
            ),
        )

        root.deleteRecursively()
    }

    @Test
    fun findShaderSeedFile_matchesExactEngineGameFolderRule() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "seed_rule_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val nestedDir = File(dataDir, ShaderCacheManager.DATA_SUBDIRNAME).apply { mkdirs() }

        // 1) data/image.bin absent: dataDir/claysong_shaders.bin IS found
        val topSeed = File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME).apply {
            writeBytes(ByteArray(64) { 0x41 })
        }
        assertEquals(dataDir, ShaderCacheManager.resolveGameFolder(dataDir))
        assertEquals(topSeed, ShaderCacheManager.findShaderSeedFile(dataDir))
        topSeed.delete()

        // 2) data/image.bin absent: dataDir/data/claysong_shaders.bin MUST BE IGNORED
        val nestedSeed = File(nestedDir, ShaderCacheManager.SHADER_SEED_FILENAME).apply {
            writeBytes(ByteArray(64) { 0x42 })
        }
        assertEquals(dataDir, ShaderCacheManager.resolveGameFolder(dataDir))
        assertNull("Nested seed must be ignored when data/image.bin is absent", ShaderCacheManager.findShaderSeedFile(dataDir))
        assertFalse(ShaderCacheManager.hasShaderSeed(dataDir))

        // 3) data/image.bin present: dataDir/data/claysong_shaders.bin IS found
        File(nestedDir, ShaderCacheManager.GAME_IMAGE_FILENAME).writeBytes(byteArrayOf(0x01, 0x02, 0x03, 0x04))
        assertEquals(nestedDir, ShaderCacheManager.resolveGameFolder(dataDir))
        assertEquals(nestedSeed, ShaderCacheManager.findShaderSeedFile(dataDir))
        assertTrue(ShaderCacheManager.hasShaderSeed(dataDir))

        root.deleteRecursively()
    }

    /** The engine's record (claysong_prepared.bin): its first word, little-endian, is the translator stamp = the cache key. */
    private fun writeTranslationRecord(cacheDir: File, cacheKey: String): File =
        File(cacheDir, ShaderCacheManager.PREPARED_MARKER_FILENAME).apply {
            val stamp = java.lang.Long.parseUnsignedLong(cacheKey, 16)
            writeBytes(ByteArray(48) { i -> if (i < 8) (stamp ushr (8 * i)).toByte() else 0 })
        }

    @Test
    fun seedLetGoAfterTranslation_prepareRunsWithoutItAndKeepsTheRecord() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "seed_let_go_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // 1) The engine let the seed go after recording the translation for this key, then the prepare stopped (libraries)
        val record = writeTranslationRecord(cacheDir, TEST_KEY_A)
        assertFalse(ShaderCacheManager.hasShaderSeed(dataDir))
        assertTrue(ShaderCacheManager.translationRecordedFor(dataDir, TEST_KEY_A))
        assertFalse(ShaderCacheManager.translationRecordedFor(dataDir, TEST_KEY_B))
        val check = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(check.ready)
        assertFalse("A recorded translation needs no seed", check.missingShaderSeed)

        var nativeCalls = 0
        var recordAtNativeCall = false
        val snap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                nativeCalls++
                recordAtNativeCall = record.isFile   // (the engine reads it: without it, it would look for the seed)
                populateValidCacheArtifacts(cacheDir, internalDir, TEST_KEY_A, TEST_DRIVER_A, gfxBuilt = 80, csBuilt = 20)
                0
            },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
        )
        assertEquals("The resume runs the engine without the seed", 1, nativeCalls)
        assertTrue("The record is kept for the engine", recordAtNativeCall)
        assertEquals(PrepareCoordinator.State.COMPLETE, snap.phase)

        // 2) A record for another key (an update's new translator): the seed is needed, nothing runs, Setup rebuilds it
        ShaderCacheManager.clearCache(dataDir, internalDir)
        cacheDir.mkdirs()
        writeTranslationRecord(cacheDir, TEST_KEY_B)
        val other = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertTrue(other.missingShaderSeed)
        nativeCalls = 0
        val refused = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner { nativeCalls++; 0 },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
        )
        assertEquals(0, nativeCalls)
        assertEquals(PrepareCoordinator.State.IDLE, refused.phase)

        root.deleteRecursively()
    }

    @Test
    fun verifiedPrepare_removesALeftoverSeed_aFailedOneKeepsIt() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "seed_leftover_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)
        val seed = File(dataDir, ShaderCacheManager.SHADER_SEED_FILENAME).apply { writeBytes(ByteArray(64) { 0x5A }) }

        val failed = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                writePrepareStatus(cacheDir, phase = "error", rc = 1, error = "Disk full")
                1
            },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
        )
        assertEquals(PrepareCoordinator.State.FAILED, failed.phase)
        assertTrue("A failed prepare keeps the seed", seed.isFile)

        val ok = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                populateValidCacheArtifacts(cacheDir, internalDir, TEST_KEY_A, TEST_DRIVER_A, gfxBuilt = 80, csBuilt = 20)
                0
            },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
        )
        assertEquals(PrepareCoordinator.State.COMPLETE, ok.phase)
        assertFalse("A verified prepare removes the seed left over", seed.exists())
        assertEquals(ShaderCacheManager.ShaderCacheState.READY, ShaderCacheManager.inspect(dataDir, internalDir).state)

        root.deleteRecursively()
    }

    @Test
    fun runShaderPrecompileSync_refusesToStartNativePrepareWithoutSeedAndRoutesToNeedsRebuild() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "no_seed_refuse_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // Seed a sentinel marker to prove cleanStalePrepareArtifacts is NOT called before seed pre-check
        val sentinelMarker = File(cacheDir, ShaderCacheManager.PREPARED_MARKER_FILENAME).apply {
            writeBytes(byteArrayOf(1, 2, 3, 4))
        }
        var nativeCalls = 0
        val broadcasts = mutableListOf<PrepareJobService.PersistedJobState>()

        val snap = PrepareJobService.runShaderPrecompileSync(
            dataDir = dataDir,
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                nativeCalls++
                0
            },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
            onPersistedState = { broadcasts += it },
        )

        assertEquals("Native shader prepare must never be invoked without seed", 0, nativeCalls)
        assertTrue("Existing artifacts must not be cleaned when seed is missing", sentinelMarker.isFile)
        assertEquals(PrepareCoordinator.State.IDLE, snap.phase)
        val persisted = PrepareJobService.readPersistedState(dataDir)
        assertNotNull(persisted)
        assertEquals(PrepareJobService.JobStatus.IDLE, persisted!!.status)
        assertTrue("State change callback must be notified with IDLE", broadcasts.any { it.status == PrepareJobService.JobStatus.IDLE })

        val check = ShaderCacheManager.checkPrePlayReady(dataDir, internalDir, envFile, cacheDir)
        assertFalse(check.ready)
        assertTrue(check.missingShaderSeed)
        assertEquals(
            GameStatus.NEEDS_REBUILD,
            HomeTabBuilder.resolveStatus(
                hasGameLibrary = true,
                prePlayReady = check.ready,
                missingShaderSeed = check.missingShaderSeed,
                jobState = persisted,
                inProcessPhase = snap.phase,
            ),
        )

        root.deleteRecursively()
    }

    @Test
    fun packImporter_ensureExecutableGameLibStaged_stagesReadOnlyExecAndResolves() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "pack_exec_stage_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }

        // Absent before staging -> resolveExecutableGameLib returns null
        assertNull(PackImporter.resolveExecutableGameLib(internalDir))
        assertNull(PackImporter.ensureExecutableGameLibStaged(dataDir, internalDir))

        // Populate a valid 64-bit AArch64 ELF under <dataDir>/pack/libclaysong.so
        val externalPackDir = File(dataDir, "pack").apply { mkdirs() }
        val fakeElf = ByteArray(64).apply {
            this[0] = 0x7f.toByte()
            this[1] = 'E'.code.toByte()
            this[2] = 'L'.code.toByte()
            this[3] = 'F'.code.toByte()
            this[4] = 2.toByte()
            this[5] = 1.toByte()
            this[18] = 183.toByte()
            this[19] = 0.toByte()
        }
        val externalLib = File(externalPackDir, "libclaysong.so").apply { writeBytes(fakeElf) }

        val staged = PackImporter.ensureExecutableGameLibStaged(dataDir, internalDir)
        assertNotNull("ensureExecutableGameLibStaged must stage libclaysong.so", staged)
        assertEquals(File(File(internalDir, "pack"), "libclaysong.so"), staged)
        assertTrue("Staged lib must exist and be non-empty", staged!!.isFile && staged.length() == fakeElf.size.toLong())
        assertTrue("Staged lib must be executable (0500)", staged.canExecute())
        assertFalse("Staged lib must be read-only for Android 14+ DCL", staged.canWrite())
        assertEquals(PackImporter.sha256File(externalLib), PackImporter.sha256File(staged))

        val resolved = PackImporter.resolveExecutableGameLib(internalDir)
        assertEquals(staged, resolved)

        root.deleteRecursively()
    }

    @Test
    fun packImporter_importFromDirectoryAndZip_stagesExecutableGameLib() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "pack_import_stage_${System.nanoTime()}").apply { mkdirs() }
        val sourceDir = File(root, "source").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }

        val fakeElf = ByteArray(64).apply {
            this[0] = 0x7f.toByte()
            this[1] = 'E'.code.toByte()
            this[2] = 'L'.code.toByte()
            this[3] = 'F'.code.toByte()
            this[4] = 2.toByte()
            this[5] = 1.toByte()
            this[18] = 183.toByte()
            this[19] = 0.toByte()
        }
        val srcLib = File(sourceDir, "libclaysong.so").apply { writeBytes(fakeElf) }
        val metaJson = JSONObject().apply {
            put("pack_format_version", PackImporter.EXPECTED_PACK_FORMAT_VERSION)
            put("engine_abi_version", "0.1.0")
            put("title_id", PackImporter.EXPECTED_TITLE_ID)
            put("update_version", 131072)
            put("lib_sha256", PackImporter.sha256File(srcLib))
        }.toString(2)
        File(sourceDir, "pack_meta.json").writeText(metaJson, Charsets.UTF_8)
        val imageBytes = ByteArray(2048) { it.toByte() }
        File(sourceDir, PackImporter.GAME_IMAGE_FILENAME).writeBytes(imageBytes)

        // 1) importFromDirectory with internalFilesDir stages executable read-only libclaysong.so
        val dirResult = PackImporter.importFromDirectory(sourceDir, dataDir, internalDir)
        assertTrue("Expected Success, got $dirResult", dirResult is PackImporter.ImportResult.Success)
        val stagedFromDir = PackImporter.resolveExecutableGameLib(internalDir)
        assertNotNull(stagedFromDir)
        assertTrue(stagedFromDir!!.canExecute())
        assertFalse(stagedFromDir.canWrite())

        // 2) importFromZip with internalFilesDir also stages executable read-only libclaysong.so
        val zipDataDir = File(root, "zip_data").apply { mkdirs() }
        val zipInternalDir = File(root, "zip_internal").apply { mkdirs() }
        val packZip = File(root, "test.claysongpack")
        ZipOutputStream(FileOutputStream(packZip)).use { zos ->
            zos.putNextEntry(ZipEntry("pack_meta.json"))
            zos.write(metaJson.toByteArray(Charsets.UTF_8))
            zos.closeEntry()
            zos.putNextEntry(ZipEntry("libclaysong.so"))
            zos.write(fakeElf)
            zos.closeEntry()
            zos.putNextEntry(ZipEntry(PackImporter.GAME_IMAGE_FILENAME))
            zos.write(imageBytes)
            zos.closeEntry()
        }
        val zipResult = PackImporter.importFromZip(packZip, zipDataDir, zipInternalDir)
        assertTrue("Expected Success, got $zipResult", zipResult is PackImporter.ImportResult.Success)
        val stagedFromZip = PackImporter.resolveExecutableGameLib(zipInternalDir)
        assertNotNull(stagedFromZip)
        assertTrue(stagedFromZip!!.canExecute())
        assertFalse(stagedFromZip.canWrite())

        // Bug #2 verification: ZERO duplicate libclaysong.so in <dataDir>/pack/ when internalFilesDir is provided
        assertFalse(
            "importFromDirectory must NOT duplicate libclaysong.so in <dataDir>/pack/",
            File(File(dataDir, "pack"), "libclaysong.so").exists()
        )
        assertTrue(
            "pack_meta.json must remain in <dataDir>/pack/",
            File(File(dataDir, "pack"), "pack_meta.json").isFile
        )
        assertEquals(stagedFromDir, PackImporter.resolveInstalledGameLib(dataDir, internalDir))
        assertTrue(GameStatus.hasInstalledGameLibrary(dataDir, isLocalDevBundled = false, internalFilesDir = internalDir))

        assertFalse(
            "importFromZip must NOT duplicate libclaysong.so in <dataDir>/pack/",
            File(File(zipDataDir, "pack"), "libclaysong.so").exists()
        )
        assertTrue(
            "pack_meta.json must remain in <zipDataDir>/pack/",
            File(File(zipDataDir, "pack"), "pack_meta.json").isFile
        )
        assertEquals(stagedFromZip, PackImporter.resolveInstalledGameLib(zipDataDir, zipInternalDir))

        // image.bin is moved to <dataDir>/image.bin for the engine, not left under pack/
        for (d in listOf(dataDir, zipDataDir)) {
            assertArrayEquals(imageBytes, File(d, PackImporter.GAME_IMAGE_FILENAME).readBytes())
            assertFalse(File(File(d, "pack"), PackImporter.GAME_IMAGE_FILENAME).exists())
        }

        // Verify a pre-existing legacy <dataDir>/pack/libclaysong.so is cleaned up on re-import
        val legacyDup = File(File(dataDir, "pack"), "libclaysong.so").apply { writeBytes(fakeElf) }
        assertTrue(legacyDup.isFile)
        val reimportResult = PackImporter.importFromDirectory(sourceDir, dataDir, internalDir)
        assertTrue("Expected Success on re-import, got $reimportResult", reimportResult is PackImporter.ImportResult.Success)
        assertFalse("Legacy duplicate <dataDir>/pack/libclaysong.so must be removed after internal staging", legacyDup.exists())
        assertNotNull(PackImporter.resolveInstalledGameLib(dataDir, internalDir))

        root.deleteRecursively()
    }

    private fun fakeAarch64Elf() = ByteArray(64).apply {
        this[0] = 0x7f.toByte()
        this[1] = 'E'.code.toByte()
        this[2] = 'L'.code.toByte()
        this[3] = 'F'.code.toByte()
        this[4] = 2.toByte()
        this[5] = 1.toByte()
        this[18] = 183.toByte()
    }

    @Test
    fun packImporter_packWithoutImageFailsAndLeavesExistingPackIntact() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "pack_no_image_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val sourceDir = File(root, "source").apply { mkdirs() }
        val srcLib = File(sourceDir, "libclaysong.so").apply { writeBytes(fakeAarch64Elf()) }
        val metaJson = JSONObject().apply {
            put("pack_format_version", PackImporter.EXPECTED_PACK_FORMAT_VERSION)
            put("engine_abi_version", "0.1.0")
            put("title_id", PackImporter.EXPECTED_TITLE_ID)
            put("update_version", 131072)
            put("lib_sha256", PackImporter.sha256File(srcLib))
        }.toString(2)
        File(sourceDir, "pack_meta.json").writeText(metaJson, Charsets.UTF_8)
        val image = File(sourceDir, PackImporter.GAME_IMAGE_FILENAME).apply { writeBytes(ByteArray(2048) { 0x5A }) }
        assertTrue(PackImporter.importFromDirectory(sourceDir, dataDir) is PackImporter.ImportResult.Success)
        val livePack = File(dataDir, "pack")
        val liveMeta = File(livePack, "pack_meta.json").readText(Charsets.UTF_8)

        // Missing image, and an image below 1 KiB, both fail with the image message and keep the live pack
        for (setup in listOf({ image.delete() }, { image.writeBytes(ByteArray(1023)) })) {
            setup()
            val result = PackImporter.importFromDirectory(sourceDir, dataDir)
            assertTrue("Expected Failed, got $result", result is PackImporter.ImportResult.Failed)
            assertTrue((result as PackImporter.ImportResult.Failed).reason.contains(PackImporter.GAME_IMAGE_FILENAME))
            assertEquals(liveMeta, File(livePack, "pack_meta.json").readText(Charsets.UTF_8))
            assertNotNull(PackImporter.resolveInstalledGameLib(dataDir))
            assertArrayEquals(ByteArray(2048) { 0x5A }, File(dataDir, PackImporter.GAME_IMAGE_FILENAME).readBytes())
        }

        root.deleteRecursively()
    }

    @Test
    fun gameStatus_hasInstalledGameLibraryRequiresGameImage() {
        val ctx = RuntimeEnvironment.getApplication()
        val dataDir = File(ctx.cacheDir, "lib_no_image_${System.nanoTime()}").apply { mkdirs() }
        File(File(dataDir, "pack").apply { mkdirs() }, "libclaysong.so").writeBytes(fakeAarch64Elf())
        assertNotNull(PackImporter.resolveInstalledGameLib(dataDir))
        assertFalse(GameStatus.hasInstalledGameLibrary(dataDir, isLocalDevBundled = false))
        File(dataDir, PackImporter.GAME_IMAGE_FILENAME).writeBytes(ByteArray(2048))
        assertTrue(GameStatus.hasInstalledGameLibrary(dataDir, isLocalDevBundled = false))
        dataDir.deleteRecursively()
    }

    @Test
    fun mainLauncherActivity_resolveDirectReadableFileFromUri_resolvesExternalStorageWithZeroCopy() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "nup_direct_resolve_${System.nanoTime()}").apply { mkdirs() }
        val storageRoot = File(root, "emulated_0").apply { mkdirs() }
        val nupFile = File(File(storageRoot, "Switch2").apply { mkdirs() }, "game.nup").apply {
            writeBytes(byteArrayOf(0x4E, 0x55, 0x50, 0x00))
        }

        // 1) Verify canonical externalstorage document URI maps to /storage/emulated/0/Switch2/game.nup
        val encodedUri = Uri.parse("content://com.android.externalstorage.documents/document/primary%3ASwitch2%2Fgame.nup")
        val defaultCandidates = MainLauncherActivity.resolveExternalStorageDocumentCandidates(ctx, encodedUri)
        assertTrue("Expected at least one candidate", defaultCandidates.isNotEmpty())
        assertEquals(File("/storage/emulated/0/Switch2/game.nup").path, defaultCandidates.first().path)

        // 2) Verify unencoded primary:Switch2/game.nup also parses cleanly
        val unencodedUri = Uri.parse("content://com.android.externalstorage.documents/document/primary:Switch2/game.nup")
        val unencodedCandidates = MainLauncherActivity.resolveExternalStorageDocumentCandidates(ctx, unencodedUri)
        assertTrue("Expected at least one candidate for unencoded URI", unencodedCandidates.isNotEmpty())
        assertEquals(File("/storage/emulated/0/Switch2/game.nup").path, unencodedCandidates.first().path)

        // 3) Verify resolveDirectReadableFileFromUri returns the exact on-disk File with ZERO copy
        val resolved = MainLauncherActivity.resolveDirectReadableFileFromUri(
            context = ctx,
            uri = encodedUri,
            primaryStorageRoots = listOf(storageRoot),
        )
        assertEquals(nupFile.absolutePath, resolved?.absolutePath)

        // 4) Verify file:// URI resolves directly
        val fileUri = Uri.fromFile(nupFile)
        assertEquals(nupFile.absolutePath, MainLauncherActivity.resolveDirectReadableFileFromUri(ctx, fileUri)?.absolutePath)

        root.deleteRecursively()
    }

    @Test
    fun packImporter_ensureTurnipDriverSymlinks_linksDriversAndRefreshesStaleTargets() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "turnip_symlinks_${System.nanoTime()}").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val nativeLibDirV1 = File(root, "apk_v1_lib_arm64").apply { mkdirs() }
        val nativeLibDirV2 = File(root, "apk_v2_lib_arm64").apply { mkdirs() }

        val driverAndHookLibs = listOf(
            "libturnip_claysong.so",
            "libturnip.so",
            "libadrenotools.so",
            "libmain_hook.so",
            "libhook_impl.so",
        )
        for (name in driverAndHookLibs) {
            File(nativeLibDirV1, name).writeBytes(byteArrayOf(0x7f, 'E'.code.toByte(), 'L'.code.toByte(), 'F'.code.toByte()))
            File(nativeLibDirV2, name).writeBytes(byteArrayOf(0x7f, 'E'.code.toByte(), 'L'.code.toByte(), 'F'.code.toByte()))
        }
        // libclaysong.so must NEVER be symlinked over the user-imported pack library
        File(nativeLibDirV1, "libclaysong.so").writeBytes(byteArrayOf(1, 2, 3, 4))

        val linkedV1 = PackImporter.ensureTurnipDriverSymlinks(internalDir, nativeLibDirV1)
        assertEquals(driverAndHookLibs.size, linkedV1)
        val packDir = File(internalDir, "pack")
        assertTrue("adrenotools_tmp dir should be created", File(internalDir, "adrenotools_tmp").isDirectory)
        assertFalse("libclaysong.so must not be symlinked", File(packDir, "libclaysong.so").exists())
        for (name in driverAndHookLibs) {
            val symlink = File(packDir, name).toPath()
            assertTrue("$name must be a symlink", Files.isSymbolicLink(symlink))
            assertEquals(File(nativeLibDirV1, name).absolutePath, Files.readSymbolicLink(symlink).toString())
        }

        // Simulate APK upgrade where nativeLibraryDir changes -> symlinks must refresh to V2
        val linkedV2 = PackImporter.ensureTurnipDriverSymlinks(internalDir, nativeLibDirV2)
        assertEquals(driverAndHookLibs.size, linkedV2)
        for (name in driverAndHookLibs) {
            val symlink = File(packDir, name).toPath()
            assertTrue("$name must remain a symlink", Files.isSymbolicLink(symlink))
            assertEquals(File(nativeLibDirV2, name).absolutePath, Files.readSymbolicLink(symlink).toString())
        }

        root.deleteRecursively()
    }

    @Test
    fun reconcileLivenessAndState_rule4StageAPackKindAt96PercentWithZeroProgramsIsAlwaysFailedNeverInterrupted() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "rule4_6915f79_repro_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // Exact 6915f79 prepare_status.json: phase="done", rc=0, programs_count=0, gfx_built=0, cs_built=0
        writePrepareStatus(
            cacheDir = cacheDir,
            phase = "done",
            done = 1,
            total = 1,
            programsCount = 0,
            pipelineStatesCount = 0,
            gfxBuilt = 0,
            csBuilt = 0,
            failedCount = 0,
            rc = 0,
        )

        // Case A: Stage A PREPARE_PACK in BUILDING at done=960/1000 (96%) + dead PID -> FAILED (never INTERRUPTED/COMPLETED)
        val stageABuilding = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.PREPARE_PACK,
            phase = PrepareCoordinator.State.BUILDING.name,
            percent = 96,
            done = 960,
            total = 1000,
            unit = "permille",
            pid = 20986,
            updatedAtMs = System.currentTimeMillis(),
            lastProgressUpdatedMs = System.currentTimeMillis(),
            phaseName = "reading_game",
        )
        PrepareJobService.writePersistedState(dataDir, stageABuilding)
        val reconciledBuilding = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            internalFilesDir = internalDir,
            envFile = envFile,
            isPidAliveOverride = { false },
        )
        assertNotNull(reconciledBuilding)
        assertEquals(PrepareJobService.JobStatus.FAILED, reconciledBuilding!!.status)
        assertEquals(
            "Prepared 0 programs, 0 graphics / 0 compute pipelines (rc=0)",
            reconciledBuilding.technicalDetail,
        )
        assertEquals(PrepareJobService.JobStatus.FAILED, PrepareJobService.readPersistedState(dataDir)?.status)

        // Case B: Chained PREPARE_PACK in PRECOMPILING at percent=96, done=960/1000 + dead PID -> FAILED (never INTERRUPTED)
        val chainedPrecompiling = stageABuilding.copy(
            phase = PrepareCoordinator.State.PRECOMPILING.name,
            phaseName = "scanning",
        )
        PrepareJobService.writePersistedState(dataDir, chainedPrecompiling)
        val reconciledPrecompiling = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            internalFilesDir = internalDir,
            envFile = envFile,
            isPidAliveOverride = { false },
        )
        assertNotNull(reconciledPrecompiling)
        assertEquals(PrepareJobService.JobStatus.FAILED, reconciledPrecompiling!!.status)
        assertEquals(
            "Prepared 0 programs, 0 graphics / 0 compute pipelines (rc=0)",
            reconciledPrecompiling.technicalDetail,
        )

        // Case C: Chaining from Stage A into runShaderPrecompileSync immediately resets phase=PRECOMPILING, percent=0, done=0, total=0
        var stateSeenInsideRunner: PrepareJobService.PersistedJobState? = null
        val pipelineResult = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = SamplePrepareBuilder(stepCount = 2),
            internalFilesDir = internalDir,
            shaderRunner = PrepareJobService.ShaderPrecompileRunner {
                stateSeenInsideRunner = PrepareJobService.readPersistedState(dataDir)
                0
            },
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
        )
        assertNotNull("Expected persisted state written before shader runner executes", stateSeenInsideRunner)
        assertEquals(PrepareCoordinator.State.PRECOMPILING.name, stateSeenInsideRunner!!.phase)
        assertEquals(0, stateSeenInsideRunner!!.percent)
        assertEquals(0, stateSeenInsideRunner!!.done)
        assertEquals(0, stateSeenInsideRunner!!.total)
        assertTrue("0-program rc=0 prepare must fail pipeline", pipelineResult is PrepareBuilderBackend.BuildResult.Failed)
        assertEquals(PrepareJobService.JobStatus.FAILED, PrepareJobService.readPersistedState(dataDir)?.status)

        root.deleteRecursively()
    }

    @Test
    fun shippedPipelineStates_buildFlagDefaultOffAndCopyHelperBehavior() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "shipped_states_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }

        // 1) Default build flag MUST be false (ZERO game-derived assets bundled by default)
        assertFalse(
            "INCLUDE_SHIPPED_PIPELINE_STATES must default to false",
            BuildConfig.INCLUDE_SHIPPED_PIPELINE_STATES,
        )

        val target = ShaderCacheManager.SHIPPED_PIPELINE_STATES_FILENAME
        // A 2-record HKSTATE2 list and its gzip (the asset as the build packs it)
        val list = "HKSTATE2".toByteArray() + byteArrayOf(0x28, 0x02, 0, 0) + ByteArray(2 * 552) { (it % 251).toByte() }
        fun gz(bytes: ByteArray) = java.io.ByteArrayOutputStream().also { bo ->
            java.util.zip.GZIPOutputStream(bo).use { it.write(bytes) }
        }.toByteArray()
        val payload = gz(list)
        val size = list.size.toLong()

        // 2) enabled = false is an immediate no-op even if an asset opener is supplied
        var openerInvoked = false
        assertFalse(
            ShaderCacheManager.ensureShippedPipelineStatesCopied(
                context = ctx, dataDir = dataDir, enabled = false, expectedBytes = size,
                assetOpener = { openerInvoked = true; ByteArrayInputStream(payload) },
            ),
        )
        assertFalse("Disabled helper must not touch assets", openerInvoked)
        assertFalse(File(dataDir, target).exists())

        // 3) enabled = true with missing asset in APK returns false cleanly with an error, no files
        assertFalse(ShaderCacheManager.ensureShippedPipelineStatesCopied(ctx, dataDir, true, size))
        assertTrue(ShaderCacheManager.shippedPipelineStatesError!!.contains("not in this APK"))
        assertFalse(File(dataDir, target).exists())
        assertFalse(File(dataDir, "$target.tmp").exists())

        // 3b) wrong size, cut short, not gzip, wrong magic: rejected, nothing left behind
        for ((bytes, why) in listOf(
            gz(list + ByteArray(552)) to "more than",
            gz(list.copyOf(list.size - 552)) to "expected",
            list to "failed",
            gz("HKSTATE1".toByteArray() + list.copyOfRange(8, list.size)) to "HKSTATE2",
        )) {
            assertFalse(ShaderCacheManager.ensureShippedPipelineStatesCopied(ctx, dataDir, true, size) { ByteArrayInputStream(bytes) })
            assertTrue(ShaderCacheManager.shippedPipelineStatesError!!, ShaderCacheManager.shippedPipelineStatesError!!.contains(why))
            assertFalse(File(dataDir, target).exists())
            assertFalse(File(dataDir, "$target.tmp").exists())
        }

        // 4) enabled = true with present asset unpacks atomically to resolveGameFolder(dataDir)
        assertTrue(ShaderCacheManager.ensureShippedPipelineStatesCopied(ctx, dataDir, true, size) { ByteArrayInputStream(payload) })
        assertNull(ShaderCacheManager.shippedPipelineStatesError)
        val topTarget = File(dataDir, target)
        assertTrue(list.contentEquals(topTarget.readBytes()))
        assertFalse(File(dataDir, "$target.tmp").exists())

        // 5) Existing target of the expected size is kept without re-reading the asset
        var secondOpen = false
        assertTrue(
            ShaderCacheManager.ensureShippedPipelineStatesCopied(ctx, dataDir, true, size) {
                secondOpen = true
                ByteArrayInputStream(byteArrayOf(9, 9, 9))
            },
        )
        assertFalse("Existing complete target should not re-open asset", secondOpen)

        // 5b) An existing target of another size (an older list) is replaced
        topTarget.writeBytes(byteArrayOf(1, 2, 3))
        assertTrue(ShaderCacheManager.ensureShippedPipelineStatesCopied(ctx, dataDir, true, size) { ByteArrayInputStream(payload) })
        assertTrue(list.contentEquals(topTarget.readBytes()))

        // 6) Nested <dataDir>/data/image.bin routes target to <dataDir>/data/
        val nestedDir = File(dataDir, ShaderCacheManager.DATA_SUBDIRNAME).apply { mkdirs() }
        File(nestedDir, ShaderCacheManager.GAME_IMAGE_FILENAME).writeBytes(byteArrayOf(0x01, 0x02))
        assertTrue(ShaderCacheManager.ensureShippedPipelineStatesCopied(ctx, dataDir, true, size) { ByteArrayInputStream(payload) })
        assertTrue(list.contentEquals(File(nestedDir, target).readBytes()))

        root.deleteRecursively()
    }

    @Test
    fun stageASeedToShaderHandoff_deletesStaleTopLevelStatusAndPublishesLiveCacheProgressAndOverlay() {
        val ctx = RuntimeEnvironment.getApplication()
        val root = File(ctx.cacheDir, "seed_to_shader_handoff_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(root, "data").apply { mkdirs() }
        val internalDir = File(root, "internal").apply { mkdirs() }
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val mesaDir = File(internalDir, ShaderCacheManager.MESA_CACHE_DIRNAME).apply { mkdirs() }
        installLiveKey(TEST_KEY_A, TEST_DRIVER_A)

        // Pre-populate stale top-level <dataDir>/prepare_status.json (BUILDING 95%) as written by seed step
        val staleTopLevelStatus = File(dataDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
        staleTopLevelStatus.writeText(
            JSONObject().apply {
                put("phase", "BUILDING")
                put("percent", 95)
                put("message", "Shader seed ready")
            }.toString(),
            Charsets.UTF_8,
        )
        assertTrue(staleTopLevelStatus.isFile)

        var staleExistedAtShaderStart = true
        var observedPolledState: PrepareJobService.PersistedJobState? = null
        var initialProgressMs = 0L

        val result = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = SamplePrepareBuilder(stepCount = 2),
            internalFilesDir = internalDir,
            context = ctx,
            progressPollIntervalMs = 25L,
            availableBytesProvider = { 4L * 1024L * 1024L * 1024L },
            shaderRunner = PrepareJobService.ShaderPrecompileRunner { reqPath ->
                staleExistedAtShaderStart = staleTopLevelStatus.exists()
                val initialState = PrepareJobService.readPersistedState(dataDir)
                initialProgressMs = initialState?.effectiveLastProgressMs() ?: 0L
                val req = JSONObject(File(reqPath).readText(Charsets.UTF_8))
                val statusPath = File(req.getString("status_path"))
                assertEquals(
                    File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).absolutePath,
                    statusPath.absolutePath,
                )

                // Simulate engine writing live translating progress to <dataDir>/cache/prepare_status.json
                Thread.sleep(30L)
                val liveUpdateMs = System.currentTimeMillis()
                statusPath.writeText(
                    JSONObject().apply {
                        put("schema", 1)
                        put("phase", "translating")
                        put("step_idx", 1)
                        put("step_total", 3)
                        put("done", 24023)
                        put("total", 38809)
                        put("unit", "programs")
                        put("cache_key", TEST_KEY_A)
                        put("driver_build_id", TEST_DRIVER_A)
                        put("programs_count", 38809)
                        put("pipeline_states_count", 0)
                        put("gfx_built", 0)
                        put("cs_built", 0)
                        put("failed_count", 0)
                        put("rc", -1)
                        put("error", JSONObject.NULL)
                        put("updated_ms", liveUpdateMs)
                    }.toString(),
                    Charsets.UTF_8,
                )

                val deadline = System.currentTimeMillis() + 2_000L
                while (System.currentTimeMillis() < deadline) {
                    val cur = PrepareJobService.readPersistedState(dataDir)
                    if (cur != null && cur.phaseName == "translating" && cur.done == 24023) {
                        observedPolledState = cur
                        break
                    }
                    Thread.sleep(20L)
                }

                // Finish cleanly so pipeline completes
                ShaderCacheManager.programCacheFile(cacheDir, TEST_KEY_A).writeBytes(ByteArray(1024) { 0x11 })
                File(mesaDir, "mesa_shader_cache_db").writeBytes(ByteArray(2048) { 0x22 })
                statusPath.writeText(
                    JSONObject().apply {
                        put("schema", 1)
                        put("phase", "done")
                        put("step_idx", 3)
                        put("step_total", 3)
                        put("done", 38809)
                        put("total", 38809)
                        put("unit", "programs")
                        put("cache_key", TEST_KEY_A)
                        put("driver_build_id", TEST_DRIVER_A)
                        put("programs_count", 38809)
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
                0
            },
        )

        assertTrue("Expected Completed pipeline, got $result", result is PrepareBuilderBackend.BuildResult.Completed)
        assertFalse("Stale <dataDir>/prepare_status.json must be deleted before shader prepare", staleExistedAtShaderStart)
        assertFalse("Stale <dataDir>/prepare_status.json must remain absent", staleTopLevelStatus.exists())

        val polled = observedPolledState
        assertNotNull("Expected prepare_job_state.json to update from cache/prepare_status.json during PRECOMPILING", polled)
        assertEquals("translating", polled!!.phaseName)
        assertEquals(24023, polled.done)
        assertEquals(38809, polled.total)
        assertEquals("programs", polled.unit)
        assertEquals(61, polled.percent)
        assertTrue(
            "Expected lastProgressUpdatedMs (${polled.lastProgressUpdatedMs}) to advance beyond initial ($initialProgressMs)",
            polled.lastProgressUpdatedMs > initialProgressMs,
        )
        assertTrue("Expected localized translating phase in detail: ${polled.detail}", polled.detail.contains("Preparing graphics"))
        assertTrue("Expected 24,023 in detail: ${polled.detail}", polled.detail.contains("24,023"))
        assertTrue("Expected 38,809 in detail: ${polled.detail}", polled.detail.contains("38,809"))
        assertTrue("Expected 61% in detail: ${polled.detail}", polled.detail.contains("61%"))

        // Verify formatted progress line with ETA matches PREPARE_UX_SPEC.md Section 3
        val withEta = PrepareJobService.formatShaderProgressLine(
            context = ctx,
            phaseName = "translating",
            done = 24023,
            total = 38809,
            unit = "programs",
            etaSeconds = 300L,
        )
        assertTrue(withEta.contains("Preparing graphics"))
        assertTrue(withEta.contains("24,023"))
        assertTrue(withEta.contains("38,809"))
        assertTrue(withEta.contains("61%"))
        assertTrue("Expected ETA in formatted line: $withEta", withEta.contains("about 5 min left"))

        // Belt-and-suspenders: reconcileLivenessAndState while :prepare is alive overlays live cache/prepare_status.json
        val t0 = 1_700_000_000_000L
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME).apply { writeText("RX_VK_FAST_MATH=0\n") }
        PrepareJobService.writePersistedState(
            dataDir,
            PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.PREPARE_PACK,
                phase = PrepareCoordinator.State.PRECOMPILING.name,
                percent = 0,
                done = 0,
                total = 0,
                phaseName = "scanning",
                pid = 42424,
                updatedAtMs = t0,
                lastProgressUpdatedMs = t0,
            ),
        )
        File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(
            JSONObject().apply {
                put("schema", 1)
                put("phase", "translating")
                put("step_idx", 1)
                put("step_total", 3)
                put("done", 24023)
                put("total", 38809)
                put("unit", "programs")
                put("updated_ms", t0 + 5_000L)
                put("rc", -1)
            }.toString(),
            Charsets.UTF_8,
        )
        val overlaid = PrepareJobService.reconcileLivenessAndState(
            context = ctx,
            dataDir = dataDir,
            internalFilesDir = internalDir,
            envFile = envFile,
            nowMs = t0 + 5_500L,
            isPidAliveOverride = { true },
        )
        assertNotNull(overlaid)
        assertEquals("translating", overlaid!!.phaseName)
        assertEquals(24023, overlaid.done)
        assertEquals(38809, overlaid.total)
        assertEquals(61, overlaid.percent)
        assertTrue(overlaid.lastProgressUpdatedMs >= t0 + 5_000L)
        assertTrue(overlaid.detail.contains("Preparing graphics"))
        assertTrue(overlaid.detail.contains("24,023"))
        assertTrue(overlaid.detail.contains("38,809"))
        assertTrue(overlaid.detail.contains("61%"))

        root.deleteRecursively()
    }
}
