// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.os.PowerManager
import io.github.claysong.android.prepare.NativeBuilderBridge
import io.github.claysong.android.prepare.NativePrepareBuilderBackend
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.PrepareBuilderBackend
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.SamplePrepareBuilder
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.launchercore.PrepareCoordinator
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PreparePipelineEndToEndTest {

    @After
    fun tearDown() {
        EngineApiBridge.testCacheKeyProvider = null
        NativeBuilderBridge.testBuildSeedProvider = null
    }

    @Test
    fun preparePipeline_coldBuildUserPauseThermalPauseResumeAndWarmCacheRebuild() {
        val ctx = RuntimeEnvironment.getApplication()
        val dataDir = File(ctx.cacheDir, "prepare_e2e_${System.nanoTime()}").apply { mkdirs() }
        val cacheKey = "a1b2c3d4e5f60708"
        val driverBuildId = ShaderCacheManager.PINNED_DRIVER_SHA256
        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"$cacheKey","driver_build_id":"$driverBuildId","engine_build_id":"b38567a9"}"""
        }
        val fakeShaderRunner = PrepareJobService.ShaderPrecompileRunner { reqPath ->
            val req = JSONObject(File(reqPath).readText(Charsets.UTF_8))
            val cDir = File(req.getString("cache_dir")).apply { mkdirs() }
            val mDir = File(req.getString("mesa_cache_dir")).apply { mkdirs() }
            ShaderCacheManager.programCacheFile(cDir, cacheKey).writeBytes(ByteArray(4096) { 0x11 })
            File(mDir, "mesa_shader_cache_db").writeBytes(ByteArray(4096) { 0x22 })
            File(req.getString("status_path")).writeText(
                JSONObject().apply {
                    put("schema", 1)
                    put("phase", "done")
                    put("done", 100)
                    put("total", 100)
                    put("cache_key", cacheKey)
                    put("driver_build_id", driverBuildId)
                    put("programs_count", 100)
                    put("pipeline_states_count", 100)
                    put("gfx_built", 80)
                    put("cs_built", 20)
                    put("failed_count", 0)
                    put("rc", 0)
                    put("error", JSONObject.NULL)
                    put("updated_ms", System.currentTimeMillis())
                }.toString(),
                Charsets.UTF_8,
            )
            0
        }

        // 1) Start cold build and trigger user pause at step 2
        val pauseAtStep2 = SamplePrepareBuilder(stepCount = 5) { step ->
            if (step == 2) PrepareJobService.setPauseFlag(dataDir, true)
        }
        val r1 = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = pauseAtStep2,
            isCharging = false,
            maxCores = 8,
            thermalStatusProvider = { PowerManager.THERMAL_STATUS_NONE }
        )
        assertTrue("Expected user pause", r1 is PrepareBuilderBackend.BuildResult.Paused && !r1.thermal)
        assertEquals(PrepareCoordinator.State.PAUSED_USER, PrepareJobService.state.value.phase)
        assertFalse(PrepareJobService.state.value.warmCacheHit)
        assertTrue(File(dataDir, "prepare_request.json").isFile)
        assertTrue(File(dataDir, "prepare_status.json").isFile)

        // 2) Resume build, then trigger thermal CRITICAL pause at step 4
        PrepareJobService.setPauseFlag(dataDir, false)
        var currentThermal = PowerManager.THERMAL_STATUS_MODERATE
        val thermalAtStep4 = SamplePrepareBuilder(stepCount = 5) { step ->
            if (step == 4) currentThermal = PowerManager.THERMAL_STATUS_CRITICAL
        }
        val r2 = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = thermalAtStep4,
            isCharging = true,
            maxCores = 8,
            thermalStatusProvider = { currentThermal }
        )
        assertTrue("Expected thermal pause", r2 is PrepareBuilderBackend.BuildResult.Paused && r2.thermal)
        assertEquals(PrepareCoordinator.State.PAUSED_THERMAL, PrepareJobService.state.value.phase)
        assertTrue("Charging + moderate heat should throttle jobs", PrepareJobService.state.value.activeJobs <= 4)

        // 3) Cool down and resume to completion
        currentThermal = PowerManager.THERMAL_STATUS_NONE
        val r3 = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = SamplePrepareBuilder(stepCount = 5),
            isCharging = false,
            maxCores = 8,
            thermalStatusProvider = { currentThermal },
            shaderRunner = fakeShaderRunner,
        )
        assertTrue("Expected Completed, got $r3", r3 is PrepareBuilderBackend.BuildResult.Completed)
        assertEquals(PrepareCoordinator.State.COMPLETE, PrepareJobService.state.value.phase)
        assertEquals(100, PrepareJobService.state.value.percentComplete)
        assertNotNull("Expected verified AArch64 libclaysong.so in pack/", PackImporter.resolveInstalledGameLib(dataDir))

        // 4) Second run detects warm build_cache/ (~7 min ETA)
        File(dataDir, "build_cache/checkpoint.txt").delete()
        val r4 = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = SamplePrepareBuilder(stepCount = 5),
            isCharging = true,
            maxCores = 8,
            thermalStatusProvider = { PowerManager.THERMAL_STATUS_NONE },
            shaderRunner = fakeShaderRunner,
        )
        assertTrue(r4 is PrepareBuilderBackend.BuildResult.Completed && r4.usedWarmCache)
        assertTrue(PrepareJobService.state.value.warmCacheHit)

        dataDir.deleteRecursively()
    }

    @Test
    fun preparePipeline_cutShortByMemoryFloorKeepsPlayOffThenContinueFinishes() {
        val ctx = RuntimeEnvironment.getApplication()
        val dataDir = File(ctx.cacheDir, "prepare_cut_${System.nanoTime()}").apply { mkdirs() }
        val cacheKey = "a1b2c3d4e5f60709"
        val driverBuildId = ShaderCacheManager.PINNED_DRIVER_SHA256
        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"$cacheKey","driver_build_id":"$driverBuildId","engine_build_id":"b38567a9"}"""
        }
        var cutShort = 1
        var runs = 0
        val runner = PrepareJobService.ShaderPrecompileRunner { reqPath ->
            runs++
            val req = JSONObject(File(reqPath).readText(Charsets.UTF_8))
            val cDir = File(req.getString("cache_dir")).apply { mkdirs() }
            val mDir = File(req.getString("mesa_cache_dir")).apply { mkdirs() }
            ShaderCacheManager.programCacheFile(cDir, cacheKey).writeBytes(ByteArray(4096) { 0x11 })
            File(mDir, "mesa_shader_cache_db").writeBytes(ByteArray(4096) { 0x22 })
            File(req.getString("status_path")).writeText(
                JSONObject().apply {
                    put("schema", 1); put("phase", "done"); put("done", 1); put("total", 1)
                    put("cache_key", cacheKey); put("driver_build_id", driverBuildId)
                    put("programs_count", 100); put("pipeline_states_count", 100)
                    put("gfx_built", 80); put("cs_built", 20); put("failed_count", 0)
                    put("cut_short", cutShort); put("cut_short_step", if (cutShort > 0) "pipelines" else "")
                    put("rc", 0); put("error", JSONObject.NULL); put("updated_ms", System.currentTimeMillis())
                }.toString(),
                Charsets.UTF_8,
            )
            0
        }
        val run = {
            PrepareJobService.runPreparePipelineSync(
                dumpPath = "/sdcard/Switch2/game.nup",
                dataDir = dataDir,
                backend = SamplePrepareBuilder(stepCount = 5),
                isCharging = false,
                maxCores = 8,
                thermalStatusProvider = { PowerManager.THERMAL_STATUS_NONE },
                shaderRunner = runner,
            )
        }

        // 1) The engine ends rc 0 but a step was cut short: INTERRUPTED (Continue), never COMPLETED; Play stays off
        run()
        assertEquals(1, runs)
        val cut = PrepareJobService.readPersistedState(dataDir)
        assertEquals(PrepareJobService.JobStatus.INTERRUPTED, cut?.status)
        assertEquals(1, cut?.cutShort)
        assertTrue(PrepareJobService.state.value.phase != PrepareCoordinator.State.COMPLETE)
        assertFalse(ShaderCacheManager.checkPrePlayReady(dataDir, ctx.filesDir).ready)

        // 2) Continue runs the engine again; it finishes the rest: COMPLETED and ready
        cutShort = 0
        run()
        assertEquals(2, runs)
        assertEquals(PrepareJobService.JobStatus.COMPLETED, PrepareJobService.readPersistedState(dataDir)?.status)
        assertEquals(0, PrepareJobService.readPersistedState(dataDir)?.cutShort)
        assertEquals(PrepareCoordinator.State.COMPLETE, PrepareJobService.state.value.phase)

        dataDir.deleteRecursively()
    }

    @Test
    fun nativeBuilderBridge_recommendedJobsAndFailClosedWhenLibraryAbsent() {
        val gib = 1024L * 1024L * 1024L
        assertEquals(1, NativeBuilderBridge.recommendedSeedBuildJobs(12L * gib))
        assertEquals(1, NativeBuilderBridge.recommendedSeedBuildJobs(8L * gib))
        assertEquals(2, NativeBuilderBridge.recommendedSeedBuildJobs(16L * gib))

        NativeBuilderBridge.testBuildSeedProvider = null
        val ctx = RuntimeEnvironment.getApplication()
        val progressFile = File(ctx.cacheDir, "missing_lib_progress_${System.nanoTime()}.json")
        assertEquals(
            "buildSeed must fail closed (-1) when libclaysong_builder.so is absent",
            -1,
            NativeBuilderBridge.buildSeed("/sdcard/game.nup", ctx.cacheDir.absolutePath, 1, progressFile),
        )
        assertFalse(NativeBuilderBridge.isNativeLoaded)
    }

    @Test
    fun nativePrepareBuilderBackend_freeSpacePreCheckFailsClosedBeforeCallingBridge() {
        val ctx = RuntimeEnvironment.getApplication()
        val dataDir = File(ctx.cacheDir, "seed_low_space_${System.nanoTime()}").apply { mkdirs() }
        val existingFile = File(dataDir, "keep_me.txt").apply { writeText("intact") }
        var bridgeCalls = 0
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ ->
            bridgeCalls++
            0
        }

        val lowBytesResult = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = NativePrepareBuilderBackend,
            totalRamBytes = 12L * 1024L * 1024L * 1024L,
            availableBytesProvider = { PrepareJobService.MIN_SEED_BUILD_FREE_BYTES - 1L },
        )
        assertTrue("Expected Failed on low storage, got $lowBytesResult", lowBytesResult is PrepareBuilderBackend.BuildResult.Failed)
        assertEquals("NativeBuilderBridge must NOT be called on low storage", 0, bridgeCalls)
        assertEquals("Existing files must not be touched", "intact", existingFile.readText())
        assertEquals(PrepareJobService.JobStatus.FAILED, PrepareJobService.readPersistedState(dataDir)?.status)

        val simResult = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = NativePrepareBuilderBackend,
            totalRamBytes = 12L * 1024L * 1024L * 1024L,
            simulateLowStorage = true,
            availableBytesProvider = { 10L * 1024L * 1024L * 1024L },
        )
        assertTrue("Expected Failed on simulated low storage, got $simResult", simResult is PrepareBuilderBackend.BuildResult.Failed)
        assertEquals("NativeBuilderBridge must NOT be called on simulated low storage", 0, bridgeCalls)

        dataDir.deleteRecursively()
    }

    @Test
    fun nativePrepareBuilderBackend_pollsProgressVerifiesOutputsAndChainsIntoShaderPrepare() {
        val ctx = RuntimeEnvironment.getApplication()
        val dataDir = File(ctx.cacheDir, "seed_real_e2e_${System.nanoTime()}").apply { mkdirs() }
        val internalDir = File(dataDir, "internal").apply { mkdirs() }
        val cacheKey = "f0e1d2c3b4a59687"
        val driverBuildId = ShaderCacheManager.PINNED_DRIVER_SHA256
        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"$cacheKey","driver_build_id":"$driverBuildId","engine_build_id":"b38567a9"}"""
        }

        // 1) Missing outputs (rc == 0 but no claysong_shaders.bin / longshot_romfs.idx) MUST fail closed!
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ -> 0 }
        val emptyOutResult = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = NativePrepareBuilderBackend,
            internalFilesDir = internalDir,
            totalRamBytes = 12L * 1024L * 1024L * 1024L,
            availableBytesProvider = { 8L * 1024L * 1024L * 1024L },
            progressPollIntervalMs = 20L,
        )
        assertTrue("Must NEVER return Completed without real outputs", emptyOutResult is PrepareBuilderBackend.BuildResult.Failed)

        // 2) Non-zero rc (-2 with code="nup_missing") MUST fail closed with rc and code
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, progressPath ->
            File(progressPath).writeText(
                """{"phase":"done","rc":-2,"error":"NUP file not found","code":"nup_missing"}""",
                Charsets.UTF_8,
            )
            -2
        }
        val errResult = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = NativePrepareBuilderBackend,
            internalFilesDir = internalDir,
            totalRamBytes = 12L * 1024L * 1024L * 1024L,
            availableBytesProvider = { 8L * 1024L * 1024L * 1024L },
            progressPollIntervalMs = 20L,
        )
        assertTrue(errResult is PrepareBuilderBackend.BuildResult.Failed)
        val errReason = (errResult as PrepareBuilderBackend.BuildResult.Failed).reason
        assertTrue(errReason.contains("Seed builder failed (rc=-2"))
        assertTrue(errReason.contains("nup_missing"))

        // 3) Real invocation + Overseer progress JSON schema (index/seed/write/done + stand_ins) + output verification + seamless chain
        var capturedJobs = -1
        var capturedOutDir = ""
        val observedStates = mutableListOf<PrepareJobService.PersistedJobState>()
        NativeBuilderBridge.testBuildSeedProvider = { _, outDir, jobs, progressPath ->
            capturedJobs = jobs
            capturedOutDir = outDir
            File(progressPath).writeText(
                """{"phase":"index","done":0,"total":1000,"unit":"permille","seconds":14.2}""",
                Charsets.UTF_8,
            )
            Thread.sleep(60L)
            File(progressPath).writeText(
                """{"phase":"seed","done":500,"total":1000,"unit":"permille","seconds":28.5}""",
                Charsets.UTF_8,
            )
            Thread.sleep(60L)
            File(progressPath).writeText(
                """{"phase":"done","rc":0,"programs":38809,"stages":77618,"bytes":539000000,"seconds":42.1,"files":1200,"stand_ins":2,"skipped":0}""",
                Charsets.UTF_8,
            )
            File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(ByteArray(128) { 0x33 })
            File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(256) { 0x44 })
            0
        }

        var shaderPrepareInvoked = false
        val fakeShaderRunner = PrepareJobService.ShaderPrecompileRunner { reqPath ->
            shaderPrepareInvoked = true
            val req = JSONObject(File(reqPath).readText(Charsets.UTF_8))
            val cDir = File(req.getString("cache_dir")).apply { mkdirs() }
            val mDir = File(req.getString("mesa_cache_dir")).apply { mkdirs() }
            ShaderCacheManager.programCacheFile(cDir, cacheKey).writeBytes(ByteArray(4096) { 0x11 })
            File(mDir, "mesa_shader_cache_db").writeBytes(ByteArray(4096) { 0x22 })
            File(req.getString("status_path")).writeText(
                JSONObject().apply {
                    put("schema", 1)
                    put("phase", "done")
                    put("done", 100)
                    put("total", 100)
                    put("cache_key", cacheKey)
                    put("driver_build_id", driverBuildId)
                    put("programs_count", 100)
                    put("pipeline_states_count", 100)
                    put("gfx_built", 80)
                    put("cs_built", 20)
                    put("failed_count", 0)
                    put("rc", 0)
                    put("error", JSONObject.NULL)
                    put("updated_ms", System.currentTimeMillis())
                }.toString(),
                Charsets.UTF_8,
            )
            0
        }

        val okResult = PrepareJobService.runPreparePipelineSync(
            dumpPath = "/sdcard/Switch2/game.nup",
            dataDir = dataDir,
            backend = NativePrepareBuilderBackend,
            internalFilesDir = internalDir,
            shaderRunner = fakeShaderRunner,
            totalRamBytes = 12L * 1024L * 1024L * 1024L,
            availableBytesProvider = { 8L * 1024L * 1024L * 1024L },
            progressPollIntervalMs = 20L,
            onPersistedState = { observedStates += it },
        )

        assertTrue("Expected Completed, got $okResult", okResult is PrepareBuilderBackend.BuildResult.Completed)
        val completed = okResult as PrepareBuilderBackend.BuildResult.Completed
        assertTrue("stand_ins > 0 must be recorded in technicalDetail", completed.technicalDetail.contains("2 stand-in"))
        assertEquals("12 GiB device must use 1 seed-build job", 1, capturedJobs)
        assertEquals(dataDir.absolutePath, capturedOutDir)
        assertTrue("Poller must stream index phase with elapsed seconds", observedStates.any { it.phaseName == "reading_game" && it.detail.contains("14s") })
        assertTrue("Poller must stream seed permille progress", observedStates.any { it.done == 500 && it.total == 1000 && it.unit == "permille" })
        assertEquals(ctx.getString(R.string.prepare_phase_reading_game), PrepareJobService.localizedPhaseLabel(ctx, "reading_game"))
        assertEquals(ctx.getString(R.string.prepare_build_err_dump), PrepareJobService.formatSeedBuildErrorMessage(ctx, errResult as PrepareBuilderBackend.BuildResult.Failed))
        val spaceErrMsg = PrepareJobService.formatSeedBuildErrorMessage(
            ctx,
            PrepareBuilderBackend.BuildResult.Failed(
                reason = "low space",
                errorCode = NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE,
                missingBytes = 1_500_000_000L,
            ),
        )
        assertTrue("Space error must use prepare_build_err_space", spaceErrMsg.contains("Not enough free space"))
        assertTrue("Seed build must chain seamlessly into shader prepare", shaderPrepareInvoked)
        assertEquals(PrepareCoordinator.State.COMPLETE, PrepareJobService.state.value.phase)
        assertTrue(ShaderCacheManager.checkPrePlayReady(dataDir, internalDir).ready)

        dataDir.deleteRecursively()
    }
}
