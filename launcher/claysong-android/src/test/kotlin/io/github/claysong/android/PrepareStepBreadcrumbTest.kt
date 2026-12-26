// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.appcompat.view.ContextThemeWrapper
import io.github.claysong.android.prepare.GameBuild
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.PrepareSteps
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.GameStatus
import io.github.claysong.android.ui.HomeTabBuilder
import io.github.claysong.android.ui.HomeTabCallbacks
import io.github.claysong.android.ui.LauncherUiHelpers
import io.github.claysong.android.ui.SetupWizardCallbacks
import io.github.claysong.android.ui.SetupWizardTabBuilder
import io.github.claysong.launchercore.PrepareCoordinator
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

/** The PREPARING card's step breadcrumb, from the engine's prepare_status.json (step_id) to the Home card. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PrepareStepBreadcrumbTest {
    private val ctx = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
    private val nowMs = 1_750_000_000_000L

    private val callbacks = object : HomeTabCallbacks {
        override fun onPlayClicked() {}
        override fun onPresetSelected(tier: PresetCatalog.PresetTier) {}
        override fun onBackupSavesClicked() {}
        override fun onImportPcSaveClicked() {}
        override fun onClearCachesClicked() {}
        override fun onShareDiagnosticsClicked() {}
        override fun onOpenSetupWizardClicked() {}
        override fun onOpenUpdatesClicked() {}
        override fun onOpenRecompiaCardClicked() {}
    }

    /** The job state the Home card gets while :prepare runs and the engine writes [statusJson]. */
    private fun reconciled(dataDir: File, statusJson: String): PrepareJobService.PersistedJobState {
        File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
            .resolve(ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(statusJson)
        PrepareJobService.writePersistedState(
            dataDir,
            PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                phase = PrepareCoordinator.State.PRECOMPILING.name,
                updatedAtMs = nowMs - 5_000L,
                lastProgressUpdatedMs = nowMs - 5_000L,
                pid = 4242,
                phaseName = "scanning",
            ),
        )
        return PrepareJobService.reconcileLivenessAndState(ctx, dataDir, nowMs = nowMs, isPidAliveOverride = { true })!!
    }

    private fun home(dataDir: File, state: PrepareJobService.PersistedJobState): View = HomeTabBuilder.build(
        context = ctx,
        settings = ClaysongSettingsStore(ctx).apply { onboardingComplete = true },
        dataDir = dataDir,
        updateBadgeText = "",
        callbacks = callbacks,
        gameStatus = GameStatus.PREPARING,
        prepareJobState = state,
        nowMs = nowMs,
    )

    private fun texts(view: View): List<String> = buildList {
        if (view is TextView) view.text?.toString()?.takeIf { it.isNotBlank() }?.let { add(it) }
        if (view is ViewGroup) for (i in 0 until view.childCount) addAll(texts(view.getChildAt(i)))
    }

    private fun status(extra: String, done: Int, total: Int, phase: String = "translating") = """
        {"schema": 1, "phase": "$phase", $extra "done": $done, "total": $total, "unit": "programs",
         "cache_key": "0123456789abcdef", "rc": -1, "error": "", "updated_ms": $nowMs}
    """.trimIndent()

    @Test
    fun statusWithStepIdsRendersTheBreadcrumbAndTheStepsOwnPercent() {
        val dataDir = File(ctx.cacheDir, "steps_${System.nanoTime()}").apply { mkdirs() }
        val state = reconciled(dataDir, status("\"step_id\": \"libraries\", \"step_idx\": 4, \"step_total\": 6,", 250, 1000))
        assertEquals("libraries", state.stepId)
        assertEquals(4, state.stepIdx)

        val view = home(dataDir, state)
        val all = texts(view)
        val name = ctx.getString(R.string.prepare_step_libraries)
        assertTrue(all.contains(ctx.getString(R.string.prepare_step_counter, 5, 7)))
        assertTrue("the step's name is the title", all.contains(name))
        assertTrue("its own done/total and percent", all.any { it.startsWith(name) && it.contains("250") && it.contains("1,000") && it.contains("25%") })
        assertEquals(25, view.findViewWithTag<ProgressBar>(HomeTabBuilder.TAG_PREPARE_PROGRESS_BAR)!!.progress)

        val steps = view.findViewWithTag<LinearLayout>(HomeTabBuilder.TAG_PREPARE_STEPS)
        assertNotNull(steps)
        assertEquals(1 + PrepareSteps.IDS.size, steps!!.childCount)
        val rows = (1..PrepareSteps.IDS.size).map { steps.getChildAt(it) as TextView }
        assertEquals(
            ctx.getString(R.string.prepare_step_cd, 5, 7, name, ctx.getString(R.string.prepare_step_state_current)),
            rows[4].contentDescription,
        )
        assertEquals("Step 5 of 7, Building graphics libraries, in progress", rows[4].contentDescription)
        assertTrue(rows[0].text.startsWith("✓") && rows[0].text.contains(ctx.getString(R.string.prepare_step_game)))
        assertTrue(rows[1].text.startsWith("✓") && rows[1].text.contains(ctx.getString(R.string.prepare_phase_reading_game)))
        assertTrue(rows[1].contentDescription.endsWith(ctx.getString(R.string.prepare_step_state_done)))
        assertTrue(rows[4].text.startsWith("●"))
        assertTrue(rows[6].text.startsWith("○") && rows[6].contentDescription.endsWith(ctx.getString(R.string.prepare_step_state_upcoming)))
        assertNull("no overall ETA without measured steps", view.findViewWithTag<TextView>(HomeTabBuilder.TAG_PREPARE_OVERALL_ETA))
        dataDir.deleteRecursively()
    }

    @Test
    fun oldStatusWithoutStepIdStillRenders() {
        val dataDir = File(ctx.cacheDir, "steps_old_${System.nanoTime()}").apply { mkdirs() }
        val state = reconciled(dataDir, status("\"step_idx\": 2, \"step_total\": 4,", 420, 1000))
        assertEquals("", state.stepId)
        val view = home(dataDir, state)
        val all = texts(view)
        assertNull(view.findViewWithTag<View>(HomeTabBuilder.TAG_PREPARE_STEPS))
        assertTrue(all.contains(ctx.getString(R.string.prepare_phase_translating)))
        assertTrue(all.any { it.contains("420") && it.contains("1,000") && it.contains("42%") })
        assertFalse(all.any { it.contains(ctx.getString(R.string.prepare_step_counter, 2, 4)) })
        dataDir.deleteRecursively()
    }

    @Test
    fun seedBuildIsStepTwoAfterTheGameBuildAndMeasuredStepsGiveTheOverallEta() {
        val dataDir = File(ctx.cacheDir, "steps_seed_${System.nanoTime()}").apply { mkdirs() }
        val seed = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.PREPARE_PACK,
            done = 10,
            total = 100,
            phaseName = "index",
            updatedAtMs = nowMs,
            lastProgressUpdatedMs = nowMs,
        )
        assertTrue(texts(home(dataDir, seed)).contains(ctx.getString(R.string.prepare_step_counter, 2, 7)))
        assertTrue(texts(home(dataDir, seed.copy(stepId = PrepareSteps.GAME))).contains(ctx.getString(R.string.prepare_step_counter, 1, 7)))

        // (the steps timed as the monitor sees them: variants passed between two polls counts as 0)
        val timer = PrepareSteps.Timer(dataDir)
        timer.observe("translate", false, 0L)
        timer.observe("libraries", false, 60_000L)
        timer.observe("pipelines", false, 120_000L)
        timer.observe("finish", false, 300_000L)
        timer.observe("finish", true, 330_000L)
        assertEquals(mapOf("translate" to 60_000L, "variants" to 0L, "libraries" to 60_000L, "pipelines" to 180_000L, "finish" to 30_000L),
            PrepareSteps.durations(dataDir))
        assertEquals(100L + 0L + 60L + 180L + 30L, PrepareSteps.overallEtaSeconds(dataDir, "translate", 100L))
        assertEquals(-1L, PrepareSteps.overallEtaSeconds(dataDir, "translate", -1L))

        val state = reconciled(dataDir, status("\"step_id\": \"pipelines\", \"step_idx\": 5, \"step_total\": 6,", 10, 100, "precompiling"))
        val overall = home(dataDir, state.copy(etaSeconds = 600L, overallEtaSeconds = PrepareSteps.overallEtaSeconds(dataDir, "pipelines", 600L)))
            .findViewWithTag<TextView>(HomeTabBuilder.TAG_PREPARE_OVERALL_ETA)
        assertNotNull(overall)
        assertEquals(ctx.getString(R.string.prepare_eta_overall, PrepareJobService.formatEtaRemaining(ctx, 630L)), overall!!.text.toString())
        dataDir.deleteRecursively()
    }

    @Test
    fun wizardBuildStepNeverAsksTheEngineForTheCacheKey() {
        // (the main thread: the report comes from the activity's background refresh; an interrupted run stays shown
        // until that report says the cache is ready)
        val dataDir = File(ctx.cacheDir, "steps_nokey_${System.nanoTime()}").apply { mkdirs() }
        var queries = 0
        EngineApiBridge.testCacheKeyProvider = { queries++; null }
        try {
            val interrupted = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.INTERRUPTED,
                jobKind = PrepareJobService.JobKind.SHADERS,
                phase = PrepareCoordinator.State.BUILDING.name,
            )
            SetupWizardTabBuilder.build(
                context = ctx, settings = ClaysongSettingsStore(ctx), dataDir = dataDir,
                currentStep = SetupWizardTabBuilder.STEP_BUILD, lastVerification = null,
                callbacks = object : SetupWizardCallbacks {
                    override fun onPickNupFileClicked() {}
                    override fun onPickDumpFolderClicked() {}
                    override fun onImportPreparedPackClicked() {}
                    override fun onCompleteOnboardingClicked() {}
                    override fun onStepChanged(stepIndex: Int) {}
                },
                prepareJobState = interrupted,
            )
            assertEquals(0, queries)
            assertEquals(interrupted, SetupWizardTabBuilder.shownJob(null, interrupted))
        } finally {
            EngineApiBridge.testCacheKeyProvider = null
            dataDir.deleteRecursively()
        }
    }

    @Test
    fun wizardBuildStepShowsTheRunningGameBuildInsteadOfItsChoices() {
        val dataDir = File(ctx.cacheDir, "steps_wizard_${System.nanoTime()}").apply { mkdirs() }
        File(dataDir, GameBuild.WORK_DIRNAME).apply { mkdirs() }.resolve(GameBuild.PROGRESS_FILENAME)
            .writeText("""{"done":10,"phase":"compile","seconds":65.9,"step":4,"steps":6,"total":494}""")
        val wizardCallbacks = object : SetupWizardCallbacks {
            override fun onPickNupFileClicked() {}
            override fun onPickDumpFolderClicked() {}
            override fun onImportPreparedPackClicked() {}
            override fun onCompleteOnboardingClicked() {}
            override fun onStepChanged(stepIndex: Int) {}
        }
        // (as :prepare persists it: the UI process's own PrepareJobService.state stays IDLE)
        val running = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.PREPARE_PACK,
            phase = PrepareCoordinator.State.BUILDING.name,
            done = 10,
            total = 494,
            unit = "units",
            phaseName = "compile",
            stepId = PrepareSteps.GAME,
            updatedAtMs = nowMs,
            lastProgressUpdatedMs = nowMs,
        )
        fun wizard(state: PrepareJobService.PersistedJobState) = texts(SetupWizardTabBuilder.build(
            context = ctx,
            settings = ClaysongSettingsStore(ctx),
            dataDir = dataDir,
            currentStep = SetupWizardTabBuilder.STEP_BUILD,
            lastVerification = null,
            callbacks = wizardCallbacks,
            prepareJobState = state,
        ))
        val all = wizard(running)
        assertTrue(all.contains(ctx.getString(R.string.prepare_step_counter, 1, 7)))
        assertTrue(all.any { it.startsWith(ctx.getString(R.string.prepare_game_part_compile)) && it.contains("494") })
        assertTrue(all.contains(ctx.getString(R.string.prepare_elapsed, ctx.getString(R.string.time_minutes, 1))))
        assertTrue(all.contains(ctx.getString(R.string.setup_build_pause)))
        assertFalse("no Start while it runs", all.contains(ctx.getString(R.string.setup_build_start)))
        assertFalse("one numbering", all.any { it.equals(ctx.getString(R.string.setup_step_of, 4, 4), ignoreCase = true) })

        // (a pause keeps the game build's phase but not its id: still step 1, with Resume)
        val paused = wizard(running.copy(status = PrepareJobService.JobStatus.PAUSED_USER, stepId = ""))
        assertTrue(paused.contains(ctx.getString(R.string.prepare_step_counter, 1, 7)))
        assertTrue(paused.contains(ctx.getString(R.string.setup_build_resume)))
        dataDir.deleteRecursively()
    }

    @Test
    fun progressTickUpdatesTheHomeCardInPlaceWithTwoReservedLines() {
        val dataDir = File(ctx.cacheDir, "steps_tick_${System.nanoTime()}").apply { mkdirs() }
        val tags = setOf<Any?>(HomeTabBuilder.TAG_PREPARE_CARD, HomeTabBuilder.TAG_STATUS_PILLS_GROUP)
        val step = "\"step_id\": \"libraries\", \"step_idx\": 4, \"step_total\": 6,"
        val old = home(dataDir, reconciled(dataDir, status(step, 250, 1000)))
        val oldBar = old.findViewWithTag<ProgressBar>(HomeTabBuilder.TAG_PREPARE_PROGRESS_BAR)!!
        val tick = home(dataDir, reconciled(dataDir, status(step, 260, 1000)))
        assertTrue(LauncherUiHelpers.syncInPlace(old, tick, tags))
        assertEquals(26, oldBar.progress)
        assertTrue(texts(old).any { it.contains("260") && it.contains("26%") })
        val card = old.findViewWithTag<ViewGroup>(HomeTabBuilder.TAG_PREPARE_CARD)!!
        assertTrue((0 until card.childCount).map { card.getChildAt(it) }.any { it is TextView && it.minLines == 2 && it.text.contains("260") })
        // (outside the live parts the page must be the same: a different status is a rebuild)
        val failed = HomeTabBuilder.build(
            context = ctx, settings = ClaysongSettingsStore(ctx).apply { onboardingComplete = true }, dataDir = dataDir,
            updateBadgeText = "", callbacks = callbacks, gameStatus = GameStatus.FAILED,
            prepareJobState = reconciled(dataDir, status(step, 260, 1000)), nowMs = nowMs,
        )
        assertFalse(LauncherUiHelpers.syncInPlace(old, failed, tags))
        dataDir.deleteRecursively()
    }
}
