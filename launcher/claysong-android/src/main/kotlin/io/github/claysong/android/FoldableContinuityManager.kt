// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.TouchControllerModel

/**
 * Manages foldable cover <-> inner screen continuity (REQ-11) without
 * restarting the game. Automatically switches per-screen render scale,
 * aspect mode, and Eden-style on-screen gamepad layout profile.
 */
class FoldableContinuityManager(
    private val touchLayoutStore: TouchControllerModel.LayoutStore,
    private val onApplyScreenPreset: (scalePct: Int, nativeHud: Boolean, renderScreenAspect: Boolean) -> Unit =
        { scale, hud, aspect -> EngineApiBridge.applyScreenPreset(scale, hud, aspect) }
) {

    data class ScreenGeometry(
        val widthPx: Int,
        val heightPx: Int,
        val smallestWidthDp: Int,
        val isFoldableDevice: Boolean
    ) {
        val aspectRatio: Float
            get() {
                if (widthPx <= 0 || heightPx <= 0) return 1.0f
                val longEdge = maxOf(widthPx, heightPx).toFloat()
                val shortEdge = minOf(widthPx, heightPx).toFloat()
                return longEdge / shortEdge
            }
    }

    data class ScreenPreset(
        val profile: TouchControllerModel.ScreenProfile,
        val screenScalePct: Int,
        val nativeHud: Boolean,
        val renderScreenAspect: Boolean
    )

    private val perScreenPresets = mutableMapOf(
        TouchControllerModel.ScreenProfile.COVER to ScreenPreset(
            profile = TouchControllerModel.ScreenProfile.COVER,
            screenScalePct = 45,
            nativeHud = true,
            renderScreenAspect = true
        ),
        TouchControllerModel.ScreenProfile.INNER to ScreenPreset(
            profile = TouchControllerModel.ScreenProfile.INNER,
            screenScalePct = 55,
            nativeHud = true,
            renderScreenAspect = true
        ),
        TouchControllerModel.ScreenProfile.CANDYBAR to ScreenPreset(
            profile = TouchControllerModel.ScreenProfile.CANDYBAR,
            screenScalePct = 50,
            nativeHud = true,
            renderScreenAspect = true
        )
    )

    var activeScreenPreset: ScreenPreset = perScreenPresets.getValue(TouchControllerModel.ScreenProfile.CANDYBAR)
        private set

    fun classifyScreen(geometry: ScreenGeometry): TouchControllerModel.ScreenProfile {
        if (!geometry.isFoldableDevice) {
            return TouchControllerModel.ScreenProfile.CANDYBAR
        }
        // Unfolded inner screens are wider (smallestWidthDp >= 580) and closer to square (aspect <= 1.55)
        return if (geometry.smallestWidthDp >= 580 || geometry.aspectRatio <= 1.55f) {
            TouchControllerModel.ScreenProfile.INNER
        } else {
            TouchControllerModel.ScreenProfile.COVER
        }
    }

    fun updateScreenPreset(preset: ScreenPreset) {
        perScreenPresets[preset.profile] = preset
        if (activeScreenPreset.profile == preset.profile) {
            activeScreenPreset = preset
            onApplyScreenPreset(preset.screenScalePct, preset.nativeHud, preset.renderScreenAspect)
        }
    }

    fun onDisplayChanged(geometry: ScreenGeometry): ScreenPreset {
        val profile = classifyScreen(geometry)
        val preset = perScreenPresets.getValue(profile)
        activeScreenPreset = preset
        touchLayoutStore.activeProfile = profile
        onApplyScreenPreset(preset.screenScalePct, preset.nativeHud, preset.renderScreenAspect)
        return preset
    }
}
