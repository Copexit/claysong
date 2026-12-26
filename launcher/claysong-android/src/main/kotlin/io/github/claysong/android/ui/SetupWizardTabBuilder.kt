// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.content.Context
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import io.github.claysong.android.R
import io.github.claysong.android.prepare.GameBuild
import io.github.claysong.android.prepare.NativePrepareBuilderBackend
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.launchercore.DeviceReadinessChecker
import io.github.claysong.launchercore.DeviceReadinessChecker.CheckSeverity
import io.github.claysong.launchercore.DumpVerifier
import io.github.claysong.launchercore.PrepareCoordinator
import java.io.File

/**
 * Callbacks from the Setup flow back to [MainLauncherActivity].
 */
interface SetupWizardCallbacks {
    fun onPickNupFileClicked()
    fun onPickDumpFolderClicked()
    fun onImportPreparedPackClicked()
    fun onCompleteOnboardingClicked()
    fun onStepChanged(stepIndex: Int)
    fun onStartBuild() {}
    fun onPauseBuild() {}
    fun onResumeBuild() {}
    fun onCancelBuild() {}
    fun onStartShaderPrecompile() {}
    fun onImportShaderCacheClicked() {}
    fun onSkipShaderPrecompile() {}
    fun onPlay() {}
    fun onBack() {}
}

/**
 * The four-step Setup flow (ROADMAP 4.2): Welcome, This phone, Game files, Build the game. There is no static "ready" page:
 * the flow ends on the build step's real success state.
 */
object SetupWizardTabBuilder {

    const val STEP_WELCOME = 0
    const val STEP_PHONE = 1
    const val STEP_FILES = 2
    const val STEP_BUILD = 3
    const val STEP_COUNT = 4

    private val H = LauncherUiHelpers

