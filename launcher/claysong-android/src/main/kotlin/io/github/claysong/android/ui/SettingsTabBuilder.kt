// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.app.Dialog
import android.content.Context
import android.view.View
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.appcompat.app.AlertDialog
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.display.HdrDisplayHelper
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.PrepareSteps
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.SaveManager
import io.github.claysong.launchercore.ThemeEngine
import io.github.claysong.launchercore.TouchControllerModel
import java.io.File
import kotlin.math.roundToInt

/**
 * Callbacks from the Settings pages back to [MainLauncherActivity].
 */
interface SettingsTabCallbacks {
    fun onPresetApplied(tier: PresetCatalog.PresetTier)
    fun onOpenTouchLayoutEditor()
    fun onThemeChanged(mode: ThemeEngine.ThemeMode)
    fun onLanguageChanged(lang: String)
    fun onBackupSaves()
    fun onImportPcSave()
    fun onRestoreBackup(entry: SaveManager.BackupEntry)
    fun onSettingsMutated()
    fun onSettingsLayoutChanged() {}
    fun onOpenSettingsPage(page: SettingsPage) {}
    fun onPrecompileShaders() {}
    fun onImportShaderCache() {}
    fun onReclaimShaderSeed() {}
    fun onClearShaderCache() {}
    fun onBack() {}
}

/** The Settings index and its five pages (ROADMAP 3 and 4.4). */
enum class SettingsPage { INDEX, GRAPHICS, DISPLAY, CONTROLS, APPEARANCE, ADVANCED }

/**
 * Builds the Settings index or one of its pages. Every setting has a player name and, where useful, a one-line note on what it
 * does and what it costs. Dependent options appear only while their parent is on.
 */
object SettingsTabBuilder {

    private val H = LauncherUiHelpers

    val LANGUAGES = listOf(
        "en" to "English", "es" to "Español", "fr" to "Français", "de" to "Deutsch",
        "pt" to "Português", "it" to "Italiano", "ja" to "日本語"
    )

    fun build(
        context: Context,
        settings: ClaysongSettingsStore,
        displayRefreshHz: Int,
        backups: List<SaveManager.BackupEntry>,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        supportedRefreshRatesHz: List<Int> = listOf(displayRefreshHz),
        trackDialog: (Dialog) -> Unit = {},
        isFoldableDevice: Boolean = false,
        page: SettingsPage = SettingsPage.INDEX,
        dataDir: File? = null,
        shaderReport: ShaderCacheManager.ShaderCacheReport? = null,
        displaySupportsHdr10: Boolean = false,
        autoHdrPeakNits: Int = HdrDisplayHelper.autoHdrPeakNits(null)
    ): View {
        val titleRes = when (page) {
            SettingsPage.INDEX -> R.string.settings_title
            SettingsPage.GRAPHICS -> R.string.settings_graphics
            SettingsPage.DISPLAY -> R.string.settings_display
            SettingsPage.CONTROLS -> R.string.settings_controls
            SettingsPage.APPEARANCE -> R.string.settings_appearance
            SettingsPage.ADVANCED -> R.string.settings_advanced
        }
        val header = H.pageHeader(context, context.getString(titleRes), palette) { callbacks.onBack() }
        return H.page(context, header) {
            when (page) {
                SettingsPage.INDEX -> index(context, this, settings, supportedRefreshRatesHz, callbacks, palette, isFoldableDevice)
                SettingsPage.GRAPHICS -> graphics(context, this, settings, callbacks, palette, isFoldableDevice, shaderReport)
                SettingsPage.DISPLAY -> display(context, this, settings, supportedRefreshRatesHz, callbacks, palette, displaySupportsHdr10, autoHdrPeakNits)
                SettingsPage.CONTROLS -> controls(context, this, settings, callbacks, palette, trackDialog)
                SettingsPage.APPEARANCE -> appearance(context, this, settings, callbacks, palette)
                SettingsPage.ADVANCED -> advanced(context, this, settings, callbacks, palette, trackDialog,
                    dataDir?.let { EngineConfigWriter.testOverrides(it) }.orEmpty())
            }
        }
    }

    // --- Index ---

    private fun index(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        rates: List<Int>,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette,
        isFoldableDevice: Boolean
    ) {
        root.addView(H.spacer(context, 8))
        val presetState = if (settings.customizedSettings().isEmpty()) presetLabel(context, settings.preset)
            else context.getString(R.string.preset_custom_name)
        val graphicsSummary = when {
            gameSetsResolution(settings) -> context.getString(R.string.settings_graphics_summary_original, presetState)
            isFoldableDevice -> context.getString(R.string.settings_graphics_summary_fold, presetState,
                settings.coverScalePct, settings.innerScalePct)
            else -> context.getString(R.string.settings_graphics_summary, presetState, settings.internalScalePct)
        }
        root.addView(H.navRow(context, R.drawable.ic_cs_graphics, context.getString(R.string.settings_graphics),
            graphicsSummary, palette
        ) { callbacks.onOpenSettingsPage(SettingsPage.GRAPHICS) })
        val cap = settings.fpsCap   // (the stored cap runs, even when this display's list lacks it)
        root.addView(H.navRow(context, R.drawable.ic_cs_display, context.getString(R.string.settings_display),
            context.getString(R.string.settings_display_summary, fpsLabel(context, cap), hdrLabel(context, settings.hdrMode).lowercase()), palette
        ) { callbacks.onOpenSettingsPage(SettingsPage.DISPLAY) })
        root.addView(H.navRow(context, R.drawable.ic_cs_gamepad, context.getString(R.string.settings_controls),
            context.getString(if (settings.inputMode == TouchControllerModel.InputMode.PAD_ONLY) R.string.settings_controls_summary_pad
            else R.string.settings_controls_summary_touch), palette
        ) { callbacks.onOpenSettingsPage(SettingsPage.CONTROLS) })
        root.addView(H.navRow(context, R.drawable.ic_cs_palette, context.getString(R.string.settings_appearance),
            themeLabel(context, settings.themeMode) + context.getString(R.string.list_separator) + languageLabel(context, settings.language), palette
        ) { callbacks.onOpenSettingsPage(SettingsPage.APPEARANCE) })
        root.addView(H.navRow(context, R.drawable.ic_cs_flask, context.getString(R.string.settings_advanced),
            context.getString(R.string.settings_advanced_summary), palette
        ) { callbacks.onOpenSettingsPage(SettingsPage.ADVANCED) })
    }

