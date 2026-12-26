// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.settings

import android.app.ActivityManager
import android.content.Context
import android.content.SharedPreferences
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.display.HdrDisplayHelper
import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.ThemeEngine
import io.github.claysong.launchercore.TouchControllerModel
import org.json.JSONObject
import java.io.File

/**
 * SharedPreferences-backed store persisting all Claysong v0.1.0 launcher,
 * graphics, display, touch/gamepad, theme, update, and developer settings.
 *
 * Also builds and atomically writes `<data_dir>/env.txt` via [EngineConfigWriter]
 * so both [io.github.claysong.android.ui.MainLauncherActivity] and
 * [io.github.claysong.android.game.ClaysongGameActivity] share the same config.
 */
class ClaysongSettingsStore(context: Context) {

    enum class GlyphPreference {
        AUTO,
        XBOX,
        PLAYSTATION,
        SWITCH_STYLE
    }

    enum class AudioLatencyMode(val envValue: String) {
        LOW("low"),
        BALANCED("balanced")
    }

    // (the launcher, :game and :prepare processes share this file: each store made reads it again when another process
    // wrote it since, so a store never serves a value from before; the launcher makes one on each return to the front)
    @Suppress("DEPRECATION")
    private val prefs: SharedPreferences =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_MULTI_PROCESS)

    private val defaultTexCapMb: Int = defaultTexHardCapMb(readTotalRamBytes(context))

    // --- Graphics & Presets ---

    var preset: PresetCatalog.PresetTier
        // (new installs land on Optimized lossy; a saved Native reads as Original, Phone and anything else as Sweet Spot)
        get() = PresetCatalog.PresetTier.fromStored(prefs.getString(KEY_PRESET, null))
        set(value) { prefs.edit().putString(KEY_PRESET, value.name).apply() }

    /** False on a fresh install: no preset was ever chosen, so the scales are still the bare 60% defaults. */
    val hasStoredPreset: Boolean get() = prefs.contains(KEY_PRESET)

    init {
        // The former Native preset is Original now: its values are applied again once (no screen-aspect picture, no
        // SGSR, no sharpening); the former Phone is Sweet Spot with the same values, only its saved name changes
        when (prefs.getString(KEY_PRESET, null)) {
            "NATIVE" -> applyPresetTier(PresetCatalog.PresetTier.ORIGINAL)
            "PHONE" -> preset = PresetCatalog.PresetTier.SWEET_SPOT
        }
    }

    var internalScalePct: Int
        get() = prefs.getInt(KEY_INTERNAL_SCALE_PCT, 60).coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)
        set(value) { prefs.edit().putInt(KEY_INTERNAL_SCALE_PCT, value.coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)).apply() }

    var coverScalePct: Int
        get() = prefs.getInt(KEY_COVER_SCALE_PCT, 60).coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)
        set(value) { prefs.edit().putInt(KEY_COVER_SCALE_PCT, value.coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)).apply() }

    var innerScalePct: Int
        get() = prefs.getInt(KEY_INNER_SCALE_PCT, 60).coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)
        set(value) { prefs.edit().putInt(KEY_INNER_SCALE_PCT, value.coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)).apply() }

    var coverFov: Int
        get() = prefs.getInt(KEY_COVER_FOV, DEFAULT_COVER_FOV).coerceIn(MIN_FOV, MAX_FOV)
        set(value) { prefs.edit().putInt(KEY_COVER_FOV, value.coerceIn(MIN_FOV, MAX_FOV)).apply() }

    var innerFov: Int
        get() = prefs.getInt(KEY_INNER_FOV, DEFAULT_INNER_FOV).coerceIn(MIN_FOV, MAX_FOV)
        set(value) { prefs.edit().putInt(KEY_INNER_FOV, value.coerceIn(MIN_FOV, MAX_FOV)).apply() }

    var candybarFov: Int
        get() = prefs.getInt(KEY_CANDYBAR_FOV, DEFAULT_CANDYBAR_FOV).coerceIn(MIN_FOV, MAX_FOV)
        set(value) { prefs.edit().putInt(KEY_CANDYBAR_FOV, value.coerceIn(MIN_FOV, MAX_FOV)).apply() }

    var upscaler: PresetCatalog.UpscalerMode
        get() = enumOrDefault(prefs.getString(KEY_UPSCALER, null), PresetCatalog.UpscalerMode.SGSR)
        set(value) { prefs.edit().putString(KEY_UPSCALER, value.name).apply() }

    var sharpness: Float
        get() = prefs.getFloat(KEY_SHARPNESS, 0.40f).coerceIn(0f, 1f)
        set(value) { prefs.edit().putFloat(KEY_SHARPNESS, value.coerceIn(0f, 1f)).apply() }

    var anisoOverride: Int
        get() = sanitizeAniso(prefs.getInt(KEY_ANISO_OVERRIDE, 8))
        set(value) { prefs.edit().putInt(KEY_ANISO_OVERRIDE, sanitizeAniso(value)).apply() }

    var rcasSharpness: Int
        get() = prefs.getInt(KEY_RCAS_SHARPNESS, 40).coerceIn(0, 100)
        set(value) { prefs.edit().putInt(KEY_RCAS_SHARPNESS, value.coerceIn(0, 100)).apply() }

    var texLodBiasCenti: Int
        get() = sanitizeTexLodBias(prefs.getInt(KEY_TEX_LOD_BIAS_CENTI, -50))
        set(value) { prefs.edit().putInt(KEY_TEX_LOD_BIAS_CENTI, sanitizeTexLodBias(value)).apply() }

    var grassDistance: Int
        get() = grassChoice(prefs.getInt(KEY_GRASS_DISTANCE, 4))
        set(value) { prefs.edit().putInt(KEY_GRASS_DISTANCE, grassChoice(value)).apply() }

    // --- Expert Performance & Memory ---

    var presentEventWait: Boolean
        get() = prefs.getBoolean(KEY_PRESENT_EVENT_WAIT, true)
        set(value) { prefs.edit().putBoolean(KEY_PRESENT_EVENT_WAIT, value).apply() }

    var batchSplitProfile: PresetCatalog.BatchSplitProfile
        get() = PresetCatalog.BatchSplitProfile.fromPref(prefs.getString(KEY_BATCH_SPLIT_PROFILE, null))
        set(value) { prefs.edit().putString(KEY_BATCH_SPLIT_PROFILE, value.prefValue).apply() }

    var texHardCapMb: Int
        get() = sanitizeTexHardCapMb(prefs.getInt(KEY_TEX_HARD_CAP_MB, defaultTexCapMb))
        set(value) { prefs.edit().putInt(KEY_TEX_HARD_CAP_MB, sanitizeTexHardCapMb(value)).apply() }

    var cubemapRate: Int
        get() = 0
        set(_) { prefs.edit().putInt(KEY_CUBEMAP_RATE, 0).apply() }

    var farShadowHalfRate: Int
        get() = sanitizeFarShadowHalfRate(prefs.getInt(KEY_FAR_SHADOW_HALFRATE, 2))
        set(value) { prefs.edit().putInt(KEY_FAR_SHADOW_HALFRATE, sanitizeFarShadowHalfRate(value)).apply() }

    var disableIdleRumblePolling: Boolean
        get() = false
        set(_) { prefs.edit().putBoolean(KEY_DISABLE_IDLE_RUMBLE, false).apply() }

    var cpuPinProfile: PresetCatalog.CpuPinProfile
        get() = PresetCatalog.CpuPinProfile.fromPref(prefs.getString(KEY_CPU_PIN_PROFILE, null))
        set(value) { prefs.edit().putString(KEY_CPU_PIN_PROFILE, value.prefValue).apply() }

    var turnipGmemProfile: PresetCatalog.TurnipGmemProfile
        get() = PresetCatalog.TurnipGmemProfile.DEFAULT
        set(_) { prefs.edit().putString(KEY_TURNIP_GMEM_PROFILE, PresetCatalog.TurnipGmemProfile.DEFAULT.prefValue).apply() }

    var hdrMode: PresetCatalog.HdrMode
        get() = PresetCatalog.HdrMode.fromValue(prefs.getString(KEY_HDR_MODE, null))
        set(value) { prefs.edit().putString(KEY_HDR_MODE, value.name).apply() }

    /** Stored `0` = Auto, else `80..400` nits in steps of 10. */
    var hdrPaperWhiteNits: Int
        get() = sanitizeHdrPaperWhiteNits(prefs.getInt(KEY_HDR_PAPER_WHITE_NITS, 0))
        set(value) { prefs.edit().putInt(KEY_HDR_PAPER_WHITE_NITS, sanitizeHdrPaperWhiteNits(value)).apply() }

    /** Stored `0` = Auto, else `400..4000` nits in steps of 50. */
    var hdrPeakBrightnessNits: Int
        get() = sanitizeHdrPeakBrightnessNits(prefs.getInt(KEY_HDR_PEAK_BRIGHTNESS_NITS, 0))
        set(value) { prefs.edit().putInt(KEY_HDR_PEAK_BRIGHTNESS_NITS, sanitizeHdrPeakBrightnessNits(value)).apply() }

    /** Stored `50..200` percent in steps of 5 (default `100`). */
    var hdrContrastPct: Int
        get() = sanitizeHdrContrastPct(prefs.getInt(KEY_HDR_CONTRAST_PCT, 100))
        set(value) { prefs.edit().putInt(KEY_HDR_CONTRAST_PCT, sanitizeHdrContrastPct(value)).apply() }

    fun resolveEffectiveHdrEngineMode(displaySupportsHdr10: Boolean): Int = hdrMode.engineValue(displaySupportsHdr10)

    fun resolveEffectivePaperWhiteNits(): Int =
        if (hdrPaperWhiteNits == 0) {
            HdrDisplayHelper.DEFAULT_AUTO_PAPER_WHITE_NITS
        } else {
            hdrPaperWhiteNits.coerceIn(MIN_HDR_PAPER_WHITE_NITS, MAX_HDR_PAPER_WHITE_NITS)
        }

    fun resolveEffectivePeakBrightnessNits(autoPeakNits: Int): Int =
        if (hdrPeakBrightnessNits == 0) {
            autoPeakNits.coerceIn(MIN_HDR_PEAK_NITS, MAX_HDR_PEAK_NITS)
        } else {
            hdrPeakBrightnessNits.coerceIn(MIN_HDR_PEAK_NITS, MAX_HDR_PEAK_NITS)
        }

    var frameRateVote: Boolean
        get() = prefs.getBoolean(KEY_FRAME_RATE_VOTE, true)
        set(value) { prefs.edit().putBoolean(KEY_FRAME_RATE_VOTE, value).apply() }

    var fpsCap: Int
        get() = prefs.getInt(KEY_FPS_CAP, 30).coerceAtLeast(0)
        set(value) { prefs.edit().putInt(KEY_FPS_CAP, value.coerceAtLeast(0)).apply() }

    var perfHudLevel: PresetCatalog.PerfHudLevel
        get() {
            val raw = prefs.getInt(KEY_PERF_HUD, 0)
            return PresetCatalog.PerfHudLevel.entries.firstOrNull { it.envValue == raw }
                ?: PresetCatalog.PerfHudLevel.OFF
        }
        set(value) { prefs.edit().putInt(KEY_PERF_HUD, value.envValue).apply() }

    var simplifiedShadows: Boolean
        get() = prefs.getBoolean(KEY_SIMPLIFIED_SHADOWS, false)
        set(value) { prefs.edit().putBoolean(KEY_SIMPLIFIED_SHADOWS, value).apply() }

    var simplifiedFastMathAggressive: Boolean
        get() = prefs.getBoolean(KEY_SIMPLIFIED_FAST_MATH, false)
        set(value) { prefs.edit().putBoolean(KEY_SIMPLIFIED_FAST_MATH, value).apply() }

    var shadowRes: Int
        // 0 = the game's own sun cascades (Original); default the Sweet Spot preset's 768
        get() = sanitizeShadowRes(prefs.getInt(KEY_SHADOW_RES,
            PresetCatalog.DEFAULT_TIER.env.getValue("HOS_SHADOW_RES").toInt()))
        set(value) { prefs.edit().putInt(KEY_SHADOW_RES, sanitizeShadowRes(value)).apply() }

    // --- Controls (Eden-style on-screen gamepad + USB/Bluetooth controllers only) ---

    var inputMode: TouchControllerModel.InputMode
        get() {
            val raw = prefs.getString(KEY_INPUT_MODE, TouchControllerModel.InputMode.TOUCH_GAMEPAD.envValue)
            return TouchControllerModel.InputMode.entries.firstOrNull { it.envValue == raw }
                ?: TouchControllerModel.InputMode.TOUCH_GAMEPAD
        }
        set(value) { prefs.edit().putString(KEY_INPUT_MODE, value.envValue).apply() }

    var autoHideTouch: Boolean
        get() = prefs.getBoolean(KEY_AUTO_HIDE_TOUCH, true)
        set(value) { prefs.edit().putBoolean(KEY_AUTO_HIDE_TOUCH, value).apply() }

    var touchHapticsEnabled: Boolean
        get() = prefs.getBoolean(KEY_TOUCH_HAPTICS, true)
        set(value) { prefs.edit().putBoolean(KEY_TOUCH_HAPTICS, value).apply() }

    var touchScale: Float
        get() = prefs.getFloat(KEY_TOUCH_SCALE, 1.0f).coerceIn(0.5f, 2.0f)
        set(value) { prefs.edit().putFloat(KEY_TOUCH_SCALE, value.coerceIn(0.5f, 2.0f)).apply() }

    var touchOpacity: Float
        get() = prefs.getFloat(KEY_TOUCH_OPACITY, 0.65f).coerceIn(0.15f, 1.0f)
        set(value) { prefs.edit().putFloat(KEY_TOUCH_OPACITY, value.coerceIn(0.15f, 1.0f)).apply() }

    var fluteOverlayEnabled: Boolean
        get() = prefs.getBoolean(KEY_FLUTE_OVERLAY, true)
        set(value) { prefs.edit().putBoolean(KEY_FLUTE_OVERLAY, value).apply() }

    var gyroAimingEnabled: Boolean
        get() = prefs.getBoolean(KEY_GYRO_ENABLED, true)
        set(value) { prefs.edit().putBoolean(KEY_GYRO_ENABLED, value).apply() }

    var gyroSensitivity: Float
        get() = prefs.getFloat(KEY_GYRO_SENSITIVITY, 1.0f).coerceIn(0.1f, 3.0f)
        set(value) { prefs.edit().putFloat(KEY_GYRO_SENSITIVITY, value.coerceIn(0.1f, 3.0f)).apply() }

    var gamepadGlyphSet: GlyphPreference
        get() = enumOrDefault(prefs.getString(KEY_GLYPH_SET, null), GlyphPreference.AUTO)
        set(value) { prefs.edit().putString(KEY_GLYPH_SET, value.name).apply() }

    var buttonRemapMap: Map<Int, Int>
        get() {
            val raw = prefs.getString(KEY_BUTTON_REMAP, null) ?: return emptyMap()
            return runCatching {
                val obj = JSONObject(raw)
                val map = linkedMapOf<Int, Int>()
                val keys = obj.keys()
                while (keys.hasNext()) {
                    val k = keys.next()
                    val fromBit = k.toIntOrNull() ?: continue
                    val toBit = obj.optInt(k, fromBit)
                    map[fromBit] = toBit
                }
                map
            }.getOrDefault(emptyMap())
        }
        set(value) {
            val obj = JSONObject()
            for ((k, v) in value) {
                obj.put(k.toString(), v)
            }
            prefs.edit().putString(KEY_BUTTON_REMAP, obj.toString()).apply()
        }

    var rumbleMode: GamepadManager.RumbleMode
        get() = enumOrDefault(prefs.getString(KEY_RUMBLE_MODE, null), GamepadManager.RumbleMode.BOTH)
        set(value) { prefs.edit().putString(KEY_RUMBLE_MODE, value.name).apply() }

    var rumbleIntensity: Float
        get() = prefs.getFloat(KEY_RUMBLE_INTENSITY, 0.80f).coerceIn(0f, 1f)
        set(value) { prefs.edit().putFloat(KEY_RUMBLE_INTENSITY, value.coerceIn(0f, 1f)).apply() }

    var dualSenseGyroEnabled: Boolean
        get() = prefs.getBoolean(KEY_DUALSENSE_GYRO, true)
        set(value) { prefs.edit().putBoolean(KEY_DUALSENSE_GYRO, value).apply() }

    var dualSenseLightBarEnabled: Boolean
        get() = prefs.getBoolean(KEY_DUALSENSE_LIGHTBAR, true)
        set(value) { prefs.edit().putBoolean(KEY_DUALSENSE_LIGHTBAR, value).apply() }

    // --- Theme, Audio & Language ---

    var themeMode: ThemeEngine.ThemeMode
        get() = enumOrDefault(prefs.getString(KEY_THEME_MODE, null), ThemeEngine.ThemeMode.AUTO)
        set(value) { prefs.edit().putString(KEY_THEME_MODE, value.name).apply() }

    var uiChimesEnabled: Boolean
        get() = prefs.getBoolean(KEY_UI_CHIMES, false)
        set(value) { prefs.edit().putBoolean(KEY_UI_CHIMES, value).apply() }

    var audioLatency: AudioLatencyMode
        get() = enumOrDefault(prefs.getString(KEY_AUDIO_LATENCY, null), AudioLatencyMode.LOW)
        set(value) { prefs.edit().putString(KEY_AUDIO_LATENCY, value.name).apply() }

    var language: String
        get() = prefs.getString(KEY_LANGUAGE, "system") ?: "system"
        set(value) {
            val normalized = when (value.lowercase()) {
                "en", "es", "fr", "de", "pt", "it", "ja" -> value.lowercase()
                else -> "system"
            }
            prefs.edit().putString(KEY_LANGUAGE, normalized).apply()
        }

    // --- Developer, Drivers, Updates & Family ---

    var adbControlEnabled: Boolean
        get() = prefs.getBoolean(KEY_ADB_CONTROL, false)
        set(value) { prefs.edit().putBoolean(KEY_ADB_CONTROL, value).apply() }

    var customTurnipDriverPath: String
        get() = prefs.getString(KEY_CUSTOM_TURNIP_PATH, "") ?: ""
        set(value) { prefs.edit().putString(KEY_CUSTOM_TURNIP_PATH, value.trim()).apply() }

    var wifiOnlyUpdates: Boolean
        get() = prefs.getBoolean(KEY_WIFI_ONLY_UPDATES, true)
        set(value) { prefs.edit().putBoolean(KEY_WIFI_ONLY_UPDATES, value).apply() }

    var recompiaOptOut: Boolean
        get() = prefs.getBoolean(KEY_RECOMPIA_OPT_OUT, false)
        set(value) { prefs.edit().putBoolean(KEY_RECOMPIA_OPT_OUT, value).apply() }

    // --- Session, Dump & Onboarding State ---

    var dumpPath: String
        get() = prefs.getString(KEY_DUMP_PATH, "") ?: ""
        set(value) { prefs.edit().putString(KEY_DUMP_PATH, value.trim()).apply() }

    /** The game build's "Optimize for this phone" (on by default; always off in an app that ships no profile, as the public one: the shipped profile and the phone's own CPU; a failure falls back to the normal build; GameBuild). */
    var optimizeForPhone: Boolean
        get() = io.github.claysong.android.BuildConfig.SHIPS_PHONE_PROFILE && prefs.getBoolean(KEY_OPTIMIZE_FOR_PHONE, true)
        set(value) { prefs.edit().putBoolean(KEY_OPTIMIZE_FOR_PHONE, value).apply() }

    var lastPlayedEpochMs: Long
        get() = prefs.getLong(KEY_LAST_PLAYED_EPOCH, 0L)
        set(value) { prefs.edit().putLong(KEY_LAST_PLAYED_EPOCH, value.coerceAtLeast(0L)).apply() }

    var totalPlayTimeSeconds: Long
        get() = prefs.getLong(KEY_TOTAL_PLAYTIME_SEC, 0L)
        set(value) { prefs.edit().putLong(KEY_TOTAL_PLAYTIME_SEC, value.coerceAtLeast(0L)).apply() }

    var onboardingComplete: Boolean
        get() = prefs.getBoolean(KEY_ONBOARDING_COMPLETE, false)
        set(value) { prefs.edit().putBoolean(KEY_ONBOARDING_COMPLETE, value).apply() }

    /** Launcher opens so far (a new activity, not a rotation): the tip sheet's count. */
    var launcherOpens: Int
        get() = prefs.getInt(KEY_LAUNCHER_OPENS, 0)
        set(value) { prefs.edit().putInt(KEY_LAUNCHER_OPENS, value).apply() }

    /** The tip sheet's "Don't show again". */
    var donationPromptOff: Boolean
        get() = prefs.getBoolean(KEY_DONATION_PROMPT_OFF, false)
        set(value) { prefs.edit().putBoolean(KEY_DONATION_PROMPT_OFF, value).apply() }

    /** Wall clock of the last game launch from the launcher, 0 once the return was handled: the tip sheet's session. */
    var donationSessionStartMs: Long
        get() = prefs.getLong(KEY_DONATION_SESSION_START, 0L)
        set(value) { prefs.edit().putLong(KEY_DONATION_SESSION_START, value).apply() }

    /** When the tip sheet was last shown by the trigger (at most once a day) and at which launcher open. */
    var donationLastShownMs: Long
        get() = prefs.getLong(KEY_DONATION_LAST_SHOWN, 0L)
        set(value) { prefs.edit().putLong(KEY_DONATION_LAST_SHOWN, value).apply() }
    var donationShownAtOpens: Int
        get() = prefs.getInt(KEY_DONATION_SHOWN_AT_OPENS, 0)
        set(value) { prefs.edit().putInt(KEY_DONATION_SHOWN_AT_OPENS, value).apply() }

    /** The last amount (index into the amounts, -1: "Other" with [donationOtherAmount]) and method picked; local only. */
    var donationAmountIndex: Int
        get() = prefs.getInt(KEY_DONATION_AMOUNT_INDEX, Int.MIN_VALUE)
        set(value) { prefs.edit().putInt(KEY_DONATION_AMOUNT_INDEX, value).apply() }
    var donationOtherAmount: String
        get() = prefs.getString(KEY_DONATION_OTHER_AMOUNT, "").orEmpty()
        set(value) { prefs.edit().putString(KEY_DONATION_OTHER_AMOUNT, value).apply() }
    var donationMethod: String
        get() = prefs.getString(KEY_DONATION_METHOD, "").orEmpty()
        set(value) { prefs.edit().putString(KEY_DONATION_METHOD, value).apply() }

    // --- Per-screen Touch Layout JSON Persistence ---

    fun getTouchLayoutJson(profile: TouchControllerModel.ScreenProfile): String? =
        prefs.getString(touchLayoutKey(profile), null)

    fun setTouchLayoutJson(profile: TouchControllerModel.ScreenProfile, json: String?) {
        val editor = prefs.edit()
        if (json.isNullOrBlank()) {
            editor.remove(touchLayoutKey(profile))
        } else {
            editor.putString(touchLayoutKey(profile), json)
        }
        editor.apply()
    }

    fun loadTouchLayout(profile: TouchControllerModel.ScreenProfile): TouchControllerModel.TouchLayout {
        val fallback = TouchControllerModel.defaultLayout(profile).let { base ->
            base.copy(
                globalScale = touchScale,
                globalOpacity = touchOpacity,
                controls = base.controls.mapValues { (_, ctrl) ->
                    ctrl.copy(scale = touchScale, opacity = touchOpacity)
                }
            )
        }
        val raw = getTouchLayoutJson(profile) ?: return fallback
        return runCatching { deserializeTouchLayout(raw, profile, fallback) }.getOrDefault(fallback)
    }

    fun saveTouchLayout(layout: TouchControllerModel.TouchLayout) {
        touchScale = layout.globalScale
        touchOpacity = layout.globalOpacity
        setTouchLayoutJson(layout.profile, serializeTouchLayout(layout))
    }

    // --- Preset Application & Engine Config Serialization ---

    /** The settings a preset sets: the Graphics page rows [applyPresetTier] writes (the scales count as one row). */
    enum class PresetSetting(val lossy: PresetCatalog.LossySwitch? = null) {
        RESOLUTION, UPSCALER, SHARPNESS, ANISO, TEX_LOD_BIAS, GRASS, SHADOWS, FAR_SHADOW_HALFRATE, SIMPLER_SHADOWS,
        // (the Optimized lossy switches, Settings > Advanced)
        LOSSY_OCC_SKIP(PresetCatalog.LossySwitch.OCC_SKIP), LOSSY_OCC_GROUP(PresetCatalog.LossySwitch.OCC_GROUP),
        LOSSY_OCC_MIN(PresetCatalog.LossySwitch.OCC_MIN), LOSSY_GAME_AA(PresetCatalog.LossySwitch.GAME_AA),
        LOSSY_MESH_SHADOW_SKIP(PresetCatalog.LossySwitch.MESH_SHADOW_SKIP), LOSSY_SHADOW_CASCADES(PresetCatalog.LossySwitch.SHADOW_CASCADES),
        LOSSY_CUBE_DIRTY(PresetCatalog.LossySwitch.CUBE_DIRTY);

        companion object {
            fun of(s: PresetCatalog.LossySwitch): PresetSetting = entries.first { it.lossy == s }
        }
    }

    /** An Optimized lossy switch as set: 0 off, else its one tested value. */
    fun lossy(s: PresetCatalog.LossySwitch): Int = s.sanitize(prefs.getInt(KEY_LOSSY_PREFIX + s.name.lowercase(), 0))

    fun setLossy(s: PresetCatalog.LossySwitch, value: Int) {
        prefs.edit().putInt(KEY_LOSSY_PREFIX + s.name.lowercase(), s.sanitize(value)).apply()
    }

    /** The phone class the preset was last applied for ([applyPresetTier]); unset before the first. */
    var presetDeviceClass: PresetCatalog.DeviceClass
        get() = enumOrDefault(prefs.getString(KEY_PRESET_DEVICE_CLASS, null), PresetCatalog.DeviceClass.SD_8_ELITE)
        set(value) { prefs.edit().putString(KEY_PRESET_DEVICE_CLASS, value.name).apply() }

    val hasStoredPresetDeviceClass: Boolean get() = prefs.contains(KEY_PRESET_DEVICE_CLASS)

    /** What [applyPresetTier] writes for [tier], nothing written. */
    fun presetValues(tier: PresetCatalog.PresetTier, deviceClass: PresetCatalog.DeviceClass = presetDeviceClass): Map<PresetSetting, Any> {
        val p = PresetCatalog.presetFor(deviceClass, tier)
        val scale = p.screenScalePct.coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)
        // (the inner display 5 points lower, except Original's full 100%)
        val inner = (scale - if (scale >= MAX_SCALE_PCT) 0 else 5).coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)
        return linkedMapOf(
            PresetSetting.RESOLUTION to listOf(scale, scale, inner),
            PresetSetting.UPSCALER to p.upscaler,
            PresetSetting.SHARPNESS to p.rcasSharpness,
            PresetSetting.ANISO to p.anisoOverride,
            PresetSetting.TEX_LOD_BIAS to p.texLodBiasCenti,
            PresetSetting.GRASS to p.grassDistance,
            PresetSetting.SHADOWS to p.shadowRes,
            PresetSetting.FAR_SHADOW_HALFRATE to p.farShadowHalfRate,
            PresetSetting.SIMPLER_SHADOWS to false,
        ) + PresetCatalog.LossySwitch.entries.associate { PresetSetting.of(it) to it.valueFor(tier) }
    }

    /** The preset-set settings as they are now, keyed as [presetValues]. */
    fun currentPresetValues(): Map<PresetSetting, Any> = linkedMapOf(
        PresetSetting.RESOLUTION to listOf(internalScalePct, coverScalePct, innerScalePct),
        PresetSetting.UPSCALER to upscaler,
        PresetSetting.SHARPNESS to rcasSharpness,
        PresetSetting.ANISO to anisoOverride,
        PresetSetting.TEX_LOD_BIAS to texLodBiasCenti,
        PresetSetting.GRASS to grassDistance,
        PresetSetting.SHADOWS to shadowRes,
        PresetSetting.FAR_SHADOW_HALFRATE to farShadowHalfRate,
        PresetSetting.SIMPLER_SHADOWS to simplifiedShadows,
    ) + PresetCatalog.LossySwitch.entries.associate { PresetSetting.of(it) to lossy(it) }

    /** The settings changed since the selected preset was applied: none means the preset's own state, any means Custom. */
    fun customizedSettings(): List<PresetSetting> {
        val base = presetValues(preset)
        return currentPresetValues().filter { (k, v) -> v != base[k] }.keys.toList()
    }

    /** The changed settings applying [tier] would overwrite (one the user set to [tier]'s own value is kept as it is). */
    fun settingsLostByApplying(tier: PresetCatalog.PresetTier): List<PresetSetting> {
        val target = presetValues(tier)
        val now = currentPresetValues()
        return customizedSettings().filter { now[it] != target[it] }
    }

    fun applyPresetTier(
        tier: PresetCatalog.PresetTier,
        deviceClass: PresetCatalog.DeviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
        refreshHz: Int = 120
    ) {
        val catalogPreset = PresetCatalog.presetFor(deviceClass, tier, refreshHz)
        val v = presetValues(tier, deviceClass)
        val scales = v.getValue(PresetSetting.RESOLUTION) as List<*>
        preset = tier
        presetDeviceClass = deviceClass
        internalScalePct = scales[0] as Int
        coverScalePct = scales[1] as Int
        innerScalePct = scales[2] as Int
        shadowRes = catalogPreset.shadowRes
        anisoOverride = catalogPreset.anisoOverride
        texLodBiasCenti = catalogPreset.texLodBiasCenti
        grassDistance = catalogPreset.grassDistance
        farShadowHalfRate = catalogPreset.farShadowHalfRate
        upscaler = catalogPreset.upscaler
        sharpness = catalogPreset.sharpness
        rcasSharpness = catalogPreset.rcasSharpness
        // (the Display page's frame-rate limit, Match refresh rate and HDR are not part of any preset: they keep the choice)
        simplifiedShadows = false
        for (s in PresetCatalog.LossySwitch.entries) setLossy(s, s.valueFor(tier))
    }

    fun activeFov(isInnerFoldScreen: Boolean, isFoldableDevice: Boolean = true): Int =
        when {
            !isFoldableDevice -> candybarFov
            isInnerFoldScreen -> innerFov
            else -> coverFov
        }.coerceIn(MIN_FOV, MAX_FOV)

    fun toEnginePreset(
        displayRefreshHz: Int,
        isInnerFoldScreen: Boolean,
        deviceClass: PresetCatalog.DeviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
        isFoldableDevice: Boolean = true
    ): PresetCatalog.EnginePreset {
        val base = PresetCatalog.presetFor(deviceClass, preset, displayRefreshHz)
        val effectiveScale = when {
            !isFoldableDevice -> internalScalePct
            isInnerFoldScreen -> innerScalePct
            else -> coverScalePct
        }.coerceIn(MIN_SCALE_PCT, MAX_SCALE_PCT)
        val effectiveFov = activeFov(isInnerFoldScreen, isFoldableDevice)

        val driverName = customTurnipDriverPath.takeIf { it.isNotBlank() }?.let { path ->
            File(path).name.ifBlank { base.driverFilename }
        } ?: base.driverFilename

        return base.copy(
            driverFilename = driverName,
            screenScalePct = effectiveScale,
            fieldOfView = effectiveFov,
            anisoOverride = anisoOverride,
            rcasSharpness = rcasSharpness,
            texLodBiasCenti = texLodBiasCenti,
            grassDistance = grassDistance,
            presentEventWait = presentEventWait,
            batchSplitProfile = batchSplitProfile,
            texHardCapMb = texHardCapMb,
            cubemapRate = cubemapRate,
            farShadowHalfRate = farShadowHalfRate,
            disableIdleRumblePolling = disableIdleRumblePolling,
            cpuPinProfile = cpuPinProfile,
            turnipGmemProfile = turnipGmemProfile,
            shadowRes = shadowRes,
            upscaler = upscaler,
            sharpness = sharpness,
            sgsrPresent = false,
            fpsCap = fpsCap,
            frameRateVote = frameRateVote,
            hdrMode = hdrMode,
            hdrPaperWhiteNits = hdrPaperWhiteNits,
            hdrPeakBrightnessNits = hdrPeakBrightnessNits,
            hdrContrastPct = hdrContrastPct,
            perfHudLevel = perfHudLevel,
            rumbleMode = rumbleMode,
            gyroEnabled = gyroAimingEnabled,
            gyroSensitivity = gyroSensitivity,
            inputMode = inputMode,
            simplifiedRendering = PresetCatalog.SimplifiedRenderingConfig(
                simplifiedShadows = simplifiedShadows,
                fastMathAggressive = simplifiedFastMathAggressive
            ),
            lossy = PresetCatalog.LossySwitch.entries.associateWith(::lossy)
        )
    }

    /**
     * Builds the complete environment map that will be written to `<data_dir>/env.txt`.
     */
    fun buildEnvMap(
        displayRefreshHz: Int,
        isInnerFoldScreen: Boolean,
        isFoldableDevice: Boolean = true,
        displaySupportsHdr10: Boolean = false,
        autoHdrPeakNits: Int = 800
    ): Map<String, String> {
        val enginePreset = toEnginePreset(
            displayRefreshHz = displayRefreshHz,
            isInnerFoldScreen = isInnerFoldScreen,
            isFoldableDevice = isFoldableDevice
        )
        val serialized = EngineConfigWriter.serialize(
            preset = enginePreset,
            nupPath = dumpPath.takeIf { it.isNotBlank() },
            adbControlEnabled = adbControlEnabled,
            displaySupportsHdr10 = displaySupportsHdr10,
            autoHdrPeakNits = autoHdrPeakNits
        )
        val map = EngineConfigWriter.parseEnvTxt(serialized).toMutableMap()
        map["CLAYSONG_AUDIO_LATENCY"] = audioLatency.envValue
        map["CLAYSONG_FLUTE_OVERLAY"] = if (fluteOverlayEnabled) "1" else "0"
        map["CLAYSONG_DUALSENSE_GYRO"] = if (dualSenseGyroEnabled) "1" else "0"
        map["CLAYSONG_DUALSENSE_LIGHTBAR"] = if (dualSenseLightBarEnabled) "1" else "0"
        map["CLAYSONG_RUMBLE_INTENSITY"] = String.format(java.util.Locale.US, "%.2f", rumbleIntensity)
        return map
    }

    /** Every saved setting, for [restore] (the cache-key confirmation's Cancel). */
    fun snapshot(): Map<String, Any?> = HashMap(prefs.all)

    /** Puts the settings back as [snapshot] saw them. */
    fun restore(snapshot: Map<String, Any?>) {
        val edit = prefs.edit().clear()
        for ((k, v) in snapshot) {
            when (v) {
                is String -> edit.putString(k, v)
                is Int -> edit.putInt(k, v)
                is Long -> edit.putLong(k, v)
                is Float -> edit.putFloat(k, v)
                is Boolean -> edit.putBoolean(k, v)
                is Set<*> -> edit.putStringSet(k, v.filterIsInstance<String>().toSet())
            }
        }
        edit.commit()
    }

    /** The `env.txt` content [writeEnvTxt] would write to [targetDir], without writing it. */
    fun renderEnvTxt(
        targetDir: File,
        displayRefreshHz: Int,
        isInnerFoldScreen: Boolean,
        isFoldableDevice: Boolean = true,
        displaySupportsHdr10: Boolean = false,
        autoHdrPeakNits: Int = 800
    ): String = EngineConfigWriter.renderForDataDir(
        dataDir = targetDir,
        preset = toEnginePreset(displayRefreshHz = displayRefreshHz, isInnerFoldScreen = isInnerFoldScreen, isFoldableDevice = isFoldableDevice),
        nupPath = dumpPath.takeIf { it.isNotBlank() },
        adbControlEnabled = adbControlEnabled,
        displaySupportsHdr10 = displaySupportsHdr10,
        autoHdrPeakNits = autoHdrPeakNits
    )

    /**
     * Atomically writes `<targetDir>/env.txt` using [EngineConfigWriter].
     */
    fun writeEnvTxt(
        targetDir: File,
        displayRefreshHz: Int,
        isInnerFoldScreen: Boolean,
        isFoldableDevice: Boolean = true,
        displaySupportsHdr10: Boolean = false,
        autoHdrPeakNits: Int = 800
    ): File {
        val enginePreset = toEnginePreset(
            displayRefreshHz = displayRefreshHz,
            isInnerFoldScreen = isInnerFoldScreen,
            isFoldableDevice = isFoldableDevice
        )
        return EngineConfigWriter.writeToDataDir(
            dataDir = targetDir,
            preset = enginePreset,
            nupPath = dumpPath.takeIf { it.isNotBlank() },
            adbControlEnabled = adbControlEnabled,
            displaySupportsHdr10 = displaySupportsHdr10,
            autoHdrPeakNits = autoHdrPeakNits
        )
    }

    private fun touchLayoutKey(profile: TouchControllerModel.ScreenProfile): String =
        "${KEY_TOUCH_LAYOUT_PREFIX}${profile.name.lowercase()}"

    private fun serializeTouchLayout(layout: TouchControllerModel.TouchLayout): String {
        val root = JSONObject()
        root.put("profile", layout.profile.name)
        root.put("globalScale", layout.globalScale.toDouble())
        root.put("globalOpacity", layout.globalOpacity.toDouble())
        root.put("snapToGrid", layout.snapToGrid)
        root.put("gridStep", layout.gridStep.toDouble())

        val controlsObj = JSONObject()
        for ((id, placement) in layout.controls) {
            val c = JSONObject()
            c.put("normX", placement.normX.toDouble())
            c.put("normY", placement.normY.toDouble())
            c.put("radiusNorm", placement.radiusNorm.toDouble())
            c.put("scale", placement.scale.toDouble())
            c.put("opacity", placement.opacity.toDouble())
            c.put("visible", placement.visible)
            controlsObj.put(id.name, c)
        }
        root.put("controls", controlsObj)
        return root.toString()
    }

    private fun deserializeTouchLayout(
        raw: String,
        profile: TouchControllerModel.ScreenProfile,
        fallback: TouchControllerModel.TouchLayout
    ): TouchControllerModel.TouchLayout {
        val root = JSONObject(raw)
        val globalScale = root.optDouble("globalScale", fallback.globalScale.toDouble()).toFloat().coerceIn(0.5f, 2.0f)
        val globalOpacity = root.optDouble("globalOpacity", fallback.globalOpacity.toDouble()).toFloat().coerceIn(0.15f, 1.0f)
        val snapToGrid = root.optBoolean("snapToGrid", fallback.snapToGrid)
        val gridStep = root.optDouble("gridStep", fallback.gridStep.toDouble()).toFloat().coerceIn(0.01f, 0.1f)

        val controlsObj = root.optJSONObject("controls") ?: return fallback
        val merged = fallback.controls.toMutableMap()
        for (id in TouchControllerModel.ControlId.entries) {
            val c = controlsObj.optJSONObject(id.name) ?: continue
            val def = merged[id] ?: continue
            merged[id] = def.copy(
                normX = c.optDouble("normX", def.normX.toDouble()).toFloat().coerceIn(0.03f, 0.97f),
                normY = c.optDouble("normY", def.normY.toDouble()).toFloat().coerceIn(0.03f, 0.97f),
                radiusNorm = c.optDouble("radiusNorm", def.radiusNorm.toDouble()).toFloat().coerceIn(0.025f, 0.25f),
                scale = c.optDouble("scale", def.scale.toDouble()).toFloat().coerceIn(0.5f, 2.0f),
                opacity = c.optDouble("opacity", def.opacity.toDouble()).toFloat().coerceIn(0.15f, 1.0f),
                visible = c.optBoolean("visible", def.visible)
            )
        }

        return TouchControllerModel.TouchLayout(
            profile = profile,
            globalScale = globalScale,
            globalOpacity = globalOpacity,
            snapToGrid = snapToGrid,
            gridStep = gridStep,
            controls = merged
        )
    }

    private inline fun <reified T : Enum<T>> enumOrDefault(raw: String?, default: T): T {
        if (raw.isNullOrBlank()) return default
        return runCatching { enumValueOf<T>(raw) }.getOrDefault(default)
    }

    private fun sanitizeAniso(value: Int): Int = when {
        value > 8 -> 8
        value in VALID_ANISO_VALUES -> value
        else -> 8
    }

    private fun sanitizeTexLodBias(value: Int): Int = when {
        value < -50 -> -50
        value in VALID_TEX_LOD_BIAS_VALUES -> value
        else -> -50
    }

    private fun sanitizeTexHardCapMb(value: Int): Int =
        // (1344 ran as 1152: the UMA texture ceiling clamps it while RX_VK_W162_TEX_CAP_LIFT=0)
        if (value == 1344) 1152 else if (value in VALID_TEX_HARD_CAP_MB_VALUES) value else defaultTexCapMb

    private fun sanitizeFarShadowHalfRate(value: Int): Int =
        if (value == 2) 2 else 0

    private fun sanitizeShadowRes(value: Int): Int =
        if (value == 0) 0 else value.coerceIn(64, 2048)   // (64: Potato, the engine's smallest sun map)

    private fun sanitizeHdrPaperWhiteNits(value: Int): Int {
        if (value <= 0) return 0
        val clamped = value.coerceIn(MIN_HDR_PAPER_WHITE_NITS, MAX_HDR_PAPER_WHITE_NITS)
        val steps = (clamped - MIN_HDR_PAPER_WHITE_NITS + STEP_HDR_PAPER_WHITE_NITS / 2) / STEP_HDR_PAPER_WHITE_NITS
        return (MIN_HDR_PAPER_WHITE_NITS + steps * STEP_HDR_PAPER_WHITE_NITS)
            .coerceIn(MIN_HDR_PAPER_WHITE_NITS, MAX_HDR_PAPER_WHITE_NITS)
    }

    private fun sanitizeHdrPeakBrightnessNits(value: Int): Int {
        if (value <= 0) return 0
        val clamped = value.coerceIn(MIN_HDR_PEAK_NITS, MAX_HDR_PEAK_NITS)
        val steps = (clamped - MIN_HDR_PEAK_NITS + STEP_HDR_PEAK_NITS / 2) / STEP_HDR_PEAK_NITS
        return (MIN_HDR_PEAK_NITS + steps * STEP_HDR_PEAK_NITS)
            .coerceIn(MIN_HDR_PEAK_NITS, MAX_HDR_PEAK_NITS)
    }

    private fun sanitizeHdrContrastPct(value: Int): Int {
        val clamped = value.coerceIn(MIN_HDR_CONTRAST_PCT, MAX_HDR_CONTRAST_PCT)
        val steps = (clamped - MIN_HDR_CONTRAST_PCT + STEP_HDR_CONTRAST_PCT / 2) / STEP_HDR_CONTRAST_PCT
        return (MIN_HDR_CONTRAST_PCT + steps * STEP_HDR_CONTRAST_PCT)
            .coerceIn(MIN_HDR_CONTRAST_PCT, MAX_HDR_CONTRAST_PCT)
    }

    companion object {
        /** The grass mod's choices offered: 0 the game's 1.0x, 4 Phone 0.7x, 5 None 0x; any other value is Phone. */
        fun grassChoice(value: Int): Int = if (value == 0 || value == 5) value else 4

        const val PREFS_NAME = "claysong_settings"
        const val MIN_SCALE_PCT = PresetCatalog.MIN_SCALE_PCT
        const val MAX_SCALE_PCT = 100
        // (the engine's Field of view range, game/mods/fov: the game's lens scales its own angle, so the game culls
        // with the view drawn and the HUD keeps its place; the angle drawn is held to 5..140 degrees)
        const val MIN_FOV = 50
        const val MAX_FOV = 150
        const val DEFAULT_COVER_FOV = 80
        const val DEFAULT_INNER_FOV = 100
        const val DEFAULT_CANDYBAR_FOV = 90
        const val MIN_HDR_PAPER_WHITE_NITS = 80
        const val MAX_HDR_PAPER_WHITE_NITS = 400
        const val STEP_HDR_PAPER_WHITE_NITS = 10
        const val MIN_HDR_PEAK_NITS = 400
        const val MAX_HDR_PEAK_NITS = 4000
        const val STEP_HDR_PEAK_NITS = 50
        const val MIN_HDR_CONTRAST_PCT = 50
        const val MAX_HDR_CONTRAST_PCT = 200
        const val STEP_HDR_CONTRAST_PCT = 5

        private val VALID_ANISO_VALUES = setOf(-1, 1, 4, 8)
        private val VALID_TEX_LOD_BIAS_VALUES = setOf(0, -50)
        private val VALID_TEX_HARD_CAP_MB_VALUES = setOf(0, 640, 768, 896, 1152)

        // > 9 GB total RAM (12 GB+ devices like Snapdragon 8 Gen 3 phones) defaults to 1152 MB; 8 GB devices stay at 896 MB.
        const val RAM_HIGH_TEX_CAP_THRESHOLD_BYTES: Long = 9_000_000_000L

        fun defaultTexHardCapMb(totalRamBytes: Long): Int =
            if (totalRamBytes > RAM_HIGH_TEX_CAP_THRESHOLD_BYTES) 1152 else 896

        private fun readTotalRamBytes(context: Context): Long = runCatching {
            val am = context.applicationContext.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
                ?: return@runCatching 0L
            val info = ActivityManager.MemoryInfo()
            am.getMemoryInfo(info)
            info.totalMem
        }.getOrDefault(0L)

        private const val KEY_PRESET = "preset"
        private const val KEY_PRESET_DEVICE_CLASS = "preset_device_class"
        private const val KEY_LOSSY_PREFIX = "lossy_"
        private const val KEY_INTERNAL_SCALE_PCT = "internal_scale_pct"
        private const val KEY_COVER_SCALE_PCT = "cover_scale_pct"
        private const val KEY_INNER_SCALE_PCT = "inner_scale_pct"
        private const val KEY_COVER_FOV = "cover_fov"
        private const val KEY_INNER_FOV = "inner_fov"
        private const val KEY_CANDYBAR_FOV = "candybar_fov"
        private const val KEY_UPSCALER = "upscaler"
        private const val KEY_SHARPNESS = "sharpness"
        private const val KEY_ANISO_OVERRIDE = "aniso_override"
        private const val KEY_RCAS_SHARPNESS = "rcas_sharpness"
        private const val KEY_TEX_LOD_BIAS_CENTI = "tex_lod_bias_centi"
        private const val KEY_GRASS_DISTANCE = "grass_distance"
        private const val KEY_PRESENT_EVENT_WAIT = "present_event_wait"
        private const val KEY_BATCH_SPLIT_PROFILE = "batch_split_profile"
        private const val KEY_TEX_HARD_CAP_MB = "tex_hard_cap_mb"
        private const val KEY_CUBEMAP_RATE = "cubemap_rate"
        private const val KEY_FAR_SHADOW_HALFRATE = "far_shadow_halfrate"
        private const val KEY_DISABLE_IDLE_RUMBLE = "disable_idle_rumble_polling"
        private const val KEY_CPU_PIN_PROFILE = "cpu_pin_profile"
        private const val KEY_TURNIP_GMEM_PROFILE = "turnip_gmem_profile"
        private const val KEY_HDR_MODE = "hdr_mode"
        private const val KEY_HDR_PAPER_WHITE_NITS = "hdr_paper_white_nits"
        private const val KEY_HDR_PEAK_BRIGHTNESS_NITS = "hdr_peak_brightness_nits"
        private const val KEY_HDR_CONTRAST_PCT = "hdr_contrast_pct"
        private const val KEY_FRAME_RATE_VOTE = "frame_rate_vote"
        private const val KEY_FPS_CAP = "fps_cap"
        private const val KEY_PERF_HUD = "perf_hud_level"
        private const val KEY_SIMPLIFIED_SHADOWS = "simplified_shadows"
        private const val KEY_SIMPLIFIED_FAST_MATH = "simplified_fast_math"
        private const val KEY_SHADOW_RES = "shadow_res"

        private const val KEY_INPUT_MODE = "input_mode"
        private const val KEY_AUTO_HIDE_TOUCH = "auto_hide_touch"
        private const val KEY_TOUCH_HAPTICS = "touch_haptics_enabled"
        private const val KEY_TOUCH_SCALE = "touch_scale"
        private const val KEY_TOUCH_OPACITY = "touch_opacity"
        private const val KEY_TOUCH_LAYOUT_PREFIX = "touch_layout_"
        private const val KEY_FLUTE_OVERLAY = "flute_overlay_enabled"
        private const val KEY_GYRO_ENABLED = "gyro_aiming_enabled"
        private const val KEY_GYRO_SENSITIVITY = "gyro_sensitivity"
        private const val KEY_GLYPH_SET = "gamepad_glyph_set"
        private const val KEY_BUTTON_REMAP = "button_remap_json"
        private const val KEY_RUMBLE_MODE = "rumble_mode"
        private const val KEY_RUMBLE_INTENSITY = "rumble_intensity"
        private const val KEY_DUALSENSE_GYRO = "dualsense_gyro_enabled"
        private const val KEY_DUALSENSE_LIGHTBAR = "dualsense_lightbar_enabled"

        private const val KEY_THEME_MODE = "theme_mode"
        private const val KEY_UI_CHIMES = "ui_chimes_enabled"
        private const val KEY_AUDIO_LATENCY = "audio_latency"
        private const val KEY_LANGUAGE = "language"

        private const val KEY_ADB_CONTROL = "adb_control_enabled"
        private const val KEY_CUSTOM_TURNIP_PATH = "custom_turnip_driver_path"
        private const val KEY_WIFI_ONLY_UPDATES = "wifi_only_updates"
        private const val KEY_RECOMPIA_OPT_OUT = "recompia_opt_out"

        private const val KEY_DUMP_PATH = "dump_path"
        private const val KEY_OPTIMIZE_FOR_PHONE = "optimize_for_phone"
        private const val KEY_LAST_PLAYED_EPOCH = "last_played_epoch_ms"
        private const val KEY_TOTAL_PLAYTIME_SEC = "total_playtime_seconds"
        private const val KEY_ONBOARDING_COMPLETE = "onboarding_complete"
        private const val KEY_LAUNCHER_OPENS = "launcher_opens"
        private const val KEY_DONATION_PROMPT_OFF = "donation_prompt_off"
        private const val KEY_DONATION_SESSION_START = "donation_session_start_ms"
        private const val KEY_DONATION_LAST_SHOWN = "donation_last_shown_ms"
        private const val KEY_DONATION_SHOWN_AT_OPENS = "donation_shown_at_opens"
        private const val KEY_DONATION_AMOUNT_INDEX = "donation_amount_index"
        private const val KEY_DONATION_OTHER_AMOUNT = "donation_other_amount"
        private const val KEY_DONATION_METHOD = "donation_method"
    }
}
