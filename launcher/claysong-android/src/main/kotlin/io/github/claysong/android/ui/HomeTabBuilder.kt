// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.content.Context
import android.content.res.ColorStateList
import android.os.Build
import android.os.Environment
import android.view.Gravity
import android.view.InputDevice
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import com.google.android.material.chip.ChipGroup
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.prepare.GameBuild
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.PrepareSteps
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.family.CrossInstallSnapshot
import io.github.claysong.family.CrossInstallState
import io.github.claysong.launchercore.DeviceReadinessChecker
import io.github.claysong.launchercore.PrepareCoordinator
import io.github.claysong.launchercore.TouchControllerModel
import java.io.File
import java.text.DateFormat
import java.util.Date

/**
 * Callbacks from the Home page back to [MainLauncherActivity].
 */
interface HomeTabCallbacks {
    fun onPlayClicked()
    fun onPresetSelected(tier: PresetCatalog.PresetTier)
    fun onBackupSavesClicked()
    fun onImportPcSaveClicked()
    fun onClearCachesClicked()
    fun onShareDiagnosticsClicked()
    fun onOpenSetupWizardClicked()
    fun onOpenUpdatesClicked()
    fun onOpenRecompiaCardClicked()
    fun onOpenSetupStep(step: Int) {}
    fun onOpenSettings() {}
    fun onOpenSaves() {}
    fun onTouchControlsChanged(enabled: Boolean) {}
    fun onFinishPreparingClicked() {}
    fun onViewPrepareProgressClicked() {}
    fun onPausePreparingClicked() {}
    fun onCancelPreparingClicked() {}
    fun onResumePreparingClicked() {}
    fun onRetryPreparingClicked() {}
    fun onGrantPermissionClicked() {}
    /** The game was closed for memory: the lower texture memory cap, then Home again. */
    fun onUseLessMemoryClicked() {}
    /** The game library could not start: remove it, so Home offers the build again. */
    fun onRebuildGameClicked() {}
}

/**
 * Canonical Recompia-pattern readiness state behind Home's status pill and primary CTA.
 * Never returns [READY] without strict pre-play shader/pipeline cache readiness, even on `localDev`.
 */
enum class GameStatus {
    NO_PERMISSION,
    DUMP_MISSING,
    NEEDS_BUILD,
    NEEDS_REBUILD,
    NEEDS_PREPARE,
    PREPARING,
    PAUSED_THERMAL,
    PAUSED,
    FAILED,
    READY;

    companion object {
        val ACTIVE_PHASES = setOf(
            PrepareCoordinator.State.VERIFYING,
            PrepareCoordinator.State.EXTRACTING,
            PrepareCoordinator.State.BUILDING,
            PrepareCoordinator.State.PRECOMPILING
        )
        val PAUSED_PHASES = setOf(
            PrepareCoordinator.State.PAUSED_THERMAL,
            PrepareCoordinator.State.PAUSED_USER
        )

        /**
         * Deterministic priority order mirroring Recompia `AppViewModel.statusOf()`:
         * 1. `!hasStoragePermission` -> [NO_PERMISSION]
         * 2. active prepare job running -> [PREPARING] (or [PAUSED_THERMAL] / [PAUSED] if paused)
         * 3. `!hasGameLibrary` -> [DUMP_MISSING] / [NEEDS_BUILD]
         * 4. `libraryStale` -> [NEEDS_REBUILD]
         * 5. interrupted prepare job (not ready) -> [PAUSED]
         * 6. last prepare failed -> [FAILED]
         * 7. `!prePlayReady` -> [NEEDS_PREPARE]
         * 8. else -> [READY]
         */
        fun resolveStatus(
            hasStoragePermission: Boolean = true,
            hasGameLibrary: Boolean,
            hasDump: Boolean = false,
            libraryStale: Boolean = false,
            prePlayReady: Boolean = false,
            missingShaderSeed: Boolean = false,
            jobState: PrepareJobService.PersistedJobState? = null,
            inProcessPhase: PrepareCoordinator.State = PrepareCoordinator.State.IDLE,
        ): GameStatus {
            if (!hasStoragePermission) return NO_PERMISSION

            val jobStatus = jobState?.status
            if (jobStatus == PrepareJobService.JobStatus.RUNNING ||
                jobStatus == PrepareJobService.JobStatus.CANCELLING ||
                inProcessPhase in ACTIVE_PHASES
            ) {
                return PREPARING
            }
            if (jobStatus == PrepareJobService.JobStatus.PAUSED_THERMAL ||
                inProcessPhase == PrepareCoordinator.State.PAUSED_THERMAL
            ) {
                return PAUSED_THERMAL
            }
            if (jobStatus == PrepareJobService.JobStatus.PAUSED_USER ||
                inProcessPhase == PrepareCoordinator.State.PAUSED_USER
            ) {
                return PAUSED
            }

            if (!hasGameLibrary) {
                return if (hasDump) NEEDS_BUILD else DUMP_MISSING
            }
            if (libraryStale) {
                return NEEDS_REBUILD
            }
            if (!prePlayReady && missingShaderSeed) {
                return NEEDS_REBUILD
            }
            if (jobStatus == PrepareJobService.JobStatus.INTERRUPTED && !prePlayReady) {
                return PAUSED
            }
            if (jobStatus == PrepareJobService.JobStatus.FAILED ||
                inProcessPhase == PrepareCoordinator.State.FAILED
            ) {
                return FAILED
            }
            if (!prePlayReady) {
                return NEEDS_PREPARE
            }
            return READY
        }

        internal var testAllFilesAccessOverride: Boolean? = null

        /** Tests only: the localDev APK bundles the game library, so "nothing set up" needs this set to false there. */
        internal var testLocalDevBundledOverride: Boolean? = null

        fun hasAllFilesAccess(): Boolean =
            testAllFilesAccessOverride
                ?: (Build.VERSION.SDK_INT < Build.VERSION_CODES.R ||
                    runCatching { Environment.isExternalStorageManager() }.getOrDefault(false))

        fun hasInstalledGameLibrary(
            dataDir: File,
            isLocalDevBundled: Boolean = testLocalDevBundledOverride ?: BuildConfig.IS_LOCAL_DEV_BUNDLED,
            internalFilesDir: File? = null,
        ): Boolean = isLocalDevBundled || (PackImporter.resolveInstalledGameLib(dataDir, internalFilesDir) != null &&
            File(dataDir, PackImporter.GAME_IMAGE_FILENAME).isFile)   // (the library and the game image both: Play needs both)

        fun hasValidDumpPath(settings: ClaysongSettingsStore): Boolean =
            settings.dumpPath.isNotBlank() && File(settings.dumpPath).exists()

        fun resolve(
            settings: ClaysongSettingsStore,
            dataDir: File,
            hasStoragePermission: Boolean = true,
            libraryStale: Boolean = false,
            prePlayReady: Boolean = false,
            missingShaderSeed: Boolean = !prePlayReady && !ShaderCacheManager.hasShaderSeed(dataDir),
            jobState: PrepareJobService.PersistedJobState? = PrepareJobService.readPersistedState(dataDir),
            internalFilesDir: File? = null,
        ): GameStatus = resolveStatus(
            hasStoragePermission = hasStoragePermission,
            hasGameLibrary = hasInstalledGameLibrary(dataDir, internalFilesDir = internalFilesDir),
            hasDump = hasValidDumpPath(settings),
            libraryStale = libraryStale,
            prePlayReady = prePlayReady,
            missingShaderSeed = missingShaderSeed,
            jobState = jobState,
            inProcessPhase = PrepareJobService.state.value.phase,
        )
    }
}

