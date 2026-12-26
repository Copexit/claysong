// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.android.prepare.GameBuild
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.NativeBuilderBridge
import io.github.claysong.android.prepare.NativePrepareBuilderBackend
import io.github.claysong.android.prepare.PrepareBuilderBackend
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.PrepareSteps
import io.github.claysong.android.prepare.ShaderCacheManager
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/** The game build on the phone (GameBuild): toolchain unpack, progress into the breadcrumb, pause, install as a pack. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GameBuildTest {
    private val ctx = RuntimeEnvironment.getApplication()

    @After
    fun tearDown() {
        GameBuild.testBuildGameProvider = null
        NativeBuilderBridge.testBuildSeedProvider = null
    }

    private fun zip(vararg entries: Pair<String, String>): ByteArray = ByteArrayOutputStream().also { bytes ->
        ZipOutputStream(bytes).use { z ->
            for ((name, text) in entries) {
                z.putNextEntry(ZipEntry(name))
                z.write(text.toByteArray())
                z.closeEntry()
            }
        }
    }.toByteArray()

    @Test
    fun unzip_unpacksTreeAndRefusesEscapingNames() {
        val dir = File(ctx.cacheDir, "tc_${System.nanoTime()}")
        GameBuild.unzip(zip("sysroot/usr/include/stdio.h" to "x", "runtime/libclaysong_host.a" to "y").inputStream(), dir)
        assertEquals("x", File(dir, "sysroot/usr/include/stdio.h").readText())
        assertEquals("y", File(dir, "runtime/libclaysong_host.a").readText())
        try {
            GameBuild.unzip(zip("../evil" to "z").inputStream(), dir)
            fail("an entry leaving the folder must be refused")
        } catch (_: IllegalArgumentException) {
        }
        assertFalse(File(dir.parentFile, "evil").exists())
        dir.deleteRecursively()
    }

    @Test
    fun progress_percentCoversTheSixSteps() {
        fun p(phase: String, done: Long, total: Long) = GameBuild.Progress(phase, 0, 6, done, total, 1.0)
        assertEquals(0, p("exefs", 1, 1).percent)
        assertEquals(5, p("compile", 0, 494).percent)
        assertEquals(47, p("compile", 247, 494).percent)
        assertEquals(90, p("compile", 494, 494).percent)
        assertEquals(99, p("linking", 1, 1).percent)
    }

    private fun request(dataDir: File, paused: () -> Boolean = { false }) = PrepareBuilderBackend.BuildRequest(
        dumpPath = "/sdcard/game.nup",
        dataDir = dataDir,
        outPackDir = File(dataDir, "pack"),
        buildCacheDir = File(dataDir, "build_cache"),
        jobs = 7,
        warmCache = false,
        isPaused = paused,
        thermalStatusProvider = { 0 },
        onProgress = { _, _, _ -> },
        availableBytesProvider = { 8_000_000_000L },
        progressPollIntervalMs = 10L,
        internalFilesDir = File(dataDir, "internal"),
    )

    /** A stand-in builder: progress lines, then the library and the image where the real one puts them. */
    private fun fakeBuilder(onRun: (work: File) -> Int = { 0 }) = { _: String, work: String, out: String, _: Int, progress: String, _: String ->
        val w = File(work)
        File(progress).writeText("""{"phase":"compile","step":4,"steps":6,"done":100,"total":494,"seconds":30.0}""")
        Thread.sleep(80L)
        val rc = onRun(w)
        if (rc == 0) {
            File(out, "libclaysong.so").writeBytes(ByteArray(64).also {
                it[0] = 0x7f; it[1] = 'E'.code.toByte(); it[2] = 'L'.code.toByte(); it[3] = 'F'.code.toByte()
                it[4] = 2; it[5] = 1; it[18] = 183.toByte()
            })
            File(w, "image").mkdirs()
            File(w, "image/image.bin").writeBytes(ByteArray(2048) { 1 })
            File(progress).writeText("""{"phase":"done","rc":0,"library":"x","seconds":60.0,"error":null}""")
        } else {
            File(progress).writeText("""{"phase":"done","rc":$rc,"error":"the build was cancelled","code":"cancelled"}""")
        }
        rc
    }

    @Test
    fun noPack_buildsTheGameFirstInstallsItAsAPackThenRunsTheSeed() {
        val dataDir = File(ctx.cacheDir, "game_build_${System.nanoTime()}").apply { mkdirs() }
        var asked = -1
        GameBuild.testBuildGameProvider = { nup, work, out, jobs, progress, tc ->
            asked = jobs
            fakeBuilder()(nup, work, out, jobs, progress, tc)
        }
        var seedRan = false
        NativeBuilderBridge.testBuildSeedProvider = { _, outDir, _, _ ->
            assertTrue("the game is installed before the seed", GameBuild.isInstalled(dataDir, File(dataDir, "internal")))
            seedRan = true
            File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(ByteArray(16) { 1 })
            File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(16) { 2 })
            0
        }
        val seen = mutableListOf<Pair<GameBuild.Progress, Long>>()
        val result = NativePrepareBuilderBackend.runBuild(request(dataDir).copy(onGameProgress = { p, eta -> seen += p to eta }))

        assertTrue("got $result", result is PrepareBuilderBackend.BuildResult.Completed)
        assertTrue(seedRan)
        assertEquals("jobs are capped at 6", 6, asked)
        assertTrue(seen.any { it.first.phase == "compile" && it.first.done == 100L && it.first.percent == 22 })
        assertTrue(GameBuild.isInstalled(dataDir, File(dataDir, "internal")))
        assertFalse("the work folder is freed after the install", File(dataDir, GameBuild.WORK_DIRNAME).exists())

        // (installed now: a second run goes straight to the seed)
        GameBuild.testBuildGameProvider = { _, _, _, _, _, _ -> fail("no second game build"); 1 }
        assertTrue(NativePrepareBuilderBackend.runBuild(request(dataDir)) is PrepareBuilderBackend.BuildResult.Completed)
        dataDir.deleteRecursively()
    }

    @Test
    fun linkedLibrary_movesIntoThePack_andAStopAfterTheLinkingGoesStraightToTheInstall() {
        val dataDir = File(ctx.cacheDir, "game_linked_${System.nanoTime()}").apply { mkdirs() }
        val internal = File(dataDir, "internal")
        NativeBuilderBridge.testBuildSeedProvider = { _, outDir, _, _ ->
            File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(ByteArray(16) { 1 })
            File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(16) { 2 })
            0
        }
        // (a process stopped after the linking: the mark, the staged image and the library, the objects already gone)
        val work = File(dataDir, GameBuild.WORK_DIRNAME)
        File(work, "out").mkdirs()
        File(work, "out/${PackImporter.GAME_IMAGE_FILENAME}").writeBytes(ByteArray(2048) { 1 })
        File(work, GameBuild.LINKED_FILENAME).writeText("")
        val libOut = File(internal, GameBuild.LIB_OUT_DIRNAME).apply { mkdirs() }
        File(libOut, "libclaysong.so").writeBytes(ByteArray(64).also {
            it[0] = 0x7f; it[1] = 'E'.code.toByte(); it[2] = 'L'.code.toByte(); it[3] = 'F'.code.toByte()
            it[4] = 2; it[5] = 1; it[18] = 183.toByte()
        })
        GameBuild.testBuildGameProvider = { _, _, _, _, _, _ -> fail("linked: nothing is compiled again"); 1 }
        val result = NativePrepareBuilderBackend.runBuild(request(dataDir))
        assertTrue("got $result", result is PrepareBuilderBackend.BuildResult.Completed)
        assertTrue(GameBuild.isInstalled(dataDir, internal))
        assertTrue(File(internal, "pack/libclaysong.so").isFile)
        assertFalse("the library was moved, not copied", libOut.exists())
        assertFalse(work.exists())

        // (a whole build: the objects are freed as soon as the library is linked, before the install)
        dataDir.deleteRecursively()
        dataDir.mkdirs()
        var objectsAtSeed = true
        GameBuild.testBuildGameProvider = { nup, w, out, jobs, progress, tc ->
            File(w, "obj").mkdirs()
            File(w, "obj/lifted_1.o").writeBytes(ByteArray(64))
            fakeBuilder()(nup, w, out, jobs, progress, tc)
        }
        NativeBuilderBridge.testBuildSeedProvider = { _, outDir, _, _ ->
            objectsAtSeed = File(work, "obj").exists()
            File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(ByteArray(16) { 1 })
            File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(16) { 2 })
            0
        }
        assertTrue(NativePrepareBuilderBackend.runBuild(request(dataDir)) is PrepareBuilderBackend.BuildResult.Completed)
        assertFalse(objectsAtSeed)
        assertFalse(File(internal, GameBuild.LIB_OUT_DIRNAME).exists())
        dataDir.deleteRecursively()
    }

    @Test
    fun statedNeeds_agree_andABuildThatPassedItsCheckPassesTheSeeds() {
        // (Setup's "needs about X GB" is the build's own refusal threshold)
        assertEquals(GameBuild.MIN_FREE_BYTES,
            Math.round(io.github.claysong.launchercore.DeviceReadinessChecker.MIN_FREE_STORAGE_GB * 1e9))
        // (the build keeps the library 0.53 GB and the image 0.10 GB: what is left of the build's need covers the seed's)
        val keptAfterBuild = 630_000_000L
        assertTrue(GameBuild.MIN_FREE_BYTES - keptAfterBuild >= PrepareJobService.MIN_SEED_BUILD_FREE_BYTES)
    }

    @Test
    fun lowStorage_isRefusedBeforeAnyWork_andCountsWhatTheBuildAlreadyWrote() {
        val dataDir = File(ctx.cacheDir, "game_space_${System.nanoTime()}").apply { mkdirs() }
        GameBuild.testBuildGameProvider = { _, _, _, _, _, _ -> fail("refused before the build"); 1 }
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ -> fail("refused before the seed"); 1 }
        val free = GameBuild.MIN_FREE_BYTES - 1_000L
        val low = NativePrepareBuilderBackend.runBuild(request(dataDir).copy(availableBytesProvider = { free }))
            as PrepareBuilderBackend.BuildResult.Failed
        assertEquals(NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE, low.errorCode)
        assertEquals(1_000L, low.missingBytes)
        assertEquals(ctx.getString(R.string.prepare_build_err_space, android.text.format.Formatter.formatShortFileSize(ctx, 1_000L)),
            PrepareJobService.formatSeedBuildErrorMessage(ctx, low))

        // (a resume: the objects already written count toward the need)
        File(dataDir, "${GameBuild.WORK_DIRNAME}/obj").mkdirs()
        File(dataDir, "${GameBuild.WORK_DIRNAME}/obj/lifted_1.o").writeBytes(ByteArray(4_096))
        GameBuild.testBuildGameProvider = fakeBuilder()
        NativeBuilderBridge.testBuildSeedProvider = { _, outDir, _, _ ->
            File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(ByteArray(16) { 1 })
            File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(16) { 2 })
            0
        }
        val resumed = NativePrepareBuilderBackend.runBuild(request(dataDir).copy(availableBytesProvider = { free }))
        assertTrue("got $resumed", resumed is PrepareBuilderBackend.BuildResult.Completed)
        dataDir.deleteRecursively()
    }

    @Test
    fun pause_stopsTheBuildBetweenUnits_andErrorsAreNamed() {
        val dataDir = File(ctx.cacheDir, "game_pause_${System.nanoTime()}").apply { mkdirs() }
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ -> fail("no seed while paused"); 1 }
        GameBuild.testBuildGameProvider = fakeBuilder { work ->
            val cancel = File(work, "cancel")
            val until = System.currentTimeMillis() + 5_000L
            while (!cancel.exists() && System.currentTimeMillis() < until) Thread.sleep(10L)
            if (cancel.exists()) GameBuild.RC_CANCEL else 0
        }
        val paused = NativePrepareBuilderBackend.runBuild(request(dataDir, paused = { true }))
        assertTrue("got $paused", paused is PrepareBuilderBackend.BuildResult.Paused)
        assertFalse((paused as PrepareBuilderBackend.BuildResult.Paused).thermal)

        GameBuild.testBuildGameProvider = { _, _, _, _, progress, _ ->
            File(progress).writeText("""{"phase":"done","rc":-7,"error":"lifted_1.o failed (signal: 9 (SIGKILL)): ","code":"compile_failed"}""")
            -7
        }
        val killed = NativePrepareBuilderBackend.runBuild(request(dataDir))
        assertEquals(GameBuild.ERROR_CODE_KILLED, (killed as PrepareBuilderBackend.BuildResult.Failed).errorCode)
        assertEquals(ctx.getString(R.string.prepare_build_err_killed), PrepareJobService.formatSeedBuildErrorMessage(ctx, killed))

        val low = NativePrepareBuilderBackend.runBuild(request(dataDir).copy(availableBytesProvider = { 2_500_000_000L }))
        assertEquals(NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE, (low as PrepareBuilderBackend.BuildResult.Failed).errorCode)
        dataDir.deleteRecursively()
    }

    @Test
    fun aRestartedBuild_keepsItsElapsedTimeFromTheFirstStart_andAnEtaFromTheRateSoFar() {
        val dataDir = File(ctx.cacheDir, "game_restart_${System.nanoTime()}").apply { mkdirs() }
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ -> fail("no seed while paused"); 1 }
        val stop = java.util.concurrent.atomic.AtomicBoolean(false)
        fun waitForCancel(work: File): Int {
            val until = System.currentTimeMillis() + 5_000L
            while (!File(work, "cancel").exists() && System.currentTimeMillis() < until) Thread.sleep(10L)
            return GameBuild.RC_CANCEL
        }
        // (the first start: 272 of 494 units in 25 minutes, then stopped, as a force-stop at 272)
        GameBuild.testBuildGameProvider = { _, work, _, _, progress, _ ->
            File(progress).writeText("""{"phase":"compile","step":4,"steps":6,"done":272,"total":494,"seconds":1500.0}""")
            waitForCancel(File(work))
        }
        val first = NativePrepareBuilderBackend.runBuild(request(dataDir, paused = { stop.get() }).copy(
            onGameProgress = { p, _ -> if (p.done == 272L) stop.set(true) }))
        assertTrue("got $first", first is PrepareBuilderBackend.BuildResult.Paused)

        // (started again: the builder's own clock starts at 0, its unit count goes on from 272)
        stop.set(false)
        var elapsedShown: String? = null
        val etas = mutableListOf<Long>()
        GameBuild.testBuildGameProvider = { _, work, _, _, progress, _ ->
            File(work, "cancel").delete()   // (as the builder does at its start)
            File(progress).writeText("""{"phase":"compile","step":4,"steps":6,"done":273,"total":494,"seconds":60.0}""")
            Thread.sleep(150L)
            val themed = androidx.appcompat.view.ContextThemeWrapper(ctx, R.style.Theme_Claysong_Terracotta)
            val card = io.github.claysong.android.ui.HomeTabBuilder.progressCard(themed, dataDir,
                PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.RUNNING,
                    jobKind = PrepareJobService.JobKind.PREPARE_PACK, done = 273, total = 494, unit = "units",
                    phaseName = "compile", stepId = PrepareSteps.GAME),
                io.github.claysong.android.ui.ClaysongDesignTokens.current)
            elapsedShown = card.findViewWithTag<android.widget.TextView>(
                io.github.claysong.android.ui.HomeTabBuilder.TAG_PREPARE_ELAPSED)?.text?.toString()
            stop.set(true)
            waitForCancel(File(work))
        }
        NativePrepareBuilderBackend.runBuild(request(dataDir, paused = { stop.get() }).copy(
            onGameProgress = { p, eta -> if (p.done == 273L) etas += eta }))

        // (26 min: the 25 before the stop and the 1 since, never the 1 min since the restart)
        assertEquals(ctx.getString(R.string.prepare_elapsed,
            io.github.claysong.android.ui.LauncherUiHelpers.formatDuration(ctx, 1560L)), elapsedShown)
        assertTrue("an ETA at once from the rate so far (1560 s for 273 units), not 'Estimating': $etas",
            etas.isNotEmpty() && etas.all { it in 1_300L..1_600L })
        dataDir.deleteRecursively()
    }

    @Test
    fun aGoneGameFileAndAFullStorage_areSaidWithTheirWayForward() {
        val dataDir = File(ctx.cacheDir, "game_errors_${System.nanoTime()}").apply { mkdirs() }
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ -> 0 }   // (the builder is there; the game build fails)
        fun builderSays(json: String) {
            GameBuild.testBuildGameProvider = { _, _, _, _, progress, _ -> File(progress).writeText(json); -7 }
        }
        builderSays("""{"phase":"done","rc":-7,"error":"the game file could not be read: x","code":"dump_unreadable"}""")
        val gone = NativePrepareBuilderBackend.runBuild(request(dataDir)) as PrepareBuilderBackend.BuildResult.Failed
        assertEquals(GameBuild.ERROR_CODE_DUMP, gone.errorCode)
        assertEquals(ctx.getString(R.string.prepare_build_err_dump), PrepareJobService.formatSeedBuildErrorMessage(ctx, gone))

        builderSays("""{"phase":"done","rc":-7,"error":"The drive is full: no room to write x.o.","code":"disk_full"}""")
        val full = NativePrepareBuilderBackend.runBuild(request(dataDir)) as PrepareBuilderBackend.BuildResult.Failed
        assertEquals(NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE, full.errorCode)

        // (the seed: a full storage from any step is "free some space", not the generic failure)
        GameBuild.testBuildGameProvider = null
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, progress ->
            File(progress).writeText("""{"phase":"done","rc":-2,"error":"The drive is full: no room to write idx.","code":"disk_full"}""")
            -2
        }
        val seedFull = NativePrepareBuilderBackend.runBuild(request(dataDir)) as PrepareBuilderBackend.BuildResult.Failed
        assertEquals(NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE, seedFull.errorCode)
        dataDir.deleteRecursively()
    }

    @Test
    fun diskFullAndLastGameExit_areRecognised() {
        assertTrue(DiskFull.error(java.io.IOException("x", java.io.IOException("write failed: ENOSPC (No space left on device)"))))
        assertTrue(DiskFull.text("lifted_1.o: No space left on device (os error 28)"))
        assertFalse(DiskFull.error(java.io.FileNotFoundException("/sdcard/game.nup: open failed: ENOENT")))
        assertEquals(LastGameExit.Kind.LOW_MEMORY, LastGameExit.classify(android.app.ApplicationExitInfo.REASON_LOW_MEMORY, 0, null))
        assertEquals(LastGameExit.Kind.LOW_MEMORY, LastGameExit.classify(android.app.ApplicationExitInfo.REASON_OTHER, 0, "killed by Heimdall"))
        assertEquals(LastGameExit.Kind.STOPPED, LastGameExit.classify(android.app.ApplicationExitInfo.REASON_CRASH_NATIVE, 11, null))
        assertEquals(LastGameExit.Kind.STOPPED, LastGameExit.classify(android.app.ApplicationExitInfo.REASON_EXIT_SELF, 1, null))
        assertEquals(null, LastGameExit.classify(android.app.ApplicationExitInfo.REASON_EXIT_SELF, 0, null))
        assertEquals(null, LastGameExit.classify(android.app.ApplicationExitInfo.REASON_USER_REQUESTED, 0, null))
    }

    @Test
    fun deviceLostRestartsOncePerWindow() {
        val self = android.app.ApplicationExitInfo.REASON_EXIT_SELF
        val now = 100L * LastGameExit.AUTO_RESTART_WINDOW_MS
        assertTrue(LastGameExit.shouldAutoRestart(self, 3, true, now, 0L))
        assertTrue(LastGameExit.shouldAutoRestart(self, 3, true, now, now - LastGameExit.AUTO_RESTART_WINDOW_MS))
        assertFalse(LastGameExit.shouldAutoRestart(self, 3, true, now, now - LastGameExit.AUTO_RESTART_WINDOW_MS + 1))
        assertFalse(LastGameExit.shouldAutoRestart(self, 3, false, now, 0L))   // (another fatal: status 3 without the line)
        assertFalse(LastGameExit.shouldAutoRestart(self, 0, true, now, 0L))   // (the player quit)
        assertFalse(LastGameExit.shouldAutoRestart(self, 1, true, now, 0L))
        assertFalse(LastGameExit.shouldAutoRestart(android.app.ApplicationExitInfo.REASON_LOW_MEMORY, 3, true, now, 0L))
        assertFalse(LastGameExit.shouldAutoRestart(android.app.ApplicationExitInfo.REASON_SIGNALED, 9, true, now, 0L))
        assertFalse(LastGameExit.shouldAutoRestart(android.app.ApplicationExitInfo.REASON_CRASH_NATIVE, 3, true, now, 0L))
    }

    private fun seedStub() {
        NativeBuilderBridge.testBuildSeedProvider = { _, outDir, _, _ ->
            File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(ByteArray(16) { 1 })
            File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(ByteArray(16) { 2 })
            0
        }
    }

    private fun packMeta(dataDir: File) = JSONObject(File(dataDir, "pack/pack_meta.json").readText())

    @Test
    fun optimizeForThisPhone_isAskedThroughTheWorkFolder_andThePackSaysSo() {
        val dataDir = File(ctx.cacheDir, "game_opt_${System.nanoTime()}").apply { mkdirs() }
        GameBuild.requestOptimize(dataDir, true)
        assertTrue(GameBuild.isOptimizeRequested(dataDir))
        var asked = false
        GameBuild.testBuildGameProvider = { nup, work, out, jobs, progress, tc ->
            asked = File(work, GameBuild.OPTIMIZE_FILENAME).isFile
            fakeBuilder()(nup, work, out, jobs, progress, tc).also {
                File(progress).writeText("""{"phase":"done","rc":0,"library":"x","optimized_for":"cortex-x4","seconds":60.0,"error":null}""")
            }
        }
        seedStub()
        val result = NativePrepareBuilderBackend.runBuild(request(dataDir).copy(optimizeForPhone = true))
        assertTrue("got $result", result is PrepareBuilderBackend.BuildResult.Completed)
        assertTrue("the builder sees <work>/optimize", asked)
        assertTrue(packMeta(dataDir).getBoolean("optimized_for_phone"))
        assertEquals("cortex-x4", packMeta(dataDir).getString("optimized_for"))
        assertEquals(ctx.getString(R.string.build_optimized), GameBuild.optimizationNote(ctx, dataDir))
        GameBuild.requestOptimize(dataDir, false)
        assertFalse(GameBuild.isOptimizeRequested(dataDir))
        dataDir.deleteRecursively()
    }

    @Test
    fun optimizedBuildFails_theNormalBuildRunsAtOnce_andThePackSaysSo() {
        val dataDir = File(ctx.cacheDir, "game_opt_fail_${System.nanoTime()}").apply { mkdirs() }
        GameBuild.requestOptimize(dataDir, true)
        val runs = mutableListOf<Boolean>()
        GameBuild.testBuildGameProvider = { nup, work, out, jobs, progress, tc ->
            val optimized = File(work, GameBuild.OPTIMIZE_FILENAME).isFile
            runs += optimized
            if (optimized) {
                File(progress).writeText("""{"phase":"done","rc":-7,"error":"lifted_1.o failed","code":"compile_failed"}""")
                -7
            } else {
                fakeBuilder()(nup, work, out, jobs, progress, tc)
            }
        }
        seedStub()
        val result = NativePrepareBuilderBackend.runBuild(request(dataDir).copy(optimizeForPhone = true))
        assertTrue("got $result", result is PrepareBuilderBackend.BuildResult.Completed)
        assertEquals("optimized, then the normal build", listOf(true, false), runs)
        assertFalse(packMeta(dataDir).getBoolean("optimized_for_phone"))
        assertTrue(packMeta(dataDir).getString("optimize_failed").contains("compile_failed"))
        assertEquals(ctx.getString(R.string.build_optimize_fallback), GameBuild.optimizationNote(ctx, dataDir))
        dataDir.deleteRecursively()
    }

    @Test
    fun aPausedOptimizedBuild_staysOptimized() {
        val dataDir = File(ctx.cacheDir, "game_opt_pause_${System.nanoTime()}").apply { mkdirs() }
        GameBuild.requestOptimize(dataDir, true)
        NativeBuilderBridge.testBuildSeedProvider = { _, _, _, _ -> fail("no seed while paused"); 1 }
        GameBuild.testBuildGameProvider = { _, _, _, _, progress, _ ->
            File(progress).writeText("""{"phase":"done","rc":-6,"error":"the build was cancelled","code":"cancelled"}""")
            GameBuild.RC_CANCEL
        }
        val paused = NativePrepareBuilderBackend.runBuild(request(dataDir, paused = { true }).copy(optimizeForPhone = true))
        assertTrue("got $paused", paused is PrepareBuilderBackend.BuildResult.Paused)
        assertTrue("no fallback on a pause", GameBuild.isOptimizeRequested(dataDir))
        dataDir.deleteRecursively()
    }

    /**
     * Pause, then Resume while the builder still finishes its running units. The stop it then reports is stale:
     * the build goes on (never "done"/"cancelled" taken as the end of the job), the breadcrumb stays on the game build,
     * and the service stays in the foreground (it was frozen by Android after it dropped out).
     */
    @Test
    fun resumeWhileThePauseWindsDown_goesOnBuilding_inTheForeground() {
        val dataDir = File(ctx.cacheDir, "game_resume_${System.nanoTime()}").apply { mkdirs() }
        // (the service asks StatFs for the free space: 8 GB here)
        org.robolectric.shadows.ShadowStatFs.registerStats(dataDir, 2_000_000, 2_000_000, 2_000_000)
        val runs = java.util.concurrent.atomic.AtomicInteger(0)
        val resumed = java.util.concurrent.CountDownLatch(1)
        val secondRun = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        GameBuild.testBuildGameProvider = { nup, work, out, jobs, progress, tc ->
            val n = runs.incrementAndGet()
            fakeBuilder { w ->
                if (n == 1) {
                    // (the pause's stop seen between units, then Resume before the running units are done)
                    val until = System.currentTimeMillis() + 10_000L
                    while (!File(w, "cancel").exists() && System.currentTimeMillis() < until) Thread.sleep(10L)
                    resumed.await(10, java.util.concurrent.TimeUnit.SECONDS)
                    GameBuild.RC_CANCEL
                } else {
                    secondRun.countDown()
                    release.await(10, java.util.concurrent.TimeUnit.SECONDS)
                    0
                }
            }(nup, work, out, jobs, progress, tc)
        }
        seedStub()
        val prevRunner = PrepareJobService.activeShaderRunner
        PrepareJobService.activeShaderRunner = PrepareJobService.ShaderPrecompileRunner { 0 }
        val controller = org.robolectric.Robolectric.buildService(PrepareJobService::class.java).create()
        val service = controller.get()
        var id = 1
        fun send(action: String) = service.onStartCommand(
            android.content.Intent(action)
                .putExtra(PrepareJobService.EXTRA_DATA_DIR, dataDir.absolutePath)
                .putExtra(PrepareJobService.EXTRA_DUMP_PATH, "/sdcard/game.nup"),
            0,
            id++,
        )
        try {
            send(PrepareJobService.ACTION_START)
            val work = File(dataDir, GameBuild.WORK_DIRNAME)
            val until = System.currentTimeMillis() + 10_000L
            while (PrepareJobService.state.value.phaseName != "compile" && System.currentTimeMillis() < until) Thread.sleep(10L)
            send(PrepareJobService.ACTION_PAUSE)
            while (!File(work, "cancel").exists() && System.currentTimeMillis() < until) Thread.sleep(10L)
            assertTrue("the pause stops the build: ${PrepareJobService.readPersistedState(dataDir)}", File(work, "cancel").exists())

            send(PrepareJobService.ACTION_RESUME)
            val atResume = PrepareJobService.readPersistedState(dataDir)!!
            assertEquals(PrepareJobService.JobStatus.RUNNING, atResume.status)
            assertEquals("the breadcrumb stays on the game build", 0, PrepareSteps.currentIndex(atResume))
            resumed.countDown()

            assertTrue("the build goes on after the stale stop", secondRun.await(10, java.util.concurrent.TimeUnit.SECONDS))
            assertFalse("still in the foreground", org.robolectric.Shadows.shadowOf(service).isForegroundStopped)
            assertFalse("not installed from a cancelled build", GameBuild.isInstalled(dataDir, service.filesDir))
        } finally {
            resumed.countDown()
            release.countDown()
            val end = System.currentTimeMillis() + 10_000L
            while (PrepareJobService.readPersistedState(dataDir)?.status == PrepareJobService.JobStatus.RUNNING &&
                System.currentTimeMillis() < end
            ) Thread.sleep(20L)
            controller.destroy()
            PrepareJobService.activeShaderRunner = prevRunner
            dataDir.deleteRecursively()
        }
        assertEquals(2, runs.get())
    }

    @Test
    fun breadcrumb_gameStepFirst_thenSeed_thenTheEnginesSix() {
        val game = PrepareJobService.PersistedJobState(jobKind = PrepareJobService.JobKind.PREPARE_PACK, stepId = PrepareSteps.GAME)
        assertEquals(0, PrepareSteps.currentIndex(game))
        assertEquals(1, PrepareSteps.currentIndex(game.copy(stepId = "")))
        assertEquals(4, PrepareSteps.currentIndex(PrepareJobService.PersistedJobState(stepIdx = 4, stepTotal = 6)))
        assertEquals(R.string.prepare_step_game, PrepareSteps.labelRes(PrepareSteps.GAME))
    }

    /** No shipped profile, no optimized build: not by default and not from a choice stored by another build. */
    @Test
    fun optimizeForPhone_isOnOnlyWithAShippedProfile() {
        val settings = io.github.claysong.android.settings.ClaysongSettingsStore(ctx)
        assertEquals(BuildConfig.SHIPS_PHONE_PROFILE, settings.optimizeForPhone)
        settings.optimizeForPhone = true
        assertEquals(BuildConfig.SHIPS_PHONE_PROFILE, settings.optimizeForPhone)
    }
}