    fun build(
        context: Context,
        settings: ClaysongSettingsStore,
        dataDir: File,
        currentStep: Int,
        lastVerification: DumpVerifier.VerificationResult?,
        callbacks: SetupWizardCallbacks,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        isVerifying: Boolean = false,
        prepareJobState: PrepareJobService.PersistedJobState? = null,
        // (the activity's report, made off the main thread: inspect() asks the engine for the cache key and walks the
        // caches; null until the first one, read as not ready)
        shaderReport: ShaderCacheManager.ShaderCacheReport? = null,
    ): View {
        val step = currentStep.coerceIn(0, STEP_COUNT - 1)
        val job = if (step == STEP_BUILD) shownJob(shaderReport, prepareJobState ?: PrepareJobService.readPersistedState(dataDir)) else null
        val titles = listOf(R.string.setup_welcome_title, R.string.setup_phone_title, R.string.setup_files_title, R.string.setup_build_title)
        val finishLater = H.button(context, context.getString(R.string.setup_finish_later), ButtonKind.QUIET, palette) {
            callbacks.onCompleteOnboardingClicked()
        }
        val header = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(H.pageHeader(
                context,
                if (step == STEP_WELCOME) "" else context.getString(titles[step]),
                palette,
                // (while a build runs its card's "Step N of M" is the one numbering: no "Step 4 of 4" above it)
                overline = if (job != null) null else context.getString(R.string.setup_step_of, step + 1, STEP_COUNT),
                trailing = finishLater
            ) { callbacks.onBack() })
            addView(segmentedProgress(context, step, palette))
        }
        return H.page(context, header, maxWidthDp = 640) {
            addView(H.spacer(context, 12))
            when (step) {
                STEP_WELCOME -> welcome(context, this, callbacks, palette)
                STEP_PHONE -> phone(context, this, dataDir, callbacks, palette)
                STEP_FILES -> files(context, this, settings, lastVerification, isVerifying, callbacks, palette)
                else -> buildStep(context, this, settings, dataDir, job, callbacks, palette, shaderReport)
            }
        }
    }

    private fun segmentedProgress(context: Context, step: Int, palette: ClaysongUiPalette): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        setPadding(H.dp(context, 16), H.dp(context, 4), H.dp(context, 16), H.dp(context, 4))
        for (i in 0 until STEP_COUNT) {
            addView(View(context).apply {
                background = android.graphics.drawable.GradientDrawable().apply {
                    cornerRadius = H.dp(context, 999).toFloat()
                    setColor(if (i <= step) palette.accent else H.surface2())
                }
                layoutParams = LinearLayout.LayoutParams(0, H.dp(context, 5), 1f).apply {
                    if (i > 0) marginStart = H.dp(context, 6)
                }
            })
        }
    }

    private fun welcome(context: Context, root: LinearLayout, callbacks: SetupWizardCallbacks, palette: ClaysongUiPalette) {
        root.addView(ImageView(context).apply {
            setImageResource(R.drawable.claysong_c_icon)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            layoutParams = LinearLayout.LayoutParams(H.dp(context, 80), H.dp(context, 80))
        })
        root.addView(H.spacer(context, 12))
        root.addView(H.headline(context, context.getString(R.string.setup_welcome_title), palette, big = true))
        root.addView(H.spacer(context, 10))
        root.addView(H.bodyText(context, context.getString(R.string.app_description), palette = palette).apply {
            setTextColor(palette.textSecondary)
        })
        root.addView(H.spacer(context, 16))
        root.addView(H.glassCard(context, palette) {
            addView(H.factRow(context, R.drawable.ic_cs_folder, context.getString(R.string.setup_fact_own_title),
                context.getString(R.string.setup_fact_own_body), palette.accent, palette))
            addView(H.factRow(context, R.drawable.ic_cs_kiln, context.getString(R.string.setup_fact_build_title),
                context.getString(R.string.setup_fact_build_body), palette.accent, palette))
            addView(H.factRow(context, R.drawable.ic_cs_save, context.getString(R.string.setup_fact_saves_title),
                context.getString(R.string.setup_fact_saves_body), palette.accent, palette))
        })
        root.addView(H.spacer(context, 8))
        root.addView(H.fullWidth(H.heroPlayButton(context, context.getString(R.string.home_action_get_started), palette, R.drawable.ic_cs_chevron) {
            callbacks.onStepChanged(STEP_PHONE)
        }.apply { id = R.id.page_main_action }))
    }

    private fun phone(context: Context, root: LinearLayout, dataDir: File, callbacks: SetupWizardCallbacks, palette: ClaysongUiPalette) {
        val (profile, report) = H.probeDeviceReadiness(context, dataDir)
        val (titleRes, bodyRes, tone) = when (report.overallStatus) {
            DeviceReadinessChecker.OverallStatus.READY -> Triple(R.string.setup_phone_ready_title, R.string.setup_phone_ready_body, StatusTone.OK)
            DeviceReadinessChecker.OverallStatus.READY_WITH_WARNINGS -> Triple(R.string.setup_phone_warn_title, R.string.setup_phone_warn_body, StatusTone.WARN)
            DeviceReadinessChecker.OverallStatus.BLOCKED -> Triple(R.string.setup_phone_blocked_title, R.string.setup_phone_blocked_body, StatusTone.DANGER)
        }
        root.addView(H.banner(context, tone, context.getString(bodyRes), palette, title = context.getString(titleRes)))

        val failing = report.checks.filter { it.severity != CheckSeverity.PASS }.sortedByDescending { it.severity.ordinal }
        val passing = report.checks.filter { it.severity == CheckSeverity.PASS }
        root.addView(H.glassCard(context, palette) {
            for (check in failing) {
                val (title, body) = checkText(context, check, report, profile)
                val color = if (check.severity == CheckSeverity.BLOCK) palette.danger else palette.warn
                val icon = if (check.severity == CheckSeverity.BLOCK) R.drawable.ic_cs_error else R.drawable.ic_cs_warning
                addView(H.factRow(context, icon, title, body, color, palette))
            }
            if (failing.isEmpty()) {
                for (check in passing) {
                    val (title, body) = checkText(context, check, report, profile)
                    addView(H.factRow(context, R.drawable.ic_cs_check, title, body, palette.ok, palette))
                }
            } else if (passing.isNotEmpty()) {
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    setPadding(0, H.dp(context, 8), 0, H.dp(context, 4))
                    addView(H.icon(context, R.drawable.ic_cs_check, palette.ok, 20).apply {
                        (layoutParams as LinearLayout.LayoutParams).marginStart = H.dp(context, 8)
                        (layoutParams as LinearLayout.LayoutParams).marginEnd = H.dp(context, 22)
                    })
                    addView(H.text(context, context.resources.getQuantityString(R.plurals.setup_phone_passed, passing.size, passing.size),
                        TextStyle.BODY_SMALL, palette.textSecondary))
                })
            }
        })
        root.addView(H.spacer(context, 8))
        val blocked = report.overallStatus == DeviceReadinessChecker.OverallStatus.BLOCKED
        root.addView(H.fullWidth(H.button(
            context,
            context.getString(if (blocked) R.string.setup_continue_anyway else R.string.action_continue),
            if (blocked) ButtonKind.SECONDARY else ButtonKind.PRIMARY,
            palette,
            R.drawable.ic_cs_chevron,
            big = !blocked
        ) { callbacks.onStepChanged(STEP_FILES) }.apply { id = R.id.page_main_action }))
    }

    private fun files(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        verification: DumpVerifier.VerificationResult?,
        isVerifying: Boolean,
        callbacks: SetupWizardCallbacks,
        palette: ClaysongUiPalette
    ) {
        root.addView(H.bodyText(context, context.getString(R.string.setup_files_body), palette = palette).apply {
            setTextColor(palette.textSecondary)
            setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
        })
        root.addView(H.spacer(context, 16))

        val savedFile = settings.dumpPath.takeIf { it.isNotBlank() }?.let { File(it) }?.takeIf { it.exists() }
        val filesOk = when {
            isVerifying -> false
            verification != null -> verification.valid
            else -> savedFile != null
        }
        when {
            isVerifying -> root.addView(H.banner(context, StatusTone.INFO, context.getString(R.string.setup_files_checking), palette))
            verification != null && verification.valid -> root.addView(H.banner(
                context, StatusTone.OK, describeFiles(context, settings.dumpPath, verification.totalSizeBytes, verification.fileCount, verification.kind),
                palette, title = context.getString(R.string.setup_files_ok_title)
            ))
            verification != null -> root.addView(H.banner(
                context, StatusTone.DANGER, dumpErrorText(context, verification.errorCode), palette,
                title = context.getString(R.string.setup_files_bad_title)
            ))
            savedFile != null -> root.addView(H.banner(
                context, StatusTone.OK, savedFile.name, palette, title = context.getString(R.string.setup_files_ok_title)
            ))
        }

        val chooseFile = H.button(context, context.getString(R.string.setup_files_choose_file),
            if (filesOk) ButtonKind.SECONDARY else ButtonKind.PRIMARY, palette, R.drawable.ic_cs_file) { callbacks.onPickNupFileClicked() }
        val chooseFolder = H.button(context, context.getString(R.string.setup_files_choose_folder), ButtonKind.SECONDARY, palette,
            R.drawable.ic_cs_folder) { callbacks.onPickDumpFolderClicked() }
        chooseFile.isEnabled = !isVerifying
        chooseFolder.isEnabled = !isVerifying
        root.addView(H.fullWidth(chooseFile))
        root.addView(H.fullWidth(chooseFolder, topMarginDp = 10))
        root.addView(H.spacer(context, 8))
        root.addView(H.note(context, context.getString(R.string.setup_files_details, DumpVerifier.EXPECTED_TITLE_ID, DumpVerifier.EXPECTED_UPDATE_TAG), palette))
        root.addView(H.spacer(context, 8))
        root.addView(H.fullWidth(H.button(context, context.getString(R.string.action_continue), ButtonKind.PRIMARY, palette,
            R.drawable.ic_cs_chevron, big = true) { callbacks.onStepChanged(STEP_BUILD) }.apply {
            isEnabled = filesOk
            id = R.id.page_main_action
        }))
        root.addView(H.fullWidth(H.button(context, context.getString(R.string.setup_files_pc_build), ButtonKind.QUIET, palette, R.drawable.ic_cs_laptop) {
            callbacks.onStepChanged(STEP_BUILD)
        }, topMarginDp = 4))
    }

    /**
     * The run the Build step shows instead of its choices: running, paused, or stopped mid-way (resumable). Read from the
     * persisted job state, not [PrepareJobService.state]: the prepare runs in the `:prepare` process.
     */
    fun shownJob(
        shaderReport: ShaderCacheManager.ShaderCacheReport?,
        job: PrepareJobService.PersistedJobState?,
    ): PrepareJobService.PersistedJobState? = when {
        job == null -> null
        job.status.isActive || job.status.isPaused -> job
        job.status == PrepareJobService.JobStatus.INTERRUPTED &&
            shaderReport?.state != ShaderCacheManager.ShaderCacheState.READY -> job
        else -> null
    }

    private fun buildStep(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        dataDir: File,
        running: PrepareJobService.PersistedJobState?,
        callbacks: SetupWizardCallbacks,
        palette: ClaysongUiPalette,
        shaderReport: ShaderCacheManager.ShaderCacheReport?,
    ) {
        if (running != null) {
            root.addView(HomeTabBuilder.progressCard(context, dataDir, running, palette))
            root.addView(H.spacer(context, 12))
            // (heat resumes by itself when the phone cools: Cancel only)
            val thermal = running.status == PrepareJobService.JobStatus.PAUSED_THERMAL
            if (thermal) {
                root.addView(H.note(context, context.getString(R.string.preplay_status_paused_thermal), palette))
                root.addView(H.spacer(context, 8))
            }
            val paused = !running.status.isActive
            val row = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL }
            if (!thermal) {
                row.addView(H.button(context, context.getString(if (paused) R.string.setup_build_resume else R.string.setup_build_pause),
                    if (paused) ButtonKind.PRIMARY else ButtonKind.SECONDARY, palette,
                    if (paused) R.drawable.ic_cs_play else R.drawable.ic_cs_pause) {
                    if (paused) callbacks.onResumeBuild() else callbacks.onPauseBuild()
                }.apply {
                    id = R.id.page_main_action
                    layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = H.dp(context, 10) }
                })
            }
            row.addView(H.button(context, context.getString(R.string.setup_build_cancel), ButtonKind.QUIET, palette, R.drawable.ic_cs_close) {
                callbacks.onCancelBuild()
            }.apply {
                if (thermal) id = R.id.page_main_action
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            })
            root.addView(row)
            return
        }

        val job = PrepareJobService.state.value
        val installed = GameStatus.hasInstalledGameLibrary(dataDir, internalFilesDir = context.filesDir)
        val shadersReady = shaderReport?.state == ShaderCacheManager.ShaderCacheState.READY

        // (a seed, or none needed: the translation for this key recorded, the engine let the seed go)
        val seedOk = ShaderCacheManager.hasShaderSeed(dataDir) || shaderReport?.prePlayCheck?.missingShaderSeed == false
        if (installed && (shadersReady || seedOk)) {
            if (shadersReady) {
                root.addView(H.banner(context, StatusTone.OK, context.getString(R.string.setup_build_done_body), palette,
                    title = context.getString(R.string.setup_build_done_title)))
                GameBuild.optimizationNote(context, dataDir)?.let {
                    root.addView(H.spacer(context, 8))
                    root.addView(H.note(context, it, palette))
                }
                root.addView(H.fullWidth(H.heroPlayButton(context, context.getString(R.string.action_play), palette) { callbacks.onPlay() }.apply {
                    contentDescription = context.getString(R.string.cd_play_button)
                    id = R.id.page_main_action
                }))
                root.addView(H.spacer(context, 12))
            }
            buildShaderPrecompileCard(context, root, job, callbacks, palette, shaderReport)
            return
        }

        // (the last build's failure, from the persisted state: the build ran in :prepare)
        val failed = PrepareJobService.readPersistedState(dataDir)?.takeIf {
            it.status == PrepareJobService.JobStatus.FAILED && it.jobKind == PrepareJobService.JobKind.PREPARE_PACK &&
                it.technicalDetail != NativePrepareBuilderBackend.REASON_BUILDER_MISSING
        }
        if (failed != null) {
            root.addView(H.banner(context, StatusTone.DANGER, context.getString(R.string.setup_build_failed_body), palette,
                title = context.getString(R.string.setup_build_failed_title),
                detail = context.getString(R.string.details_prefix, failed.errorMessage.ifBlank { failed.technicalDetail })))
        }

        // (without a pack, building on the phone needs the game build's compiler too)
        val nativeLibDir = context.applicationInfo?.nativeLibraryDir?.takeIf { it.isNotBlank() }?.let(::File)
        val builderAvailable = NativePrepareBuilderBackend.isAvailable && (installed || GameBuild.isShipped(nativeLibDir))
        val filesOk = settings.dumpPath.isNotBlank() && File(settings.dumpPath).exists()
        root.addView(H.glassCard(context, palette) {
            setPadding(H.dp(context, 16), H.dp(context, 16), H.dp(context, 16), H.dp(context, 16))
            addView(optionTitle(context, R.drawable.ic_cs_kiln, context.getString(R.string.setup_build_device_title), palette))
            addView(H.spacer(context, 8))
            addView(H.text(context, context.getString(R.string.setup_build_device_body), TextStyle.BODY_SMALL, palette.textSecondary))
            addView(H.spacer(context, 12))
            when {
                !builderAvailable -> addView(H.banner(context, StatusTone.INFO, context.getString(R.string.setup_build_unavailable), palette))
                !filesOk -> addView(H.note(context, context.getString(R.string.setup_build_needs_files), palette))
            }
            // (only with a shipped profile: the public app has none, and its builder would refuse the optimized build)
            if (builderAvailable && !installed && io.github.claysong.android.BuildConfig.SHIPS_PHONE_PROFILE) {
                addView(H.switchRow(context, context.getString(R.string.setup_build_optimize),
                    context.getString(R.string.setup_build_optimize_note, 10), settings.optimizeForPhone, palette) {
                    settings.optimizeForPhone = it
                })
                addView(H.spacer(context, 8))
            }
            addView(H.fullWidth(H.primaryButton(context, context.getString(R.string.setup_build_start), palette, R.drawable.ic_cs_kiln) {
                callbacks.onStartBuild()
            }.apply {
                isEnabled = builderAvailable && filesOk
                if (isEnabled) id = R.id.page_main_action
            }))
        })
        root.addView(H.glassCard(context, palette) {
            setPadding(H.dp(context, 16), H.dp(context, 16), H.dp(context, 16), H.dp(context, 16))
            addView(optionTitle(context, R.drawable.ic_cs_laptop, context.getString(R.string.setup_build_pc_title), palette))
            addView(H.spacer(context, 8))
            addView(H.text(context, context.getString(R.string.setup_build_pc_body), TextStyle.BODY_SMALL, palette.textSecondary))
            addView(H.spacer(context, 12))
            addView(H.fullWidth(H.button(context, context.getString(R.string.setup_build_pc_choose),
                if (builderAvailable && filesOk) ButtonKind.SECONDARY else ButtonKind.PRIMARY, palette, R.drawable.ic_cs_folder) {
                callbacks.onImportPreparedPackClicked()
            }.apply { if (!(builderAvailable && filesOk)) id = R.id.page_main_action }))
        })
    }

    private fun buildShaderPrecompileCard(
        context: Context,
        root: LinearLayout,
        job: PrepareJobService.JobSnapshot,
        callbacks: SetupWizardCallbacks,
        palette: ClaysongUiPalette,
        report: ShaderCacheManager.ShaderCacheReport?,
    ) {
        if (report != null && report.state == ShaderCacheManager.ShaderCacheState.READY) {
            val readyMsg = if (report.totalBytes >= 1024L * 1024L) {
                val mb = String.format(java.util.Locale.getDefault(), "%.1f", report.totalBytes / 1_048_576.0)
                context.getString(R.string.shader_status_ready_size, mb)
            } else {
                context.getString(R.string.shader_status_ready)
            }
            root.addView(H.banner(context, StatusTone.OK, readyMsg, palette))
            return
        }

        if (job.jobKind == PrepareJobService.JobKind.SHADERS &&
            job.phase == PrepareCoordinator.State.COMPLETE &&
            job.statusMessage == PrepareJobService.REASON_SHADER_HOOK_PENDING
        ) {
            root.addView(H.banner(context, StatusTone.INFO, context.getString(R.string.shader_status_hook_pending), palette))
        }

        root.addView(H.glassCard(context, palette) {
            setPadding(H.dp(context, 16), H.dp(context, 16), H.dp(context, 16), H.dp(context, 16))
            addView(optionTitle(context, R.drawable.ic_cs_graphics, context.getString(R.string.shader_setup_title), palette))
            addView(H.spacer(context, 8))
            addView(H.text(context, context.getString(R.string.shader_setup_body), TextStyle.BODY_SMALL, palette.textSecondary))
            if (report?.state == ShaderCacheManager.ShaderCacheState.DRIVER_MISMATCH) {
                addView(H.spacer(context, 8))
                addView(H.banner(context, StatusTone.WARN, context.getString(R.string.shader_status_driver_mismatch), palette))
            }
            addView(H.spacer(context, 12))
            addView(H.fullWidth(H.button(context, context.getString(R.string.shader_action_precompile),
                ButtonKind.PRIMARY, palette, R.drawable.ic_cs_graphics) {
                callbacks.onStartShaderPrecompile()
            }))
            addView(H.fullWidth(H.button(context, context.getString(R.string.shader_action_import),
                ButtonKind.SECONDARY, palette, R.drawable.ic_cs_folder) {
                callbacks.onImportShaderCacheClicked()
            }, topMarginDp = 8))
            addView(H.fullWidth(H.button(context, context.getString(R.string.shader_action_skip),
                ButtonKind.QUIET, palette) {
                callbacks.onSkipShaderPrecompile()
            }, topMarginDp = 4))
        })
    }

    private fun optionTitle(context: Context, icon: Int, title: String, palette: ClaysongUiPalette) = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        addView(H.iconTile(context, icon, palette.accent).apply {
            (layoutParams as LinearLayout.LayoutParams).marginEnd = H.dp(context, 12)
        })
        addView(H.titleText(context, title, palette = palette).apply { androidx.core.view.ViewCompat.setAccessibilityHeading(this, true) })
    }

    fun dumpErrorText(context: Context, code: DumpVerifier.ErrorCode): String = context.getString(when (code) {
        DumpVerifier.ErrorCode.NOT_FOUND -> R.string.err_dump_not_found
        DumpVerifier.ErrorCode.UNSUPPORTED_FORMAT -> R.string.err_dump_format
        DumpVerifier.ErrorCode.WRONG_TITLE_ID -> R.string.err_dump_title
        DumpVerifier.ErrorCode.WRONG_UPDATE_VERSION -> R.string.err_dump_update
        DumpVerifier.ErrorCode.INVALID_HEADER -> R.string.err_dump_header
        DumpVerifier.ErrorCode.SIZE_OUT_OF_RANGE -> R.string.err_dump_size
        DumpVerifier.ErrorCode.INCOMPLETE_FOLDER -> R.string.err_dump_incomplete
        DumpVerifier.ErrorCode.UNREADABLE, DumpVerifier.ErrorCode.NONE -> R.string.err_dump_unreadable
        DumpVerifier.ErrorCode.NO_SPACE -> R.string.err_dump_no_space
    })

    private fun describeFiles(context: Context, path: String, bytes: Long, count: Int, kind: DumpVerifier.DumpKind): String {
        val name = File(path).name.ifBlank { path }
        val size = context.getString(R.string.unit_gb, H.gb(bytes / 1_073_741_824.0))
        val what = if (kind == DumpVerifier.DumpKind.NUP_FILE || count <= 1) size
        else context.resources.getQuantityString(R.plurals.files_count, count, count) + context.getString(R.string.list_separator) + size
        return context.getString(R.string.setup_files_ok_body, name, what)
    }

    /** Player-language title and explanation for one readiness check, with the measured value. */
    fun checkText(
        context: Context,
        check: DeviceReadinessChecker.CheckResult,
        report: DeviceReadinessChecker.ReadinessReport,
        profile: DeviceReadinessChecker.DeviceProfile
    ): Pair<String, String> {
        val ok = check.severity == CheckSeverity.PASS
        val gbFree = H.gb(report.freeStorageGb)
        return when (check.id) {
            "abi" -> context.getString(R.string.check_abi_title) to context.getString(if (ok) R.string.check_abi_ok else R.string.check_abi_bad)
            "api" -> context.getString(R.string.check_api_title) to
                context.getString(if (ok) R.string.check_api_ok else R.string.check_api_bad, profile.androidApiLevel)
            "ram" -> context.getString(R.string.check_ram_title) to
                context.getString(if (ok) R.string.check_ram_ok else R.string.check_ram_bad, H.gb(report.ramGb))
            "gpu" -> context.getString(R.string.check_gpu_title) to when (report.tier) {
                DeviceReadinessChecker.DeviceTier.TIER_1 -> context.getString(R.string.check_gpu_tier1)
                DeviceReadinessChecker.DeviceTier.TIER_2 -> context.getString(R.string.check_gpu_tier2)
                DeviceReadinessChecker.DeviceTier.UNSUPPORTED -> context.getString(R.string.check_gpu_bad, profile.socName)
            }
            "storage" -> {
                val recommended = if (profile.hasInstalledPack) DeviceReadinessChecker.WARN_INSTALLED_FREE_STORAGE_GB
                else DeviceReadinessChecker.RECOMMENDED_FREE_STORAGE_GB
                val minimum = if (profile.hasInstalledPack) DeviceReadinessChecker.MIN_INSTALLED_FREE_STORAGE_GB
                else DeviceReadinessChecker.MIN_FREE_STORAGE_GB
                // (before the build: the copy states what the build and the prepare need, the measured peak plus a margin)
                context.getString(R.string.check_storage_title) to if (!profile.hasInstalledPack) when (check.severity) {
                    CheckSeverity.PASS -> context.getString(R.string.check_storage_need_ok, gbFree, H.gbSmart(minimum))
                    CheckSeverity.WARN -> context.getString(R.string.check_storage_need_warn, gbFree, H.gbSmart(minimum), H.gbWhole(recommended))
                    CheckSeverity.BLOCK -> context.getString(R.string.check_storage_need_bad, gbFree, H.gbSmart(minimum))
                } else when (check.severity) {
                    CheckSeverity.PASS -> context.getString(R.string.check_storage_ok, gbFree)
                    CheckSeverity.WARN -> context.getString(R.string.check_storage_warn, gbFree, H.gbWhole(recommended))
                    CheckSeverity.BLOCK -> context.getString(R.string.check_storage_bad, gbFree, H.gbSmart(minimum))
                }
            }
            "thermal" -> context.getString(R.string.check_thermal_title) to context.getString(when (check.severity) {
                CheckSeverity.PASS -> R.string.check_thermal_ok
                // (the checker reports both heat levels as WARN: the headroom tells them apart)
                CheckSeverity.WARN -> if (profile.thermalHeadroom >= DeviceReadinessChecker.THERMAL_BLOCK_HEADROOM) R.string.check_thermal_hot
                    else R.string.check_thermal_warm
                CheckSeverity.BLOCK -> R.string.check_thermal_hot
            })
            "page_size" -> context.getString(R.string.check_page_title) to
                if (ok) context.getString(R.string.check_page_ok, profile.pageSizeBytes / 1024) else context.getString(R.string.check_page_16k)
            else -> check.title to check.message
        }
    }
}