/**
 * Builds Home: wordmark, status pills, one state-driven main action, then the Recompia card, controls, quick settings and the
 * menu. Two panes at 600 dp and wider.
 */
object HomeTabBuilder {

    private val H = LauncherUiHelpers

    const val TAG_PREPARE_PROGRESS_BAR = "home_prepare_progress_bar"
    const val TAG_PREPARE_QUIET_INDICATOR = "home_prepare_quiet_indicator"
    const val TAG_PREPARE_STEPS = "home_prepare_steps"
    const val TAG_PREPARE_OVERALL_ETA = "home_prepare_overall_eta"
    const val TAG_PREPARE_ETA_SLOT = "home_prepare_eta_slot"
    const val TAG_PREPARE_CARD = "home_prepare_card"
    const val TAG_PREPARE_ELAPSED = "home_prepare_elapsed"
    const val TAG_FAILED_DETAILS_TOGGLE = "home_failed_details_toggle"
    const val TAG_FAILED_DETAILS_TEXT = "home_failed_details_text"
    const val TAG_STATUS_PILLS_GROUP = "home_status_pills_group"
    /** The texture memory cap the low-memory banner sets (the lowest choice in Settings). */
    const val LOW_MEMORY_TEX_CAP_MB = 640

    fun resolveStatus(
        hasStoragePermission: Boolean = true,
        hasGameLibrary: Boolean,
        hasDump: Boolean = false,
        libraryStale: Boolean = false,
        prePlayReady: Boolean = false,
        missingShaderSeed: Boolean = false,
        jobState: PrepareJobService.PersistedJobState? = null,
        inProcessPhase: PrepareCoordinator.State = PrepareCoordinator.State.IDLE,
    ): GameStatus = GameStatus.resolveStatus(
        hasStoragePermission = hasStoragePermission,
        hasGameLibrary = hasGameLibrary,
        hasDump = hasDump,
        libraryStale = libraryStale,
        prePlayReady = prePlayReady,
        missingShaderSeed = missingShaderSeed,
        jobState = jobState,
        inProcessPhase = inProcessPhase,
    )

