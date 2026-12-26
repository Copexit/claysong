// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.LogScrubber
import io.github.claysong.launchercore.ThemeEngine
import io.github.claysong.launchercore.TouchControllerModel

/**
 * Manages all launcher settings: Graphics & Presets, Display (HDR, exact
 * refresh-divisor FPS caps, frame-rate vote), Controls (Eden-style on-screen
 * gamepad, auto-hide on physical pad, gamepad glyphs, rumble, gyro), Theme &
 * Accessibility, Advanced opt-in experiments, and Crash Reporting
 * (NONE by default).
 */
class SettingsViewModel(
    deviceClass: PresetCatalog.DeviceClass = PresetCatalog.DeviceClass.SD_8_GEN3,
    refreshHz: Int = 120
) {

    data class UiState(
        val deviceClass: PresetCatalog.DeviceClass,
        val displayRefreshHz: Int,
        val preset: PresetCatalog.EnginePreset,
        val themeMode: ThemeEngine.ThemeMode = ThemeEngine.ThemeMode.TERRACOTTA,
        val colorBlindMode: ThemeEngine.ColorBlindMode = ThemeEngine.ColorBlindMode.NONE,
        val autoHideTouchOverlay: Boolean = true,
        val glyphSetOverride: GamepadManager.GlyphSet? = null,
        val rumbleIntensity: Float = 0.8f,
        val crashReporterMode: LogScrubber.CrashReporterMode = LogScrubber.CrashReporterMode.NONE,
        val reducedMotion: Boolean = false
    ) {
        val exactFpsDivisors: List<Int>
            get() = PresetCatalog.exactDivisorsForRefreshHz(displayRefreshHz)
    }

    private var state = UiState(
        deviceClass = deviceClass,
        displayRefreshHz = refreshHz,
        preset = PresetCatalog.presetFor(deviceClass, PresetCatalog.DEFAULT_TIER, refreshHz)
    )

    fun uiState(): UiState = state

    fun selectPresetTier(tier: PresetCatalog.PresetTier): UiState {
        val updated = PresetCatalog.presetFor(state.deviceClass, tier, state.displayRefreshHz)
            .copy(
                perfHudLevel = state.preset.perfHudLevel,
                hdrMode = state.preset.hdrMode,
                rumbleMode = state.preset.rumbleMode,
                gyroEnabled = state.preset.gyroEnabled,
                gyroSensitivity = state.preset.gyroSensitivity,
                inputMode = state.preset.inputMode
            )
        state = state.copy(preset = updated)
        return state
    }

    fun setFpsCap(fps: Int): UiState {
        state = state.copy(preset = state.preset.copy(fpsCap = fps.coerceAtLeast(0)))
        return state
    }

    fun setFrameRateVote(enabled: Boolean): UiState {
        state = state.copy(preset = state.preset.copy(frameRateVote = enabled))
        return state
    }

    fun setHdrMode(mode: PresetCatalog.HdrMode): UiState {
        state = state.copy(preset = state.preset.copy(hdrMode = mode))
        return state
    }

    fun setUpscaler(mode: PresetCatalog.UpscalerMode, sharpness: Float = state.preset.sharpness): UiState {
        state = state.copy(
            preset = state.preset.copy(
                upscaler = mode,
                sharpness = sharpness.coerceIn(0f, 1f)
            )
        )
        return state
    }

    fun setPerfHudLevel(level: PresetCatalog.PerfHudLevel): UiState {
        state = state.copy(preset = state.preset.copy(perfHudLevel = level))
        EngineApiBridge.setPerfHudLevel(level)
        return state
    }

    fun setRumble(mode: GamepadManager.RumbleMode, intensity: Float): UiState {
        state = state.copy(
            preset = state.preset.copy(rumbleMode = mode),
            rumbleIntensity = intensity.coerceIn(0f, 1f)
        )
        return state
    }

    fun setGyro(enabled: Boolean, sensitivity: Float): UiState {
        state = state.copy(
            preset = state.preset.copy(
                gyroEnabled = enabled,
                gyroSensitivity = sensitivity.coerceIn(0.1f, 3.0f)
            )
        )
        return state
    }

    fun setInputMode(mode: TouchControllerModel.InputMode, autoHideWhenPadActive: Boolean): UiState {
        state = state.copy(
            preset = state.preset.copy(inputMode = mode),
            autoHideTouchOverlay = autoHideWhenPadActive
        )
        return state
    }

    fun setTheme(mode: ThemeEngine.ThemeMode, colorBlindMode: ThemeEngine.ColorBlindMode): UiState {
        state = state.copy(themeMode = mode, colorBlindMode = colorBlindMode)
        return state
    }

    fun setSimplifiedRendering(config: PresetCatalog.SimplifiedRenderingConfig): UiState {
        state = state.copy(preset = state.preset.copy(simplifiedRendering = config))
        return state
    }
}