    // --- Graphics ---

    private fun graphics(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette,
        isFoldableDevice: Boolean,
        shaderReport: ShaderCacheManager.ShaderCacheReport?
    ) {
        val pct: (Float) -> String = { context.getString(R.string.unit_percent, it.toInt()) }
        root.addView(H.sectionHeader(context, context.getString(R.string.gfx_section_quality), palette))
        root.addView(H.glassCard(context, palette) {
            // (a changed preset setting shows Custom, a chip of its own; picking a preset again asks before it overwrites them)
            val changed = settings.customizedSettings()
            val tiers: List<Pair<PresetCatalog.PresetTier?, String>> = PresetCatalog.PresetTier.entries.map { it to presetLabel(context, it) }
            addView(H.labeledControl(context, context.getString(R.string.gfx_preset), H.segmentedChips(
                context = context,
                options = if (changed.isEmpty()) tiers else tiers + (null to context.getString(R.string.preset_custom_name)),
                selected = settings.preset.takeIf { changed.isEmpty() },
                palette = palette
            ) { tier -> tier?.let(callbacks::onPresetApplied) },
                if (changed.isEmpty()) presetNote(context, settings.preset, palette, context.getString(R.string.gfx_preset_note))
                else H.expandableNote(context, context.getString(R.string.preset_custom_note, presetLabel(context, settings.preset),
                    presetSettingLabels(context, changed)), context.getString(R.string.gfx_preset_note), palette), palette))
            addView(H.divider(context, palette))
            // Original: the screen-aspect path and native HUD are off, so HOS_SCREEN_SCALE_PCT is not read
            val gameRes = gameSetsResolution(settings)
            if (gameRes) {
                addView(H.note(context, context.getString(R.string.gfx_res_original), palette))
                addView(H.divider(context, palette))
            }
            if (isFoldableDevice) {
                if (!gameRes) {
                    addView(H.sliderRow(context, context.getString(R.string.gfx_res_cover), PresetCatalog.MIN_SCALE_PCT.toFloat(), 100f, 5f,
                        settings.coverScalePct.toFloat(), pct, palette) { v ->
                        settings.coverScalePct = v.toInt()
                        callbacks.onSettingsMutated()
                    })
                    addView(H.sliderRow(context, context.getString(R.string.gfx_res_inner), PresetCatalog.MIN_SCALE_PCT.toFloat(), 100f, 5f,
                        settings.innerScalePct.toFloat(), pct, palette,
                        note = context.getString(R.string.gfx_res_note) + " " + context.getString(R.string.gfx_res_fold_note)) { v ->
                        settings.innerScalePct = v.toInt()
                        callbacks.onSettingsMutated()
                    })
                    addView(H.divider(context, palette))
                }
                addView(H.sliderRow(context, context.getString(R.string.gfx_fov_cover), ClaysongSettingsStore.MIN_FOV.toFloat(), ClaysongSettingsStore.MAX_FOV.toFloat(), 5f,
                    settings.coverFov.toFloat(), pct, palette) { v ->
                    settings.coverFov = v.toInt()
                    callbacks.onSettingsMutated()
                })
                addView(H.sliderRow(context, context.getString(R.string.gfx_fov_inner), ClaysongSettingsStore.MIN_FOV.toFloat(), ClaysongSettingsStore.MAX_FOV.toFloat(), 5f,
                    settings.innerFov.toFloat(), pct, palette, note = context.getString(R.string.gfx_fov_note, 100)) { v ->
                    settings.innerFov = v.toInt()
                    callbacks.onSettingsMutated()
                })
            } else {
                if (!gameRes) {
                    addView(H.sliderRow(context, context.getString(R.string.gfx_res_internal), PresetCatalog.MIN_SCALE_PCT.toFloat(), 100f, 5f,
                        settings.internalScalePct.toFloat(), pct, palette, note = context.getString(R.string.gfx_res_note)) { v ->
                        settings.internalScalePct = v.toInt()
                        settings.coverScalePct = v.toInt()
                        callbacks.onSettingsMutated()
                    })
                    addView(H.divider(context, palette))
                }
                addView(H.sliderRow(context, context.getString(R.string.gfx_fov), ClaysongSettingsStore.MIN_FOV.toFloat(), ClaysongSettingsStore.MAX_FOV.toFloat(), 5f,
                    settings.candybarFov.toFloat(), pct, palette, note = context.getString(R.string.gfx_fov_note, 100)) { v ->
                    settings.candybarFov = v.toInt()
                    callbacks.onSettingsMutated()
                })
            }
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.gfx_section_image), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, context.getString(R.string.gfx_upscaler), H.segmentedChips(
                context = context,
                options = listOf(
                    PresetCatalog.UpscalerMode.SGSR to context.getString(R.string.upscaler_sgsr),
                    PresetCatalog.UpscalerMode.SGSR2 to context.getString(R.string.upscaler_sgsr2),
                    PresetCatalog.UpscalerMode.BILINEAR to context.getString(R.string.upscaler_bilinear)
                ),
                selected = settings.upscaler,
                palette = palette
            ) { mode ->
                settings.upscaler = mode
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.gfx_upscaler_note), palette))
            addView(H.sliderRow(context, context.getString(R.string.gfx_sharpness), 0f, 100f, 10f,
                settings.rcasSharpness.toFloat(), pct, palette) { v ->
                settings.rcasSharpness = v.toInt()
                settings.sharpness = v / 100f
                callbacks.onSettingsMutated()
            })
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.gfx_aniso), H.chipRow(
                context = context,
                options = listOf(
                    -1 to context.getString(R.string.aniso_auto),
                    1 to context.getString(R.string.aniso_1x),
                    4 to context.getString(R.string.aniso_4x),
                    8 to context.getString(R.string.aniso_8x)
                ),
                selected = settings.anisoOverride,
                palette = palette
            ) { value ->
                settings.anisoOverride = value
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.gfx_aniso_note), palette))
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.gfx_tex_lod_bias), H.segmentedChips(
                context = context,
                options = listOf(
                    0 to context.getString(R.string.lod_bias_0),
                    -50 to context.getString(R.string.lod_bias_neg50)
                ),
                selected = settings.texLodBiasCenti,
                palette = palette
            ) { value ->
                settings.texLodBiasCenti = value
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.gfx_tex_lod_bias_note), palette))
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.gfx_grass_distance), H.segmentedChips(
                context = context,
                options = listOf(
                    5 to context.getString(R.string.grass_none),
                    4 to context.getString(R.string.grass_phone),
                    0 to context.getString(R.string.grass_full)
                ),
                selected = settings.grassDistance,
                palette = palette
            ) { value ->
                settings.grassDistance = value
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.gfx_grass_distance_note), palette))
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.gfx_shadows), H.segmentedChips(
                context = context,
                options = listOf(
                    64 to context.getString(R.string.shadow_lowest),   // (Potato)
                    512 to context.getString(R.string.shadow_low),
                    768 to context.getString(R.string.shadow_medium),
                    1024 to context.getString(R.string.shadow_1024),   // (kept: installs set to 1024 must still see their choice)
                    1536 to context.getString(R.string.shadow_high),
                    0 to context.getString(R.string.shadow_game)
                ),
                selected = settings.shadowRes,
                palette = palette
            ) { res ->
                settings.shadowRes = res
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.gfx_shadows_note), palette))
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.gfx_hud), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, "", H.segmentedChips(
                context = context,
                options = listOf(
                    PresetCatalog.PerfHudLevel.OFF to context.getString(R.string.perf_hud_off),
                    PresetCatalog.PerfHudLevel.COMPACT to context.getString(R.string.perf_hud_compact),
                    PresetCatalog.PerfHudLevel.FULL to context.getString(R.string.perf_hud_full)
                ),
                selected = settings.perfHudLevel,
                palette = palette
            ) { hud ->
                settings.perfHudLevel = hud
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.gfx_hud_note), palette))
        })

        // (the report is the activity's, made off the main thread: inspect() asks the engine for the cache key and walks
        // the caches, and each setting tap rebuilt this page with it on the main thread: a settings freeze)
        val (shaderTone, shaderStatusText) = when (shaderReport?.state) {
            null -> StatusTone.INFO to context.getString(R.string.setup_files_checking)
            ShaderCacheManager.ShaderCacheState.READY -> {
                val msg = if (shaderReport.totalBytes >= 1024L * 1024L) {
                    val mb = String.format(java.util.Locale.getDefault(), "%.1f", shaderReport.totalBytes / 1_048_576.0)
                    context.getString(R.string.shader_status_ready_size, mb)
                } else {
                    context.getString(R.string.shader_status_ready)
                }
                StatusTone.OK to msg
            }
            ShaderCacheManager.ShaderCacheState.DRIVER_MISMATCH ->
                StatusTone.WARN to context.getString(R.string.shader_status_driver_mismatch)
            ShaderCacheManager.ShaderCacheState.INCOMPLETE ->
                StatusTone.INFO to context.getString(R.string.shader_status_incomplete)
            ShaderCacheManager.ShaderCacheState.MISSING ->
                StatusTone.INFO to context.getString(R.string.shader_status_missing)
        }
        val activeShaderJob = PrepareJobService.state.value
        val shaderJobActive = activeShaderJob.jobKind == PrepareJobService.JobKind.SHADERS &&
            activeShaderJob.phase in GameStatus.ACTIVE_PHASES
        root.addView(H.sectionHeader(context, context.getString(R.string.gfx_section_shaders), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.spacer(context, 4))
            addView(H.banner(context, shaderTone, shaderStatusText, palette))
            if (shaderJobActive) {
                if (activeShaderJob.isResuming) {
                    addView(H.banner(context, StatusTone.INFO, context.getString(R.string.shader_status_resuming), palette))
                }
                // (the engine counts its six steps from the seed: index into PrepareSteps.IDS)
                val at = activeShaderJob.stepIdx.takeIf { activeShaderJob.stepTotal == PrepareSteps.IDS.size - 1 && it in 1 until PrepareSteps.IDS.size }
                if (at != null) {
                    addView(H.note(context, context.getString(R.string.prepare_step_counter, at + 1, PrepareSteps.IDS.size) + " · " +
                        context.getString(PrepareSteps.labelRes(PrepareSteps.IDS[at])), palette))
                }
                addView(H.spacer(context, 8))
            }
            addView(H.fullWidth(H.button(
                context,
                context.getString(R.string.gfx_shaders_precompile),
                if (shaderReport?.state == ShaderCacheManager.ShaderCacheState.READY) ButtonKind.SECONDARY else ButtonKind.PRIMARY,
                palette,
                R.drawable.ic_cs_graphics
            ) { callbacks.onPrecompileShaders() }))
            addView(H.fullWidth(H.button(
                context,
                context.getString(R.string.shader_action_import),
                ButtonKind.SECONDARY,
                palette,
                R.drawable.ic_cs_folder
            ) { callbacks.onImportShaderCache() }, topMarginDp = 8))
            if (shaderReport != null && shaderReport.hasPreparedMarker && shaderReport.hasShaderSeed) {
                val seedMb = ((shaderReport.seedBytes + 524_288L) / 1_048_576L).coerceAtLeast(1L)
                addView(H.fullWidth(H.button(
                    context,
                    context.getString(R.string.gfx_shaders_reclaim_seed, seedMb),
                    ButtonKind.SECONDARY,
                    palette,
                    R.drawable.ic_cs_trash
                ) { callbacks.onReclaimShaderSeed() }, topMarginDp = 8))
            }
            addView(H.fullWidth(H.button(
                context,
                context.getString(R.string.gfx_shaders_clear),
                ButtonKind.QUIET,
                palette,
                R.drawable.ic_cs_trash
            ) { callbacks.onClearShaderCache() }, topMarginDp = 4))
        })
    }

    // --- Display ---

    private fun display(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        rates: List<Int>,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette,
        displaySupportsHdr10: Boolean,
        autoHdrPeakNits: Int
    ) {
        // (a stored cap this display does not offer, e.g. 40 set on 120 Hz now at 60 Hz, still runs: shown as its own chip)
        val caps = PresetCatalog.availableFpsCaps(rates).let { c ->
            if (settings.fpsCap in c) c else listOf(0) + (c.drop(1) + settings.fpsCap).sortedDescending()
        }
        root.addView(H.sectionHeader(context, context.getString(R.string.disp_section_rate), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, context.getString(R.string.disp_fps_limit), H.chipRow(
                context = context,
                options = caps.map { it to fpsLabel(context, it) },
                selected = settings.fpsCap,
                palette = palette
            ) { cap ->
                settings.fpsCap = cap
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.disp_fps_note, hzLabel(context, rates)), palette))
            addView(H.divider(context, palette))
            addView(H.switchRow(context, context.getString(R.string.disp_match_rate), context.getString(R.string.disp_match_rate_note),
                settings.frameRateVote, palette) { checked ->
                settings.frameRateVote = checked
                callbacks.onSettingsMutated()
            })
        })

        val hdrNote = if (displaySupportsHdr10) {
            context.getString(R.string.disp_hdr_note_supported, autoHdrPeakNits)
        } else {
            context.getString(R.string.disp_hdr_note_unsupported)
        }
        root.addView(H.sectionHeader(context, context.getString(R.string.disp_section_hdr), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, "", H.chipRow(
                context = context,
                options = listOf(
                    PresetCatalog.HdrMode.OFF to context.getString(R.string.hdr_off),
                    PresetCatalog.HdrMode.AUTO to context.getString(R.string.hdr_auto),
                    PresetCatalog.HdrMode.ON to context.getString(R.string.hdr_on_expanded),
                    PresetCatalog.HdrMode.NATIVE to context.getString(R.string.hdr_native)
                ),
                selected = settings.hdrMode,
                palette = palette
            ) { mode ->
                settings.hdrMode = mode
                callbacks.onSettingsLayoutChanged()
            }, hdrNote, palette))

            // (Auto on a screen without HDR10 is SDR: the HDR sliders would do nothing)
            if (settings.hdrMode != PresetCatalog.HdrMode.OFF && (displaySupportsHdr10 || settings.hdrMode != PresetCatalog.HdrMode.AUTO)) {
                addView(H.divider(context, palette))
                val paperWhiteAutoSentinel = (ClaysongSettingsStore.MIN_HDR_PAPER_WHITE_NITS - ClaysongSettingsStore.STEP_HDR_PAPER_WHITE_NITS).toFloat()
                val initialPaperWhite = if (settings.hdrPaperWhiteNits == 0) {
                    paperWhiteAutoSentinel
                } else {
                    settings.hdrPaperWhiteNits.toFloat()
                }
                addView(H.sliderRow(
                    context = context,
                    title = context.getString(R.string.disp_hdr_paper_white),
                    valueFrom = paperWhiteAutoSentinel,
                    valueTo = ClaysongSettingsStore.MAX_HDR_PAPER_WHITE_NITS.toFloat(),
                    stepSize = ClaysongSettingsStore.STEP_HDR_PAPER_WHITE_NITS.toFloat(),
                    initialValue = initialPaperWhite,
                    formatter = { v ->
                        val nits = v.roundToInt()
                        if (nits < ClaysongSettingsStore.MIN_HDR_PAPER_WHITE_NITS) {
                            context.getString(R.string.hdr_auto_nits, HdrDisplayHelper.DEFAULT_AUTO_PAPER_WHITE_NITS)
                        } else {
                            context.getString(R.string.hdr_value_nits, nits)
                        }
                    },
                    palette = palette,
                    note = context.getString(R.string.disp_hdr_paper_white_note)
                ) { v ->
                    val nits = v.roundToInt()
                    settings.hdrPaperWhiteNits = if (nits < ClaysongSettingsStore.MIN_HDR_PAPER_WHITE_NITS) 0 else nits
                    callbacks.onSettingsMutated()
                })

                val peakAutoSentinel = (ClaysongSettingsStore.MIN_HDR_PEAK_NITS - ClaysongSettingsStore.STEP_HDR_PEAK_NITS).toFloat()
                val initialPeak = if (settings.hdrPeakBrightnessNits == 0) {
                    peakAutoSentinel
                } else {
                    settings.hdrPeakBrightnessNits.toFloat()
                }
                addView(H.sliderRow(
                    context = context,
                    title = context.getString(R.string.disp_hdr_peak_brightness),
                    valueFrom = peakAutoSentinel,
                    valueTo = ClaysongSettingsStore.MAX_HDR_PEAK_NITS.toFloat(),
                    stepSize = ClaysongSettingsStore.STEP_HDR_PEAK_NITS.toFloat(),
                    initialValue = initialPeak,
                    formatter = { v ->
                        val nits = v.roundToInt()
                        if (nits < ClaysongSettingsStore.MIN_HDR_PEAK_NITS) {
                            context.getString(R.string.hdr_auto_nits, autoHdrPeakNits)
                        } else {
                            context.getString(R.string.hdr_value_nits, nits)
                        }
                    },
                    palette = palette,
                    note = context.getString(R.string.disp_hdr_peak_brightness_note)
                ) { v ->
                    val nits = v.roundToInt()
                    settings.hdrPeakBrightnessNits = if (nits < ClaysongSettingsStore.MIN_HDR_PEAK_NITS) 0 else nits
                    callbacks.onSettingsMutated()
                })

                addView(H.sliderRow(
                    context = context,
                    title = context.getString(R.string.disp_hdr_contrast),
                    valueFrom = ClaysongSettingsStore.MIN_HDR_CONTRAST_PCT.toFloat(),
                    valueTo = ClaysongSettingsStore.MAX_HDR_CONTRAST_PCT.toFloat(),
                    stepSize = ClaysongSettingsStore.STEP_HDR_CONTRAST_PCT.toFloat(),
                    initialValue = settings.hdrContrastPct.toFloat(),
                    formatter = { v -> context.getString(R.string.unit_percent, v.roundToInt()) },
                    palette = palette,
                    note = context.getString(R.string.disp_hdr_contrast_note)
                ) { v ->
                    settings.hdrContrastPct = v.roundToInt()
                    callbacks.onSettingsMutated()
                })
            }
        })
    }

    // --- Controls ---

    private fun controls(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette,
        trackDialog: (Dialog) -> Unit
    ) {
        val touch = settings.inputMode == TouchControllerModel.InputMode.TOUCH_GAMEPAD
        root.addView(H.sectionHeader(context, context.getString(R.string.ctl_section_input), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, context.getString(R.string.ctl_input), H.segmentedChips(
                context = context,
                options = listOf(
                    TouchControllerModel.InputMode.TOUCH_GAMEPAD to context.getString(R.string.input_touch),
                    TouchControllerModel.InputMode.PAD_ONLY to context.getString(R.string.input_pad)
                ),
                selected = settings.inputMode,
                palette = palette
            ) { mode ->
                if (settings.inputMode != mode) {
                    settings.inputMode = mode
                    callbacks.onSettingsLayoutChanged()
                }
            }, palette = palette))
        })

        if (touch) {
            root.addView(H.sectionHeader(context, context.getString(R.string.ctl_section_touch), palette))
            root.addView(H.glassCard(context, palette) {
                addView(H.switchRow(context, context.getString(R.string.ctl_autohide), context.getString(R.string.ctl_autohide_note),
                    settings.autoHideTouch, palette) { checked ->
                    settings.autoHideTouch = checked
                    callbacks.onSettingsMutated()
                })
                addView(H.switchRow(context, context.getString(R.string.ctl_touch_haptics), context.getString(R.string.ctl_touch_haptics_note),
                    settings.touchHapticsEnabled, palette) { checked ->
                    settings.touchHapticsEnabled = checked
                    callbacks.onSettingsMutated()
                })
                addView(H.sliderRow(context, context.getString(R.string.ctl_touch_size), 0.5f, 2.0f, 0.05f, settings.touchScale,
                    { context.getString(R.string.unit_percent, (it * 100).toInt()) }, palette) { v ->
                    settings.touchScale = v
                    callbacks.onSettingsMutated()
                })
                addView(H.sliderRow(context, context.getString(R.string.ctl_touch_opacity), 0.15f, 1.0f, 0.05f, settings.touchOpacity,
                    { context.getString(R.string.unit_percent, (it * 100).toInt()) }, palette) { v ->
                    settings.touchOpacity = v
                    callbacks.onSettingsMutated()
                })
                addView(H.fullWidth(H.primaryButton(context, context.getString(R.string.controls_edit_layout), palette, R.drawable.ic_cs_touch) {
                    callbacks.onOpenTouchLayoutEditor()
                }, topMarginDp = 8))
                addView(H.spacer(context, 4))
                addView(H.divider(context, palette))
                addView(H.switchRow(context, context.getString(R.string.ctl_notes), context.getString(R.string.ctl_notes_note),
                    settings.fluteOverlayEnabled, palette) { checked ->
                    settings.fluteOverlayEnabled = checked
                    callbacks.onSettingsMutated()
                })
            })
        }

        root.addView(H.sectionHeader(context, context.getString(R.string.ctl_section_pad), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, context.getString(R.string.ctl_glyphs), H.chipRow(
                context = context,
                options = listOf(
                    ClaysongSettingsStore.GlyphPreference.AUTO to context.getString(R.string.glyph_auto),
                    ClaysongSettingsStore.GlyphPreference.XBOX to context.getString(R.string.glyph_xbox),
                    ClaysongSettingsStore.GlyphPreference.PLAYSTATION to context.getString(R.string.glyph_playstation),
                    ClaysongSettingsStore.GlyphPreference.SWITCH_STYLE to context.getString(R.string.glyph_switch)
                ),
                selected = settings.gamepadGlyphSet,
                palette = palette
            ) { pref ->
                settings.gamepadGlyphSet = pref
                callbacks.onSettingsLayoutChanged()
            }, palette = palette))
            addView(H.divider(context, palette))
            addView(H.valueRow(context, context.getString(R.string.ctl_swap), swapSummary(context, settings), palette) {
                showSwapDialog(context, settings, callbacks, trackDialog)
            })
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.ctl_section_motion), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.switchRow(context, context.getString(R.string.controls_gyro_aiming), context.getString(R.string.ctl_gyro_note),
                settings.gyroAimingEnabled, palette) { checked ->
                if (settings.gyroAimingEnabled != checked) {
                    settings.gyroAimingEnabled = checked
                    callbacks.onSettingsLayoutChanged()
                }
            })
            if (settings.gyroAimingEnabled) {
                addView(H.sliderRow(context, context.getString(R.string.ctl_gyro_sens), 0.1f, 3.0f, 0.1f, settings.gyroSensitivity,
                    { String.format(java.util.Locale.getDefault(), "%.1f×", it) }, palette) { v ->
                    settings.gyroSensitivity = v
                    callbacks.onSettingsMutated()
                })
            }
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.ctl_rumble), H.chipRow(
                context = context,
                options = listOf(
                    GamepadManager.RumbleMode.OFF to context.getString(R.string.rumble_off),
                    GamepadManager.RumbleMode.PAD to context.getString(R.string.rumble_pad),
                    GamepadManager.RumbleMode.PHONE to context.getString(R.string.rumble_phone),
                    GamepadManager.RumbleMode.BOTH to context.getString(R.string.rumble_both)
                ),
                selected = settings.rumbleMode,
                palette = palette
            ) { mode ->
                if (settings.rumbleMode != mode) {
                    settings.rumbleMode = mode
                    callbacks.onSettingsLayoutChanged()
                }
            }, palette = palette))
            if (settings.rumbleMode != GamepadManager.RumbleMode.OFF) {
                addView(H.sliderRow(context, context.getString(R.string.ctl_rumble_strength), 0f, 1f, 0.05f, settings.rumbleIntensity,
                    { context.getString(R.string.unit_percent, (it * 100).toInt()) }, palette) { v ->
                    settings.rumbleIntensity = v
                    callbacks.onSettingsMutated()
                })
            }
        })
    }

    // --- Look and sound ---

    private fun appearance(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette
    ) {
        root.addView(H.sectionHeader(context, context.getString(R.string.app_section_theme), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, "", H.chipRow(
                context = context,
                options = listOf(
                    ThemeEngine.ThemeMode.AUTO, ThemeEngine.ThemeMode.TERRACOTTA, ThemeEngine.ThemeMode.SUNRISE,
                    ThemeEngine.ThemeMode.MEADOW, ThemeEngine.ThemeMode.DUSK
                ).map { it to themeLabel(context, it) },
                selected = settings.themeMode,
                palette = palette
            ) { mode -> callbacks.onThemeChanged(mode) }, context.getString(R.string.app_theme_note), palette))
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.app_section_language), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.labeledControl(context, "", H.chipRow(
                context = context,
                options = listOf("system" to context.getString(R.string.lang_system)) + LANGUAGES,
                selected = settings.language,
                palette = palette
            ) { lang -> callbacks.onLanguageChanged(lang) }, palette = palette))
        })
    }

    // --- Advanced ---

    private fun advanced(
        context: Context,
        root: LinearLayout,
        settings: ClaysongSettingsStore,
        callbacks: SettingsTabCallbacks,
        palette: ClaysongUiPalette,
        trackDialog: (Dialog) -> Unit,
        testOverrides: Map<String, String> = emptyMap()
    ) {
        // Debug builds: env_test_overrides.txt wins over the settings, so the controls show what runs
        val ovBool: (String, Boolean) -> Boolean = { key, stored -> testOverrides[key]?.let { it.trim() == "1" } ?: stored }
        val ovInt: (String, Int) -> Int = { key, stored -> testOverrides[key]?.trim()?.toIntOrNull() ?: stored }
        if (testOverrides.isNotEmpty()) {
            root.addView(H.glassCard(context, palette) {
                addView(H.note(context, context.getString(R.string.debug_overrides_active, testOverrides.size,
                    testOverrides.entries.joinToString(", ") { (k, v) -> "$k=$v" }), palette).apply {
                    setPadding(H.dp(context, 4), H.dp(context, 4), H.dp(context, 4), H.dp(context, 4))
                })
            })
        }
        root.addView(H.sectionHeader(context, context.getString(R.string.adv_section_perf_memory), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.switchRow(context, context.getString(R.string.adv_present_event_wait),
                context.getString(R.string.adv_present_event_wait_note), ovBool("HOS_PRESENT_EVENT_WAIT", settings.presentEventWait), palette) { checked ->
                settings.presentEventWait = checked
                callbacks.onSettingsMutated()
            })
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.adv_batch_split), H.segmentedChips(
                context = context,
                options = listOf(
                    PresetCatalog.BatchSplitProfile.DEFAULT to context.getString(R.string.batch_default),
                    PresetCatalog.BatchSplitProfile.FAST to context.getString(R.string.batch_fast),
                    PresetCatalog.BatchSplitProfile.AGGRESSIVE to context.getString(R.string.batch_aggressive)
                ),
                selected = settings.batchSplitProfile,
                palette = palette
            ) { profile ->
                settings.batchSplitProfile = profile
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.adv_batch_split_note), palette))
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.adv_tex_hard_cap), H.chipRow(
                context = context,
                options = listOf(
                    640 to context.getString(R.string.unit_mb, 640),
                    768 to context.getString(R.string.unit_mb, 768),
                    896 to context.getString(R.string.unit_mb, 896),
                    1152 to context.getString(R.string.unit_mb_12gb_plus, 1152),
                    0 to context.getString(R.string.tex_cap_adaptive)
                ),
                selected = ovInt("RX_VK_TEX_HARD_CAP_MB", settings.texHardCapMb),
                palette = palette
            ) { cap ->
                settings.texHardCapMb = cap
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.adv_tex_hard_cap_note), palette))
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.adv_far_shadow_halfrate), H.segmentedChips(
                context = context,
                options = listOf(
                    0 to context.getString(R.string.shadow_halfrate_off),
                    2 to context.getString(R.string.shadow_halfrate_far)
                ),
                selected = ovInt("RX_VK_PHONE_SHADOW_HALFRATE", settings.farShadowHalfRate),
                palette = palette
            ) { mode ->
                settings.farShadowHalfRate = mode
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.adv_far_shadow_halfrate_note), palette))
            addView(H.divider(context, palette))
            addView(H.labeledControl(context, context.getString(R.string.adv_cpu_pin), H.segmentedChips(
                context = context,
                options = listOf(
                    PresetCatalog.CpuPinProfile.STANDARD to context.getString(R.string.cpu_pin_standard),
                    PresetCatalog.CpuPinProfile.ECO to context.getString(R.string.cpu_pin_eco)
                ),
                selected = settings.cpuPinProfile,
                palette = palette
            ) { profile ->
                settings.cpuPinProfile = profile
                callbacks.onSettingsLayoutChanged()
            }, context.getString(R.string.adv_cpu_pin_note), palette))
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.adv_section_experiments), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.note(context, context.getString(R.string.adv_experiments_note), palette).apply {
                setPadding(H.dp(context, 4), H.dp(context, 4), H.dp(context, 4), H.dp(context, 4))
            })
            addView(H.switchRow(context, context.getString(R.string.adv_shadows), null, settings.simplifiedShadows, palette) { checked ->
                settings.simplifiedShadows = checked
                callbacks.onSettingsMutated()
            })
            addView(H.switchRow(context, context.getString(R.string.adv_fast_math), null, ovBool("RX_VK_FAST_MATH", settings.simplifiedFastMathAggressive), palette) { checked ->
                settings.simplifiedFastMathAggressive = checked
                callbacks.onSettingsMutated()
            })
        })

        // The Optimized lossy preset's switches, one control each (0 off or the one value measured; a debug build's test
        // override shows as it runs). A change makes the Graphics preset Custom (ClaysongSettingsStore.customizedSettings)
        root.addView(H.sectionHeader(context, context.getString(R.string.adv_section_lossy), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.note(context, context.getString(R.string.adv_lossy_note), palette).apply {
                setPadding(H.dp(context, 4), H.dp(context, 4), H.dp(context, 4), H.dp(context, 4))
            })
            PresetCatalog.LossySwitch.entries.forEachIndexed { i, sw ->
                if (i > 0) addView(H.divider(context, palette))
                val now = ovInt(sw.env, settings.lossy(sw))
                if (sw.onValue == 1) {
                    addView(H.switchRow(context, context.getString(lossyTitle(sw)), context.getString(lossyNote(sw)), now != 0, palette) { on ->
                        settings.setLossy(sw, if (on) sw.onValue else 0)
                        callbacks.onSettingsMutated()
                    })
                } else {
                    addView(H.labeledControl(context, context.getString(lossyTitle(sw)), H.segmentedChips(
                        context = context,
                        options = listOf(0 to context.getString(R.string.lossy_off), sw.onValue to sw.onValue.toString()),
                        selected = now,
                        palette = palette
                    ) { v ->
                        settings.setLossy(sw, v)
                        callbacks.onSettingsLayoutChanged()
                    }, context.getString(lossyNote(sw)), palette))
                }
            }
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.adv_section_driver), palette))
        root.addView(H.glassCard(context, palette) {
            val driver = settings.customTurnipDriverPath
            addView(H.text(context, if (driver.isBlank()) context.getString(R.string.adv_driver_bundled)
            else context.getString(R.string.adv_driver_custom, driver), TextStyle.ROW_TITLE, palette.textPrimary).apply {
                setPadding(H.dp(context, 4), H.dp(context, 8), H.dp(context, 4), H.dp(context, 4))
            })
            addView(H.note(context, context.getString(R.string.adv_driver_note), palette))
            addView(H.fullWidth(H.outlinedButton(context, context.getString(R.string.adv_driver_set), palette, R.drawable.ic_cs_file) {
                showDriverDialog(context, settings, callbacks, trackDialog)
            }))
            addView(H.spacer(context, 4))
        })

        root.addView(H.sectionHeader(context, context.getString(R.string.adv_section_dev), palette))
        root.addView(H.glassCard(context, palette) {
            addView(H.switchRow(context, context.getString(R.string.adv_adb), context.getString(R.string.adv_adb_note),
                ovBool("CLAYSONG_ADB_CTL", settings.adbControlEnabled), palette) { checked ->
                settings.adbControlEnabled = checked
                callbacks.onSettingsMutated()
            })
        })
        root.addView(H.navRow(context, R.drawable.ic_cs_notes, context.getString(R.string.logs_title),
            context.getString(R.string.logs_row_detail), palette) {
            context.startActivity(android.content.Intent(context, LogsActivity::class.java))
        })
    }

    // --- Labels ---

    /** The preset leaves the resolution to the game (Original: HOS_RENDER_SCREEN_ASPECT=0), so the scale sliders do nothing. */
    fun gameSetsResolution(settings: ClaysongSettingsStore): Boolean = settings.preset.env["HOS_RENDER_SCREEN_ASPECT"] == "0"

    /** The preset-set settings' row names, joined: what Custom changed, what a preset switch overwrites. */
    fun presetSettingLabels(context: Context, settings: List<ClaysongSettingsStore.PresetSetting>): String =
        settings.joinToString(context.getString(R.string.list_separator)) { s ->
            context.getString(when (s) {
                ClaysongSettingsStore.PresetSetting.RESOLUTION -> R.string.gfx_res_internal
                ClaysongSettingsStore.PresetSetting.UPSCALER -> R.string.gfx_upscaler
                ClaysongSettingsStore.PresetSetting.SHARPNESS -> R.string.gfx_sharpness
                ClaysongSettingsStore.PresetSetting.ANISO -> R.string.gfx_aniso
                ClaysongSettingsStore.PresetSetting.TEX_LOD_BIAS -> R.string.gfx_tex_lod_bias
                ClaysongSettingsStore.PresetSetting.GRASS -> R.string.gfx_grass_distance
                ClaysongSettingsStore.PresetSetting.SHADOWS -> R.string.gfx_shadows
                ClaysongSettingsStore.PresetSetting.FAR_SHADOW_HALFRATE -> R.string.adv_far_shadow_halfrate
                ClaysongSettingsStore.PresetSetting.SIMPLER_SHADOWS -> R.string.adv_shadows
                else -> lossyTitle(s.lossy!!)
            })
        }

    /** An Optimized lossy switch's row title and note (Settings > Advanced). */
    fun lossyTitle(s: PresetCatalog.LossySwitch): Int = when (s) {
        PresetCatalog.LossySwitch.OCC_SKIP -> R.string.lossy_occ_skip
        PresetCatalog.LossySwitch.OCC_GROUP -> R.string.lossy_occ_group
        PresetCatalog.LossySwitch.OCC_MIN -> R.string.lossy_occ_min
        PresetCatalog.LossySwitch.GAME_AA -> R.string.lossy_game_aa
        PresetCatalog.LossySwitch.MESH_SHADOW_SKIP -> R.string.lossy_mesh_shadow_skip
        PresetCatalog.LossySwitch.SHADOW_CASCADES -> R.string.lossy_shadow_cascades
        PresetCatalog.LossySwitch.CUBE_DIRTY -> R.string.lossy_cube_dirty
    }

    private fun lossyNote(s: PresetCatalog.LossySwitch): Int = when (s) {
        PresetCatalog.LossySwitch.OCC_SKIP -> R.string.lossy_occ_skip_note
        PresetCatalog.LossySwitch.OCC_GROUP -> R.string.lossy_occ_group_note
        PresetCatalog.LossySwitch.OCC_MIN -> R.string.lossy_occ_min_note
        PresetCatalog.LossySwitch.GAME_AA -> R.string.lossy_game_aa_note
        PresetCatalog.LossySwitch.MESH_SHADOW_SKIP -> R.string.lossy_mesh_shadow_skip_note
        PresetCatalog.LossySwitch.SHADOW_CASCADES -> R.string.lossy_shadow_cascades_note
        PresetCatalog.LossySwitch.CUBE_DIRTY -> R.string.lossy_cube_dirty_note
    }

    fun presetLabel(context: Context, tier: PresetCatalog.PresetTier): String = context.getString(when (tier) {
        PresetCatalog.PresetTier.POTATO -> R.string.preset_potato_name
        PresetCatalog.PresetTier.SWEET_SPOT -> R.string.preset_sweetspot_name
        PresetCatalog.PresetTier.OPTIMIZED_LOSSY -> R.string.preset_lossy_name
        PresetCatalog.PresetTier.ORIGINAL -> R.string.preset_original_name
    })

    /** The preset's one short line (one line each on the landing screen, the rest under Read more). */
    fun presetShort(context: Context, tier: PresetCatalog.PresetTier): String = context.getString(when (tier) {
        PresetCatalog.PresetTier.POTATO -> R.string.preset_potato_short
        PresetCatalog.PresetTier.OPTIMIZED_LOSSY -> R.string.preset_lossy_short
        PresetCatalog.PresetTier.SWEET_SPOT -> R.string.preset_sweetspot_short
        PresetCatalog.PresetTier.ORIGINAL -> R.string.preset_original_short
    })

    /** What the preset gives up, shown under Read more; none for Full (no list of its trade-offs). */
    fun presetDescription(context: Context, tier: PresetCatalog.PresetTier): String? = when (tier) {
        PresetCatalog.PresetTier.POTATO -> context.getString(R.string.preset_potato_desc)
        PresetCatalog.PresetTier.SWEET_SPOT -> null
        // (the whole preset as measured on a Snapdragon 8 Gen 3 phone, a field and a village, 48/48 pairs: GPU and CPU work per frame,
        // in the locale's decimal form; fps gain where the GPU is the limit)
        PresetCatalog.PresetTier.OPTIMIZED_LOSSY -> java.text.NumberFormat.getNumberInstance(context.resources.configuration.locales[0]).let { nf ->
            context.getString(R.string.preset_lossy_desc, nf.format(11.4), nf.format(4.5), 8, 13)
        }
        PresetCatalog.PresetTier.ORIGINAL -> context.getString(R.string.preset_original_desc)
    }

    /** The preset's badge (the default, Optimized: recommended; Original: experimental; Potato / Full: none). */
    fun presetBadge(context: Context, tier: PresetCatalog.PresetTier): String? = when (tier) {
        PresetCatalog.PresetTier.POTATO -> null
        PresetCatalog.PresetTier.SWEET_SPOT -> null
        PresetCatalog.PresetTier.OPTIMIZED_LOSSY -> context.getString(R.string.preset_badge_recommended)
        PresetCatalog.PresetTier.ORIGINAL -> context.getString(R.string.preset_badge_experimental)
    }

    /** The badge and the short line, then Read more for the description and any [extra] (the Settings page's note). */
    fun presetNote(context: Context, tier: PresetCatalog.PresetTier, palette: ClaysongUiPalette, extra: String? = null): View =
        H.expandableNote(context, listOfNotNull(presetBadge(context, tier), presetShort(context, tier)).joinToString("\n"),
            listOfNotNull(presetDescription(context, tier), extra).joinToString("\n\n").ifBlank { null }, palette)

    fun fpsLabel(context: Context, cap: Int): String =
        if (cap == 0) context.getString(R.string.fps_uncapped) else context.getString(R.string.fps_value, cap)

    fun hdrLabel(context: Context, mode: PresetCatalog.HdrMode): String = context.getString(when (mode) {
        PresetCatalog.HdrMode.AUTO -> R.string.hdr_auto
        PresetCatalog.HdrMode.ON -> R.string.hdr_on_expanded
        PresetCatalog.HdrMode.NATIVE -> R.string.hdr_native
        PresetCatalog.HdrMode.OFF -> R.string.hdr_off
    })

    fun themeLabel(context: Context, mode: ThemeEngine.ThemeMode): String = context.getString(when (mode) {
        ThemeEngine.ThemeMode.AUTO -> R.string.theme_auto
        ThemeEngine.ThemeMode.TERRACOTTA -> R.string.theme_terracotta
        ThemeEngine.ThemeMode.SUNRISE -> R.string.theme_sunrise
        ThemeEngine.ThemeMode.MEADOW -> R.string.theme_meadow
        ThemeEngine.ThemeMode.DUSK -> R.string.theme_dusk
    })

    fun languageLabel(context: Context, tag: String): String =
        LANGUAGES.firstOrNull { it.first == tag }?.second ?: context.getString(R.string.lang_system)

    fun hzLabel(context: Context, rates: List<Int>): String =
        context.getString(R.string.disp_hz, rates.distinct().sorted().joinToString(context.getString(R.string.list_separator)))

    private fun swapSummary(context: Context, settings: ClaysongSettingsStore): String {
        val map = settings.buttonRemapMap
        val ab = map[TouchControllerModel.BTN_A] == TouchControllerModel.BTN_B
        val xy = map[TouchControllerModel.BTN_X] == TouchControllerModel.BTN_Y
        return context.getString(when {
            ab && xy -> R.string.ctl_swap_both_short
            ab -> R.string.ctl_swap_ab_short
            xy -> R.string.ctl_swap_xy_short
            else -> R.string.ctl_swap_none
        })
    }

    private fun showSwapDialog(
        context: Context,
        settings: ClaysongSettingsStore,
        callbacks: SettingsTabCallbacks,
        trackDialog: (Dialog) -> Unit
    ) {
        val currentMap = settings.buttonRemapMap
        val checked = booleanArrayOf(
            currentMap[TouchControllerModel.BTN_A] == TouchControllerModel.BTN_B,
            currentMap[TouchControllerModel.BTN_X] == TouchControllerModel.BTN_Y
        )
        val dialog = com.google.android.material.dialog.MaterialAlertDialogBuilder(context)
            .setTitle(R.string.ctl_swap)
            .setMultiChoiceItems(arrayOf(context.getString(R.string.ctl_swap_ab), context.getString(R.string.ctl_swap_xy)), checked) { _, which, isChecked ->
                checked[which] = isChecked
            }
            .setPositiveButton(R.string.action_save) { _, _ ->
                val updated = linkedMapOf<Int, Int>()
                if (checked[0]) {
                    updated[TouchControllerModel.BTN_A] = TouchControllerModel.BTN_B
                    updated[TouchControllerModel.BTN_B] = TouchControllerModel.BTN_A
                }
                if (checked[1]) {
                    updated[TouchControllerModel.BTN_X] = TouchControllerModel.BTN_Y
                    updated[TouchControllerModel.BTN_Y] = TouchControllerModel.BTN_X
                }
                settings.buttonRemapMap = updated
                callbacks.onSettingsLayoutChanged()
            }
            .setNegativeButton(R.string.action_cancel, null)
            .create()
        trackDialog(dialog)
        dialog.show()
    }

    private fun showDriverDialog(
        context: Context,
        settings: ClaysongSettingsStore,
        callbacks: SettingsTabCallbacks,
        trackDialog: (Dialog) -> Unit
    ) {
        val input = EditText(context).apply {
            hint = context.getString(R.string.adv_driver_dialog_hint)
            setText(settings.customTurnipDriverPath)
            isSingleLine = true
        }
        val frame = FrameLayout(context).apply {
            val pad = H.dp(context, 20)
            setPadding(pad, H.dp(context, 8), pad, 0)
            addView(input)
        }
        val dialog = com.google.android.material.dialog.MaterialAlertDialogBuilder(context)
            .setTitle(R.string.adv_driver_dialog_title)
            .setView(frame)
            .setPositiveButton(R.string.action_save) { _, _ ->
                settings.customTurnipDriverPath = input.text?.toString()?.trim().orEmpty()
                callbacks.onSettingsLayoutChanged()
            }
            .setNeutralButton(R.string.adv_driver_use_bundled) { _, _ ->
                settings.customTurnipDriverPath = ""
                callbacks.onSettingsLayoutChanged()
            }
            .setNegativeButton(R.string.action_cancel, null)
            .create()
        trackDialog(dialog)
        dialog.show()
    }
}