    fun build(
        context: Context,
        settings: ClaysongSettingsStore,
        dataDir: File,
        updateBadgeText: String,
        callbacks: HomeTabCallbacks,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        recompiaSnapshot: CrossInstallSnapshot = CrossInstallSnapshot(state = CrossInstallState.NOT_INSTALLED),
        backupCount: Int = -1,
        gameStatus: GameStatus? = null,
        prePlayCheck: ShaderCacheManager.PrePlayCacheCheck? = null,
        prepareJobState: PrepareJobService.PersistedJobState? = null,
        nowMs: Long = System.currentTimeMillis(),
    ): View {
        val effectiveJobState = prepareJobState ?: PrepareJobService.readPersistedState(dataDir)
        val status = gameStatus ?: GameStatus.resolve(
            settings = settings,
            dataDir = dataDir,
            prePlayReady = prePlayCheck?.ready == true,
            missingShaderSeed = prePlayCheck?.missingShaderSeed ?: !ShaderCacheManager.hasShaderSeed(dataDir),
            jobState = effectiveJobState,
            internalFilesDir = context.filesDir,
        )
        val (_, report) = H.probeDeviceReadiness(context, dataDir)
        val wide = H.isWide(context)

        val hero: LinearLayout.() -> Unit = {
            buildHero(
                context = context,
                root = this,
                settings = settings,
                dataDir = dataDir,
                status = status,
                prePlayCheck = prePlayCheck,
                jobState = effectiveJobState,
                report = report,
                callbacks = callbacks,
                palette = palette,
                wide = wide,
                nowMs = nowMs,
            )
        }
        val more: LinearLayout.() -> Unit = {
            buildMore(context, this, settings, status, updateBadgeText, callbacks, palette, recompiaSnapshot, backupCount)
        }

        if (!wide) {
            return H.page(context, header = null, maxWidthDp = 640) {
                hero()
                addView(H.spacer(context, 8))
                more()
            }
        }
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
            setPadding(H.dp(context, 16), 0, H.dp(context, 16), 0)
        }
        fun pane(weight: Float, tagged: Boolean, centre: Boolean, content: LinearLayout.() -> Unit) = ScrollView(context).apply {
            isFillViewport = true
            isVerticalScrollBarEnabled = false
            if (tagged) tag = LauncherUiHelpers.PAGE_SCROLL_TAG
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, weight)
            addView(FrameLayout(context).apply {
                addView(MaxWidthColumn(context, H.dp(context, 560)).apply {
                    if (tagged) tag = LauncherUiHelpers.PAGE_COLUMN_TAG
                    gravity = if (centre) Gravity.CENTER_VERTICAL else Gravity.TOP
                    setPadding(H.dp(context, 16), H.dp(context, 12), H.dp(context, 16), H.dp(context, 24))
                    content()
                }, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT, Gravity.CENTER_HORIZONTAL))
            })
        }
        row.addView(pane(1f, tagged = true, centre = true, content = hero))
        row.addView(pane(1f, tagged = false, centre = false, content = more))
        return row
    }

    private fun buildHero(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        dataDir: File,
        status: GameStatus,
        prePlayCheck: ShaderCacheManager.PrePlayCacheCheck?,
        jobState: PrepareJobService.PersistedJobState?,
        report: DeviceReadinessChecker.ReadinessReport,
        callbacks: HomeTabCallbacks,
        palette: ClaysongUiPalette,
        wide: Boolean,
        nowMs: Long = System.currentTimeMillis(),
    ) {
        val crashMarker = File(dataDir, "claysong_crash.txt")
        val lastExit = io.github.claysong.android.LastGameExit.pending(context)
        if (crashMarker.exists() || lastExit == io.github.claysong.android.LastGameExit.Kind.STOPPED) {
            root.addView(H.banner(
                context, StatusTone.WARN, context.getString(R.string.home_crash_body), palette,
                title = context.getString(R.string.home_crash_title),
                actionLabel = context.getString(R.string.action_share_diagnostics)
            ) {
                io.github.claysong.android.LastGameExit.markSeen(context)
                callbacks.onShareDiagnosticsClicked()
            })
        }
        if (lastExit == io.github.claysong.android.LastGameExit.Kind.LOW_MEMORY) {
            // (lmkd or Samsung's killer closed the game: said once, with the lower-memory option)
            root.addView(H.banner(
                context, StatusTone.WARN, context.getString(R.string.home_lowmem_body), palette,
                title = context.getString(R.string.home_lowmem_title),
                actionLabel = context.getString(
                    if (settings.texHardCapMb == LOW_MEMORY_TEX_CAP_MB) R.string.action_close else R.string.home_lowmem_action
                )
            ) { callbacks.onUseLessMemoryClicked() })
        }
        if (status == GameStatus.READY) {
            context.filesDir?.let { io.github.claysong.android.GameLaunchError.read(it) }?.let { why ->
                root.addView(H.banner(
                    context, StatusTone.DANGER, context.getString(R.string.home_launch_error_body), palette,
                    title = context.getString(R.string.home_launch_error_title),
                    detail = why,
                    actionLabel = context.getString(R.string.home_action_rebuild)
                ) { callbacks.onRebuildGameClicked() })
            }
        }

        root.addView(H.spacer(context, if (wide) 8 else 40))
        root.addView(ImageView(context).apply {
            setImageResource(R.drawable.claysong_full_logo)
            adjustViewBounds = true
            maxHeight = H.dp(context, if (wide) 132 else 120)
            scaleType = ImageView.ScaleType.FIT_START
            contentDescription = context.getString(R.string.app_name)
            androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT)
        })
        root.addView(H.spacer(context, 16))

        // Status pills: hidden (GONE) for READY per PREPARE_UX_SPEC Section 2; shown for all other states.
        val pills = ChipGroup(context).apply {
            tag = TAG_STATUS_PILLS_GROUP
            chipSpacingHorizontal = H.dp(context, 8)
            chipSpacingVertical = H.dp(context, 8)
        }
        val pillPair = statusPillOrNull(context, status, jobState)
        if (pillPair != null) {
            pills.addView(H.statusPill(context, pillPair.first, pillPair.second, palette), wrap())
        }
        // (the device pill says only whether the game can run here: none while it can, warnings included; the phone step
        // lists the warnings)
        // (free space is not the phone's: the build and the prepare check it themselves and say so, so a full disk shows
        // no "cannot run here" pill; the phone step still lists it)
        val blockId = report.checks.firstOrNull {
            it.severity == DeviceReadinessChecker.CheckSeverity.BLOCK && it.id != "storage"
        }?.id
        when (report.overallStatus) {
            DeviceReadinessChecker.OverallStatus.BLOCKED -> if (blockId != null) {
                // (the pill names the check that blocks: the game either can run on this phone or the player sees why not)
                val label = when (blockId) {
                    "ram" -> R.string.home_device_blocked_ram
                    "gpu" -> R.string.home_device_blocked_gpu
                    "api" -> R.string.home_device_blocked_api
                    "abi" -> R.string.home_device_blocked_abi
                    else -> R.string.home_device_blocked
                }
                pills.addView(devicePill(context, label, StatusTone.DANGER, palette, callbacks), wrap())
            }
            DeviceReadinessChecker.OverallStatus.READY, DeviceReadinessChecker.OverallStatus.READY_WITH_WARNINGS -> Unit
        }
        if (pills.childCount == 0) {
            pills.visibility = View.GONE
        }
        root.addView(pills)
        root.addView(H.spacer(context, 20))

        when (status) {
            GameStatus.READY -> {
                // Spec Section 2: READY -> pill GONE, main text/progress block GONE, single Play button.
                root.addView(H.heroPlayButton(context, context.getString(R.string.action_play), palette, R.drawable.ic_cs_play) {
                    callbacks.onPlayClicked()
                }.apply {
                    contentDescription = context.getString(R.string.cd_play_button)
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                    id = R.id.home_main_action
                })
            }
            GameStatus.PREPARING -> {
                // Spec Sections 2 & 3: Progress block + Pause & Cancel buttons on Home card.
                root.addView(progressCard(context, dataDir, jobState, palette, nowMs))

                // Pause + Cancel buttons
                root.addView(LinearLayout(context).apply {
                    orientation = LinearLayout.HORIZONTAL
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                    addView(H.button(context, context.getString(R.string.preplay_action_pause), ButtonKind.SECONDARY, palette) {
                        callbacks.onPausePreparingClicked()
                    }.apply {
                        id = R.id.home_main_action
                        layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                            marginEnd = H.dp(context, 8)
                        }
                    })
                    addView(H.button(context, context.getString(R.string.preplay_action_cancel), ButtonKind.QUIET, palette) {
                        callbacks.onCancelPreparingClicked()
                    }.apply {
                        layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                    })
                })
            }
            GameStatus.PAUSED_THERMAL -> {
                // Spec Section 2: PAUSED_THERMAL -> preplay_status_paused_thermal, Cancel button only.
                pausedProgress(context, root, dataDir, jobState, palette, nowMs)
                root.addView(H.text(context, context.getString(R.string.preplay_status_paused_thermal), TextStyle.BODY_SMALL, palette.textSecondary).apply {
                    setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
                })
                root.addView(H.spacer(context, 16))
                root.addView(H.button(context, context.getString(R.string.preplay_action_cancel), ButtonKind.SECONDARY, palette) {
                    callbacks.onCancelPreparingClicked()
                }.apply {
                    id = R.id.home_main_action
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                })
            }
            GameStatus.PAUSED -> {
                // Spec Section 2: PAUSED / INTERRUPTED -> preplay_status_interrupted, Continue setup + Cancel buttons.
                pausedProgress(context, root, dataDir, jobState, palette, nowMs)
                val pausedText = if ((jobState?.cutShort ?: 0) > 0) R.string.preplay_status_cut_short else R.string.preplay_status_interrupted
                root.addView(H.text(context, context.getString(pausedText), TextStyle.BODY_SMALL, palette.textSecondary).apply {
                    setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
                })
                root.addView(H.spacer(context, 16))
                root.addView(LinearLayout(context).apply {
                    orientation = LinearLayout.HORIZONTAL
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                    addView(H.button(context, context.getString(R.string.home_action_resume_preparing), ButtonKind.PRIMARY, palette, R.drawable.ic_auto_awesome_rounded) {
                        callbacks.onResumePreparingClicked()
                    }.apply {
                        id = R.id.home_main_action
                        layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                            marginEnd = H.dp(context, 8)
                        }
                    })
                    addView(H.button(context, context.getString(R.string.preplay_action_cancel), ButtonKind.SECONDARY, palette) {
                        callbacks.onCancelPreparingClicked()
                    }.apply {
                        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                    })
                })
            }
            GameStatus.FAILED -> {
                // Spec Section 2: FAILED -> specific error string + collapsible "Details" (collapsed by default) + Try again button.
                val mainError = jobState?.errorMessage?.takeIf { it.isNotBlank() }
                    ?: context.getString(R.string.home_note_failed)
                root.addView(H.text(context, mainError, TextStyle.BODY_SMALL, palette.textSecondary).apply {
                    setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
                })

                val techDetail = jobState?.technicalDetail?.takeIf { it.isNotBlank() }
                    ?: jobState?.detail?.takeIf { it.isNotBlank() && it != mainError }
                    ?: jobState?.errorMessage?.takeIf { it.isNotBlank() }
                if (!techDetail.isNullOrBlank()) {
                    root.addView(H.spacer(context, 8))
                    val detailsLabel = context.getString(R.string.details_prefix, "").trimEnd(' ', ':', '：')
                    val detailsText = H.text(context, techDetail, TextStyle.BODY_SMALL, palette.textMuted).apply {
                        tag = TAG_FAILED_DETAILS_TEXT
                        visibility = View.GONE
                        setPadding(H.dp(context, 4), H.dp(context, 4), H.dp(context, 4), 0)
                    }
                    val detailsToggle = H.text(context, detailsLabel, TextStyle.LABEL, palette.accent).apply {
                        tag = TAG_FAILED_DETAILS_TOGGLE
                        isClickable = true
                        isFocusable = true
                        setPadding(H.dp(context, 4), H.dp(context, 4), H.dp(context, 4), H.dp(context, 4))
                        setOnClickListener {
                            detailsText.visibility = if (detailsText.visibility == View.VISIBLE) View.GONE else View.VISIBLE
                        }
                    }
                    root.addView(detailsToggle)
                    root.addView(detailsText)
                }

                root.addView(H.spacer(context, 16))
                root.addView(H.heroPlayButton(context, context.getString(R.string.home_action_retry_preparing), palette, R.drawable.ic_refresh_rounded) {
                    callbacks.onRetryPreparingClicked()
                }.apply {
                    id = R.id.home_main_action
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                })
            }
            GameStatus.NEEDS_PREPARE -> {
                // Spec Section 2: NEEDS_PREPARE -> home_note_needs_prepare + Get the game ready button.
                root.addView(H.heroPlayButton(context, context.getString(R.string.home_action_finish_preparing), palette, R.drawable.ic_auto_awesome_rounded) {
                    callbacks.onFinishPreparingClicked()
                }.apply {
                    id = R.id.home_main_action
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                })
                root.addView(H.spacer(context, 12))
                root.addView(H.text(context, context.getString(R.string.home_note_needs_prepare), TextStyle.BODY_SMALL, palette.textSecondary).apply {
                    setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
                })
            }
            GameStatus.NO_PERMISSION,
            GameStatus.DUMP_MISSING,
            GameStatus.NEEDS_BUILD,
            GameStatus.NEEDS_REBUILD -> {
                val (label, icon, action) = mainAction(context, status, settings, jobState, callbacks)
                root.addView(H.heroPlayButton(context, label, palette, icon) { action() }.apply {
                    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                    id = R.id.home_main_action
                })
                root.addView(H.spacer(context, 12))
                val line = when (status) {
                    GameStatus.NO_PERMISSION -> context.getString(R.string.home_note_no_permission)
                    GameStatus.DUMP_MISSING ->
                        if (!settings.onboardingComplete) context.getString(R.string.home_note_setup)
                        else context.getString(R.string.home_note_files)
                    GameStatus.NEEDS_BUILD -> context.getString(R.string.home_note_not_built)
                    GameStatus.NEEDS_REBUILD -> context.getString(R.string.home_note_needs_rebuild)
                    else -> ""
                }
                if (line.isNotBlank()) {
                    root.addView(H.text(context, line, TextStyle.BODY_SMALL, palette.textSecondary).apply {
                        setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
                    })
                }
            }
        }
    }

    private fun buildMore(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        status: GameStatus,
        updateBadgeText: String,
        callbacks: HomeTabCallbacks,
        palette: ClaysongUiPalette,
        recompiaSnapshot: CrossInstallSnapshot,
        backupCount: Int
    ) {
        if (recompiaSnapshot.isFamilyCardVisible) {
            root.addView(RecompiaCardViews.buildCompactRecompiaCard(context, recompiaSnapshot, palette) {
                callbacks.onOpenRecompiaCardClicked()
            })
        }

        // Controls card
        val pads = connectedControllers()
        val padOnly = settings.inputMode == TouchControllerModel.InputMode.PAD_ONLY
        if (pads.isNotEmpty() || padOnly) root.addView(H.glassCard(context, palette) {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isFocusable = true
            val value = when {
                pads.isNotEmpty() -> pads.joinToString(context.getString(R.string.list_separator))
                padOnly -> context.getString(R.string.home_controls_none)
                else -> context.getString(R.string.home_controls_touch)
            }
            contentDescription = "${context.getString(R.string.home_controls_label)}. $value"
            addView(H.iconTile(context, if (pads.isEmpty() && !padOnly) R.drawable.ic_cs_touch else R.drawable.ic_cs_gamepad,
                if (padOnly && pads.isEmpty()) palette.warn else palette.accent).apply {
                (layoutParams as LinearLayout.LayoutParams).marginEnd = H.dp(context, 14)
            })
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                addView(H.text(context, context.getString(R.string.home_controls_label), TextStyle.BODY_SMALL, palette.textMuted))
                addView(H.text(context, value, TextStyle.ROW_TITLE, palette.textPrimary))
            })
        })

        // Quick settings
        root.addView(H.glassCard(context, palette) {
            addView(H.sectionHeader(context, context.getString(R.string.home_quick_settings), palette).apply {
                setPadding(H.dp(context, 4), H.dp(context, 4), H.dp(context, 4), H.dp(context, 4))
            })
            addView(H.labeledControl(context, context.getString(R.string.home_quick_quality), H.segmentedChips(
                context = context,
                // (Potato, Optimized, Full, Original: the enum's order)
                options = PresetCatalog.PresetTier.entries.map { it to SettingsTabBuilder.presetLabel(context, it) },
                selected = settings.preset,
                palette = palette
            ) { tier -> callbacks.onPresetSelected(tier) }, SettingsTabBuilder.presetNote(context, settings.preset, palette), palette = palette))
            addView(H.switchRow(
                context,
                context.getString(R.string.home_quick_touch),
                context.getString(R.string.home_quick_touch_note),
                checked = !padOnly,
                palette = palette
            ) { on -> callbacks.onTouchControlsChanged(on) })
        })

        root.addView(H.spacer(context, 8))
        root.addView(H.navRow(
            context, R.drawable.ic_cs_settings, context.getString(R.string.home_menu_settings),
            context.getString(R.string.home_menu_settings_detail), palette
        ) { callbacks.onOpenSettings() })
        root.addView(H.navRow(
            context, R.drawable.ic_cs_save, context.getString(R.string.home_menu_saves),
            context.getString(R.string.home_menu_saves_detail), palette,
            trailing = if (backupCount > 0) backupCount.toString() else null
        ) { callbacks.onOpenSaves() })
        root.addView(H.navRow(
            context, R.drawable.ic_cs_info, context.getString(R.string.home_menu_about),
            context.getString(R.string.home_menu_about_detail, BuildConfig.VERSION_NAME), palette,
            trailing = updateBadgeText.ifBlank { null },
            tone = if (updateBadgeText.isNotBlank()) palette.warn else palette.accent
        ) { callbacks.onOpenUpdatesClicked() })
        // (the tip sheet one tap from Home, not only at the end of About; the app itself makes no call)
        if (DonationPrompt.hasPage) {
            root.addView(H.navRow(
                context, R.drawable.ic_cs_heart, context.getString(R.string.about_support),
                context.getString(R.string.about_support_detail), palette
            ) { DonationPrompt.show(context, settings) })
        }
        if (settings.onboardingComplete && status != GameStatus.DUMP_MISSING) {
            root.addView(H.navRow(
                context, R.drawable.ic_cs_restore, context.getString(R.string.home_menu_setup),
                context.getString(R.string.home_menu_setup_detail), palette
            ) { callbacks.onOpenSetupWizardClicked() })
        }
    }

    fun statusPillOrNull(
        context: Context,
        status: GameStatus,
        jobState: PrepareJobService.PersistedJobState? = null,
    ): Pair<String, StatusTone>? = when (status) {
        GameStatus.READY -> null
        GameStatus.NO_PERMISSION -> context.getString(R.string.home_status_no_permission) to StatusTone.WARN
        GameStatus.DUMP_MISSING -> context.getString(R.string.home_status_files) to StatusTone.WARN
        GameStatus.NEEDS_BUILD -> context.getString(R.string.home_status_not_built) to StatusTone.INFO
        GameStatus.NEEDS_REBUILD -> context.getString(R.string.home_status_needs_rebuild) to StatusTone.WARN
        GameStatus.NEEDS_PREPARE -> context.getString(R.string.home_status_needs_prepare) to StatusTone.INFO
        GameStatus.PREPARING -> {
            val total = (jobState?.total ?: 0).coerceAtLeast(0)
            val pct = effectivePreparePercent(jobState)
            // (the percent is the current step's; the step counter says where the whole prepare is)
            val step = jobState?.let { PrepareSteps.currentIndex(it) } ?: -1
            val label = if (step >= 0) {
                context.getString(R.string.home_status_preparing_step, step + 1, PrepareSteps.IDS.size, pct)
            } else if (total > 0 || pct > 0) {
                context.getString(R.string.home_status_preparing, pct)
            } else {
                context.getString(R.string.prepare_phase_preparing)
            }
            label to StatusTone.INFO
        }
        GameStatus.PAUSED_THERMAL -> context.getString(R.string.home_status_paused_thermal) to StatusTone.WARN
        GameStatus.PAUSED -> context.getString(R.string.home_status_interrupted) to StatusTone.WARN
        GameStatus.FAILED -> context.getString(R.string.home_status_failed) to StatusTone.DANGER
    }

    fun statusPill(
        context: Context,
        status: GameStatus,
        jobState: PrepareJobService.PersistedJobState? = null,
    ): Pair<String, StatusTone> = statusPillOrNull(context, status, jobState)
        ?: (context.getString(R.string.home_status_ready) to StatusTone.OK)

    private fun mainAction(
        context: Context,
        status: GameStatus,
        settings: ClaysongSettingsStore,
        jobState: PrepareJobService.PersistedJobState?,
        callbacks: HomeTabCallbacks
    ): Triple<String, Int, () -> Unit> = when (status) {
        GameStatus.READY -> Triple(context.getString(R.string.action_play), R.drawable.ic_cs_play) {
            callbacks.onPlayClicked()
        }
        GameStatus.NEEDS_PREPARE -> Triple(context.getString(R.string.home_action_finish_preparing), R.drawable.ic_auto_awesome_rounded) {
            callbacks.onFinishPreparingClicked()
        }
        GameStatus.PREPARING -> Triple(context.getString(R.string.preplay_action_pause), R.drawable.ic_auto_awesome_rounded) {
            callbacks.onPausePreparingClicked()
        }
        GameStatus.PAUSED_THERMAL -> Triple(context.getString(R.string.preplay_action_cancel), R.drawable.ic_auto_awesome_rounded) {
            callbacks.onCancelPreparingClicked()
        }
        GameStatus.PAUSED -> Triple(context.getString(R.string.home_action_resume_preparing), R.drawable.ic_auto_awesome_rounded) {
            callbacks.onResumePreparingClicked()
        }
        GameStatus.FAILED -> Triple(context.getString(R.string.home_action_retry_preparing), R.drawable.ic_refresh_rounded) {
            callbacks.onRetryPreparingClicked()
        }
        GameStatus.NO_PERMISSION -> Triple(context.getString(R.string.home_action_grant_permission), R.drawable.ic_cs_chevron) {
            callbacks.onGrantPermissionClicked()
        }
        GameStatus.DUMP_MISSING -> {
            if (!settings.onboardingComplete) {
                Triple(context.getString(R.string.home_action_get_started), R.drawable.ic_cs_chevron) {
                    callbacks.onOpenSetupStep(SetupWizardTabBuilder.STEP_WELCOME)
                }
            } else {
                Triple(context.getString(R.string.home_action_choose_files), R.drawable.ic_cs_folder) {
                    callbacks.onOpenSetupStep(SetupWizardTabBuilder.STEP_FILES)
                }
            }
        }
        GameStatus.NEEDS_BUILD -> Triple(context.getString(R.string.home_action_build), R.drawable.ic_auto_awesome_rounded) {
            callbacks.onOpenSetupStep(SetupWizardTabBuilder.STEP_BUILD)
        }
        GameStatus.NEEDS_REBUILD -> Triple(context.getString(R.string.home_action_rebuild), R.drawable.ic_refresh_rounded) {
            callbacks.onOpenSetupStep(SetupWizardTabBuilder.STEP_BUILD)
        }
    }

    /**
     * The prepare's progress card (Home and the setup wizard's Build step): the step breadcrumb, the step's name, its done/total,
     * percent and time left, the game build's elapsed time, the bar. A paused or stopped run shows where it stopped.
     */
    fun progressCard(
        context: Context,
        dataDir: File,
        jobState: PrepareJobService.PersistedJobState?,
        palette: ClaysongUiPalette,
        nowMs: Long = System.currentTimeMillis(),
    ): View {
        val done = (jobState?.done ?: 0).coerceAtLeast(0)
        val total = (jobState?.total ?: 0).coerceAtLeast(0)
        val active = jobState?.status?.isActive ?: true
        // (a paused or stopped run: its numbers, no stale time left)
        val etaSeconds = if (active) jobState?.etaSeconds ?: -1L else -1L
        val phaseName = jobState?.phaseName?.takeIf { it.isNotBlank() } ?: "scanning"
        // (the step under way of the six, -1 from an engine before the steps: then the phase as before)
        val stepAt = jobState?.let { PrepareSteps.currentIndex(it) } ?: -1
        val phaseLabel = if (stepAt >= 0) {
            context.getString(PrepareSteps.labelRes(PrepareSteps.IDS[stepAt]))
        } else {
            PrepareJobService.localizedPhaseLabel(context, phaseName)
        }
        // (the game build's own part: reading, compiling, linking; the builder's "step 4 of 6" is not a second numbering)
        val isGame = stepAt >= 0 && PrepareSteps.IDS[stepAt] == PrepareSteps.GAME
        val numbersLabel = if (isGame) gamePartLabel(context, phaseName) else phaseLabel
        val pct = effectivePreparePercent(jobState)

        return H.glassCard(context, palette) {
            // (a tick updates this card in place: see LauncherUiHelpers.syncInPlace)
            tag = TAG_PREPARE_CARD
            if (stepAt >= 0) {
                addView(stepBreadcrumb(context, stepAt, palette))
                addView(H.spacer(context, 10))
            }
            // Line 1: the step's name (prepare_step_*), or the localized phase (prepare_phase_*)
            addView(H.text(context, phaseLabel, TextStyle.TITLE, palette.textPrimary))
            addView(H.spacer(context, 6))

            // Line 2: numbers (prepare_progress_counted_eta / prepare_progress_counted / prepare_progress_found)
            val isPermilleZero = jobState?.unit == "permille" && done == 0
            val numbersLine = when {
                isPermilleZero && !jobState?.detail.isNullOrBlank() -> {
                    val elapsed = jobState!!.detail.substringAfter('(', "").substringBefore(')', "")
                    if (elapsed.isNotBlank()) "$phaseLabel ($elapsed)" else phaseLabel
                }
                total > 0 -> PrepareJobService.formatShaderProgressLine(
                    context = context,
                    phaseName = phaseName,
                    done = done,
                    total = total,
                    unit = jobState?.unit.orEmpty(),
                    etaSeconds = etaSeconds,
                    label = numbersLabel,
                )
                done > 0 -> PrepareJobService.formatShaderProgressLine(
                    context = context,
                    phaseName = phaseName,
                    done = done,
                    total = 0,
                    unit = jobState?.unit.orEmpty(),
                    etaSeconds = -1L,
                    label = numbersLabel,
                )
                else -> context.getString(R.string.preplay_status_starting)
            }
            // (2 lines reserved and tabular digits: "29,507 of 38,809 (76%) · about 29 min left" sits at the wrap width
            // on a split-screen foldable, and a 1/2-line flip moved everything below on each tick)
            addView(H.text(context, numbersLine, TextStyle.BODY_SMALL, palette.textSecondary).apply {
                minLines = 2
                fontFeatureSettings = "tnum"
            })
            // (the whole rest, from this step's ETA and the later steps' measured durations, once both are known;
            // one line slot while active, so "Estimating" <-> the overall ETA never changes the card's height)
            val overallEta = jobState?.overallEtaSeconds ?: -1L
            if (active) {
                val (etaText, etaTag) = when {
                    stepAt >= 0 && overallEta >= 0L -> context.getString(
                        R.string.prepare_eta_overall, PrepareJobService.formatEtaRemaining(context, overallEta)
                    ) to TAG_PREPARE_OVERALL_ETA
                    total > 0 && etaSeconds < 0L -> context.getString(R.string.setup_build_eta_unknown) to TAG_PREPARE_ETA_SLOT
                    else -> "" to TAG_PREPARE_ETA_SLOT
                }
                addView(H.text(context, etaText, TextStyle.BODY_SMALL, palette.textMuted).apply {
                    tag = etaTag
                    minLines = 1
                    fontFeatureSettings = "tnum"
                })
            }

            // (the game build's elapsed time since it first began, from its files: they outlive the app's processes)
            val elapsedSeconds = if (isGame && active) {
                GameBuild.elapsedSeconds(dataDir)
            } else {
                -1.0
            }
            if (elapsedSeconds >= 0.0) {
                addView(H.text(context, context.getString(R.string.prepare_elapsed, H.formatDuration(context, elapsedSeconds.toLong())),
                    TextStyle.BODY_SMALL, palette.textMuted).apply {
                    tag = TAG_PREPARE_ELAPSED
                    fontFeatureSettings = "tnum"
                })
            }

            // Rule 3: 60s quiet indicator (keep last numbers visible + show "Still working…")
            val lastProgressMs = jobState?.effectiveLastProgressMs() ?: 0L
            if (active && lastProgressMs > 0L && (nowMs - lastProgressMs) >= PrepareJobService.QUIET_INDICATOR_THRESHOLD_MS) {
                addView(H.spacer(context, 4))
                val formattedTime = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(lastProgressMs))
                addView(H.text(context, context.getString(R.string.prepare_still_working, formattedTime), TextStyle.BODY_SMALL, palette.textMuted).apply {
                    tag = TAG_PREPARE_QUIET_INDICATOR
                })
            }

            // ProgressBar: determinate immediately when total > 0; indeterminate ONLY when total <= 0 and active.
            addView(H.spacer(context, 12))
            addView(ProgressBar(context, null, android.R.attr.progressBarStyleHorizontal).apply {
                tag = TAG_PREPARE_PROGRESS_BAR
                max = 100
                if (total > 0 && !isPermilleZero) {
                    isIndeterminate = false
                    progress = pct
                } else {
                    isIndeterminate = true
                }
                progressTintList = ColorStateList.valueOf(palette.accent)
                indeterminateTintList = ColorStateList.valueOf(palette.accent)
                progressBackgroundTintList = ColorStateList.valueOf(H.surface2())
                layoutParams = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    H.dp(context, 8)
                )
            })

            // Below, small: prepare_upfront_expectation + prepare_leave_app_hint
            addView(H.spacer(context, 10))
            addView(H.text(context, context.getString(R.string.prepare_upfront_expectation), TextStyle.BODY_SMALL, palette.textMuted))
            addView(H.spacer(context, 4))
            addView(H.text(context, context.getString(R.string.prepare_leave_app_hint), TextStyle.BODY_SMALL, palette.textMuted))
        }
    }

    /** A paused run that names its step (the game build, the seed, the engine's steps): its card, where it stopped. */
    private fun pausedProgress(
        context: Context,
        root: LinearLayout,
        dataDir: File,
        jobState: PrepareJobService.PersistedJobState?,
        palette: ClaysongUiPalette,
        nowMs: Long,
    ) {
        if (jobState == null || PrepareSteps.currentIndex(jobState) < 0) return
        root.addView(progressCard(context, dataDir, jobState, palette, nowMs))
        root.addView(H.spacer(context, 12))
    }

    private fun gamePartLabel(context: Context, phase: String): String = when (phase) {
        "compile", "c" -> context.getString(R.string.prepare_game_part_compile)
        "linking" -> context.getString(R.string.prepare_game_part_linking)
        else -> context.getString(R.string.prepare_phase_reading_game)
    }

    /** "Step 3 of 6" and the six steps, done (check), current (dot) and upcoming (circle), each read out as a whole. */
    private fun stepBreadcrumb(context: Context, at: Int, palette: ClaysongUiPalette): View = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        tag = TAG_PREPARE_STEPS
        val n = PrepareSteps.IDS.size
        addView(H.text(context, context.getString(R.string.prepare_step_counter, at + 1, n), TextStyle.LABEL, palette.accent))
        PrepareSteps.IDS.forEachIndexed { i, id ->
            val name = context.getString(PrepareSteps.labelRes(id))
            val (mark, state, color) = when {
                i < at -> Triple("\u2713", R.string.prepare_step_state_done, palette.textSecondary)
                i == at -> Triple("\u25CF", R.string.prepare_step_state_current, palette.textPrimary)
                else -> Triple("\u25CB", R.string.prepare_step_state_upcoming, palette.textMuted)
            }
            addView(H.text(context, "$mark  $name", TextStyle.BODY_SMALL, color).apply {
                contentDescription = context.getString(R.string.prepare_step_cd, i + 1, n, name, context.getString(state))
            })
        }
    }

    private fun effectivePreparePercent(jobState: PrepareJobService.PersistedJobState?): Int =
        if (jobState != null && jobState.total > 0) {
            ((jobState.done.toLong() * 100L) / jobState.total.toLong()).toInt().coerceIn(0, 100)
        } else {
            (jobState?.percent ?: PrepareJobService.state.value.percentComplete).coerceIn(0, 100)
        }

    private fun devicePill(context: Context, labelRes: Int, tone: StatusTone, palette: ClaysongUiPalette, callbacks: HomeTabCallbacks): View =
        H.statusPill(context, context.getString(labelRes), tone, palette).apply {
            isFocusable = true
            isClickable = true
            foreground = H.focusRingDrawable(context, 999, palette)
            setOnClickListener { callbacks.onOpenSetupStep(SetupWizardTabBuilder.STEP_PHONE) }
        }

    private fun wrap() = ChipGroup.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT)

    /** Names of attached physical game controllers. */
    fun connectedControllers(): List<String> = runCatching {
        InputDevice.getDeviceIds().toList().mapNotNull { InputDevice.getDevice(it) }
            .filter { d ->
                !d.isVirtual && (d.sources and InputDevice.SOURCE_GAMEPAD == InputDevice.SOURCE_GAMEPAD ||
                    d.sources and InputDevice.SOURCE_JOYSTICK == InputDevice.SOURCE_JOYSTICK)
            }
            .map { it.name }
            .distinct()
    }.getOrDefault(emptyList())
}
