// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.TouchControllerModel

/**
 * Defines Claysong's rendering presets per device class, in the order the UI lists them: Potato (the lightest),
 * Optimized (id OPTIMIZED_LOSSY: Full plus seven measured lossy switches, the default for new installs), Full (id SWEET_SPOT,
 * Phone Sweet Spot, the phone-tuned trade-offs) and Original (the faithful Switch 2 reference). Their engine switches and game options
 * come from the engine configuration's `presets` (claysong_config.json, through GeneratedEngineConfigSpec),
 * exact refresh-divisor frame caps (120 Hz -> 40/30/24/20; 60 Hz -> 30/20),
 * HDR mode, upscaler selection (SGSR default, SGSR2, or Bilinear + sharpness),
 * Perf HUD levels (Off/Compact/Full), and opt-in Advanced experiments, simpler shadows and fast shader math
 * (Decision #5: never enabled in any preset).
 */
object PresetCatalog {

    enum class DeviceClass {
        SD_8_ELITE_GEN5,
        SD_8_ELITE,
        SD_8_GEN3,
        SD_8_GEN2
    }

    enum class PresetTier(
        val specKey: String,
        val rxVkPreset: String? = null,
        val stringKey: String = specKey
    ) {
        // (the UI lists them in this order: Potato, Optimized, Full, Original; the names are the ids saved in prefs, so a
        // saved choice keeps its meaning: OPTIMIZED_LOSSY shows as "Optimized", SWEET_SPOT as "Full")
        POTATO("potato"),
        OPTIMIZED_LOSSY("sweetspot", "optimized-lossy", "lossy"),
        SWEET_SPOT("sweetspot"),
        ORIGINAL("original");

        /** Engine env this preset sets (`claysong_config.json` presets.<name>.env), plus RX_VK_PRESET when set. */
        val env: Map<String, String>
            get() {
                val base = GeneratedEngineConfigSpec.PRESET_ENV.getValue(specKey)
                return if (rxVkPreset != null) base + ("RX_VK_PRESET" to rxVkPreset) else base
            }

        /** In-place values for translator-stamp prefix keys (presets.<name>.stamp_prefix_overrides). */
        val stampPrefixOverrides: Map<String, String>
            get() = GeneratedEngineConfigSpec.PRESET_STAMP_PREFIX_OVERRIDES.getValue(specKey)

        /** Game options this preset sets (presets.<name>.game_options). */
        val gameOptions: Map<String, String> get() = GeneratedEngineConfigSpec.PRESET_GAME_OPTIONS.getValue(specKey)

        companion object {
            /**
             * A saved preset name: the current names as they are, the former Native as Original, and Phone or anything
             * else (the older Performance / Balanced / Quality) as Phone Sweet Spot, what those installs ran. No saved
             * name (a fresh install) is the default, [DEFAULT_TIER].
             */
            fun fromStored(name: String?): PresetTier = when {
                name.equals("NATIVE", ignoreCase = true) -> ORIGINAL
                // (the preset's earlier names, Phase 2's "non-exact")
                name.equals("PHONE_OPTIMIZED_NON_EXACT", ignoreCase = true) || name.equals("phone-optimized-non-exact", ignoreCase = true) ||
                    name.equals("optimized-lossy", ignoreCase = true) -> OPTIMIZED_LOSSY
                name == null -> DEFAULT_TIER
                else -> entries.firstOrNull { it.name.equals(name, ignoreCase = true) } ?: SWEET_SPOT
            }
        }
    }

    /**
     * The Optimized lossy preset's switches, each also a setting of its own (Settings > Advanced): 0 off, or the one value
     * that was measured. The renderer reads the RX_VK_ ones (gpu/vk/vk_live_flags.h), the game library HOS_P2_SHADOW_CASCADES
     * (host/hos_thread.c). None is a translator or cache-key switch: no re-prepare.
     */
    enum class LossySwitch(val env: String, val onValue: Int) {
        OCC_SKIP("RX_VK_P2_OCC_SKIP", 8),
        OCC_GROUP("RX_VK_P2_OCC_GROUP", 8),
        OCC_MIN("RX_VK_P2_OCC_MIN", 16),
        GAME_AA("RX_VK_P2_GAME_AA", 1),
        MESH_SHADOW_SKIP("RX_VK_PHONE_MESH_SHADOW_SKIP", 1),
        SHADOW_CASCADES("HOS_P2_SHADOW_CASCADES", 1),
        CUBE_DIRTY("RX_VK_P2_CUBE_DIRTY", 1);

        /** A stored value as one of the two this switch takes. */
        fun sanitize(v: Int): Int = if (v == 0) 0 else onValue

        /** The switch's value under [tier]. */
        fun valueFor(tier: PresetTier): Int = if (tier == PresetTier.OPTIMIZED_LOSSY) onValue else 0
    }

    /**
     * New installs start on this preset: Optimized lossy, built on presets.default (Sweet Spot)
     * with its seven switches on. A saved choice is never changed.
     */
    val DEFAULT_TIER: PresetTier =
        PresetTier.entries.first { it.specKey == GeneratedEngineConfigSpec.DEFAULT_PRESET && it.rxVkPreset == "optimized-lossy" }

    /**
     * The HDR row. The engine's `hdr` option: 0 SDR, 1 Expanded (the game's SDR picture stretched to HDR10 by the
     * renderer), 2 Native (the game is told its display is HDR10 and renders its own PQ picture, presented as is).
     * Auto is Native on a display that reports HDR10, else SDR. On and Native ask for HDR10 on any display; the engine
     * stays SDR when the surface lists no HDR10 format.
     */
    enum class HdrMode(val envValue: String) {
        AUTO("auto"),
        ON("on"),
        NATIVE("native"),
        OFF("off");

        fun engineValue(displaySupportsHdr10: Boolean): Int = when (this) {
            OFF -> 0
            AUTO -> if (displaySupportsHdr10) 2 else 0
            ON -> 1
            NATIVE -> 2
        }

        companion object {
            fun fromValue(value: String?): HdrMode {
                if (value.isNullOrBlank()) return AUTO
                return entries.firstOrNull {
                    it.envValue.equals(value, ignoreCase = true) ||
                        it.name.equals(value, ignoreCase = true)
                } ?: AUTO
            }
        }
    }

    enum class UpscalerMode(val envValue: String, val sgsrEnvValue: Int, val label: String) {
        SGSR("sgsr", 1, "SGSR"),
        SGSR2("sgsr2", 2, "SGSR2"),
        BILINEAR("bilinear", 0, "Bilinear")
    }

    enum class PerfHudLevel(val envValue: Int) {
        OFF(0),
        COMPACT(1),
        FULL(2)
    }

    enum class BatchSplitProfile(
        val prefValue: String,
        val partMin: Int,
        val partMax: Int,
        val partFirst: Int
    ) {
        FAST("fast", 256, 512, 128),
        DEFAULT("default", -1, -1, -1),
        AGGRESSIVE("aggressive", 128, 256, 64);

        companion object {
            fun fromPref(value: String?): BatchSplitProfile =
                entries.firstOrNull { it.prefValue == value } ?: AGGRESSIVE
        }
    }

    enum class CpuPinProfile(
        val prefValue: String,
        val hosPin: String,
        val recorderPin: String
    ) {
        STANDARD("standard", "Presentation Thread=80,MainThread=7c,*=7c", "60"),
        ECO("eco", "Presentation Thread=60,MainThread=03,*=03", "1c");

        companion object {
            fun fromPref(value: String?): CpuPinProfile =
                entries.firstOrNull { it.prefValue == value } ?: STANDARD
        }
    }

    enum class TurnipGmemProfile(val prefValue: String) {
        DEFAULT("default"),
        PROFILED("profiled"),
        TWO_TILE_64("two_tile_64");

        companion object {
            fun fromPref(value: String?): TurnipGmemProfile =
                entries.firstOrNull { it.prefValue == value } ?: DEFAULT
        }
    }

    /**
     * Opt-in Advanced / Experiments settings (Decision #5).
     * Always disabled in every preset.
     */
    data class SimplifiedRenderingConfig(
        val simplifiedShadows: Boolean = false,
        val fastMathAggressive: Boolean = false
    )

    data class EnginePreset(
        val tier: PresetTier,
        val deviceClass: DeviceClass,
        val driverFilename: String = "libturnip_claysong.so",
        val memoryMb: Int = 9809,
        val handheldMode: Boolean = true,
        val renderScreenAspect: Boolean = true,
        val screenScalePct: Int = 60,
        val fieldOfView: Int = 80,
        val anisoOverride: Int = 8,
        val rcasSharpness: Int = 40,
        val texLodBiasCenti: Int = -50,
        val grassDistance: Int = 4,
        val presentEventWait: Boolean = true,
        val batchSplitProfile: BatchSplitProfile = BatchSplitProfile.AGGRESSIVE,
        val texHardCapMb: Int = 896,
        val cubemapRate: Int = 0,
        val farShadowHalfRate: Int = 2,
        val disableIdleRumblePolling: Boolean = false,
        val cpuPinProfile: CpuPinProfile = CpuPinProfile.STANDARD,
        val turnipGmemProfile: TurnipGmemProfile = TurnipGmemProfile.DEFAULT,
        val nativeHud: Boolean = true,
        val scene1To1: Boolean = false,
        val shadowRes: Int = 768,
        val shadowSplits: Boolean = true,
        val upscaler: UpscalerMode = UpscalerMode.SGSR,
        val sharpness: Float = 0.40f,
        val sgsrPresent: Boolean = false,
        val drsEnabled: Boolean = false,
        val fastMath: Boolean = true,
        val pcacheLoad: Boolean = false,
        val precompileOnBoot: Boolean = true,
        val fpsCap: Int = 30,
        val frameRateVote: Boolean = true,
        val hdrMode: HdrMode = HdrMode.AUTO,
        val hdrPaperWhiteNits: Int = 0,
        val hdrPeakBrightnessNits: Int = 0,
        val hdrContrastPct: Int = 100,
        val perfHudLevel: PerfHudLevel = PerfHudLevel.OFF,
        val rumbleMode: GamepadManager.RumbleMode = GamepadManager.RumbleMode.BOTH,
        val gyroEnabled: Boolean = true,
        val gyroSensitivity: Float = 1.0f,
        val inputMode: TouchControllerModel.InputMode = TouchControllerModel.InputMode.TOUCH_GAMEPAD,
        val claysongOverrides: Map<String, String> = defaultClaysongOverrides(),
        val simplifiedRendering: SimplifiedRenderingConfig = SimplifiedRenderingConfig(),
        /** The Optimized lossy switches ([LossySwitch]); a missing one is 0. */
        val lossy: Map<LossySwitch, Int> = emptyMap()
    )

    fun defaultClaysongOverrides(tier: PresetTier = DEFAULT_TIER): Map<String, String> =
        LinkedHashMap(GeneratedEngineConfigSpec.GAME_OPTIONS_COMMON) + tier.gameOptions

    /**
     * The lowest frame-rate cap offered: the engine's lowest (host/nn_vi.c fps_of runs a cap under 10 at 60; 10 to 14 keep
     * game time on the clock, game-core video.rs slowest_rate). Only exact divisors of a refresh rate are offered: the
     * engine paces any cap, but one that does not divide the screen's rate (16 or 18 at 60 or 120 Hz) is shown on an
     * uneven vsync pattern.
     */
    const val MIN_FPS_CAP: Int = 10

    /**
     * Dynamically computes exact integer sub-divisor frame caps (`< refreshHz`
     * and `>= MIN_FPS_CAP` fps) for smooth pacing without judder on any LTPO or
     * fixed-refresh panel (e.g. 60, 80, 90, 120, 144 Hz).
     */
    fun exactDivisorsForRefreshHz(refreshHz: Int): List<Int> {
        if (refreshHz < 24) return listOf(30, 20)
        val result = mutableListOf<Int>()
        for (k in 2..refreshHz) {
            if (refreshHz % k == 0) {
                val fps = refreshHz / k
                if (fps >= MIN_FPS_CAP) {
                    result.add(fps)
                }
            }
        }
        return result.distinct().sortedDescending()
    }

    /**
     * Full selectable frame-cap list for UI dropdowns, including uncapped (0),
     * every supported refresh rate itself (`k = 1`), and all exact integer divisors
     * (`>= MIN_FPS_CAP` fps) across all supported display refresh rates, ordered as 0 first
     * then descending.
     */
    fun availableFpsCaps(supportedRefreshRatesHz: List<Int>): List<Int> {
        val validRates = supportedRefreshRatesHz.filter { it >= 24 }.distinct()
        val effectiveRates = if (validRates.isEmpty()) listOf(60) else validRates
        val caps = linkedSetOf<Int>()
        for (hz in effectiveRates) {
            for (k in 1..hz) {
                if (hz % k == 0) {
                    val fps = hz / k
                    if (fps >= MIN_FPS_CAP) {
                        caps.add(fps)
                    }
                }
            }
        }
        return listOf(0) + caps.sortedDescending()
    }

    /**
     * Single-refresh-rate convenience overload delegating to [availableFpsCaps].
     */
    fun availableFpsCaps(refreshHz: Int): List<Int> =
        availableFpsCaps(listOf(refreshHz))

    /**
     * Formats one or more supported display refresh rates for settings labels:
     * `[60]` -> `"60 Hz"`, `[60, 90]` -> `"60 & 90 Hz"`, `[60, 90, 120]` -> `"60, 90 & 120 Hz"`.
     */
    fun formatRefreshRatesLabel(ratesHz: List<Int>): String {
        val sorted = ratesHz.filter { it >= 24 }.distinct().sorted()
        val effective = if (sorted.isEmpty()) listOf(60) else sorted
        return when (effective.size) {
            1 -> "${effective[0]} Hz"
            2 -> "${effective[0]} & ${effective[1]} Hz"
            else -> "${effective.dropLast(1).joinToString(", ")} & ${effective.last()} Hz"
        }
    }

    /**
     * Selects the optimal hardware display refresh rate for a target [fpsCap]:
     * - If uncapped (`fpsCap <= 0`), returns the highest supported refresh rate.
     * - Otherwise picks the lowest supported rate `r >= fpsCap` where `r % fpsCap == 0`
     *   (e.g. 45 fps -> 90 Hz, 60 fps -> 60 Hz, 40 fps -> 80 or 120 Hz).
     * - Falls back to the highest supported refresh rate if no exact multiple exists.
     */
    fun preferredRefreshRateForCap(fpsCap: Int, supportedRefreshRatesHz: List<Int>): Int {
        val sorted = supportedRefreshRatesHz.filter { it >= 24 }.distinct().sorted()
        if (sorted.isEmpty()) return 60
        if (fpsCap <= 0) return sorted.last()
        return sorted.firstOrNull { rate -> rate >= fpsCap && rate % fpsCap == 0 } ?: sorted.last()
    }

    /**
     * The lowest render scale the sliders set (Potato sets 40%). The engine reads HOS_SCREEN_SCALE_PCT for the 3D at 20
     * to 100 (game-core output.rs and the widescreen mod's picture.rs clamp(20, 100)); the HUD stays at the screen's size.
     */
    const val MIN_SCALE_PCT: Int = 20

    fun presetFor(deviceClass: DeviceClass, tier: PresetTier, refreshHz: Int = 120): EnginePreset {
        val defaultCap = 30

        val env = tier.env
        // Render resolution share: Sweet Spot by device class (the former Balanced column); Potato and Original take the
        // preset's own HOS_SCREEN_SCALE_PCT (40 on every phone; 100 on Original, where the screen-aspect path is off and
        // the game draws its own handheld size)
        val scalePct = (if (tier == PresetTier.SWEET_SPOT || tier == PresetTier.OPTIMIZED_LOSSY) {
            when (deviceClass) {
                DeviceClass.SD_8_ELITE_GEN5, DeviceClass.SD_8_ELITE -> 55
                DeviceClass.SD_8_GEN3 -> 50
                DeviceClass.SD_8_GEN2 -> 45
            }
        } else {
            env.getValue("HOS_SCREEN_SCALE_PCT").toInt()
        }).coerceIn(MIN_SCALE_PCT, 100)
        // HOS_SHADOW_RES 0 = the game's own sun cascades (Original); 768 on Sweet Spot, 64 (the engine's smallest) on Potato
        val shadowRes = env.getValue("HOS_SHADOW_RES").toInt()
        // Original: no added upscaler and no sharpening (RX_VK_SGSR=0, the game's own sharpness 0)
        val sgsr = env.getValue("RX_VK_SGSR") != "0"

        // Keep guest anisotropic_filtering=0 in every preset (game_options_common): RX_VK_ANISO_OVERRIDE=8
        // already sets hardware 8x AF, whereas guest anisotropic_filtering > 0 clears
        // Program::Answer bit 0x40u (W75_SINGLE_MIP_LOD) and invalidates all precompiled shaders.
        val overrides = defaultClaysongOverrides(tier)

        return EnginePreset(
            tier = tier,
            deviceClass = deviceClass,
            screenScalePct = scalePct,
            renderScreenAspect = env.getValue("HOS_RENDER_SCREEN_ASPECT") == "1",
            nativeHud = env.getValue("HOS_NATIVE_HUD") == "1",
            shadowRes = shadowRes,
            anisoOverride = env.getValue("RX_VK_ANISO_OVERRIDE").toInt(),
            shadowSplits = false,   // (the single config decides: HOS_SHADOW_SPLITS=0 in play)
            texLodBiasCenti = env.getValue("RX_VK_TEX_LOD_BIAS_CENTI").toInt(),
            // (Sweet Spot draws the game's full grass reach, 1.0x (grass_distance=0); Potato none,
            // the grass mod's 0x (5, from the config). Neither is a cache-key input)
            grassDistance = if (tier == PresetTier.SWEET_SPOT || tier == PresetTier.OPTIMIZED_LOSSY) 0 else overrides.getValue("system/grass:grass_distance").toInt(),
            farShadowHalfRate = env.getValue("RX_VK_PHONE_SHADOW_HALFRATE").toInt(),
            upscaler = if (sgsr) UpscalerMode.SGSR else UpscalerMode.BILINEAR,
            sharpness = if (sgsr) 0.40f else 0f,
            rcasSharpness = if (sgsr) 40 else 0,
            sgsrPresent = false,
            drsEnabled = false,
            fpsCap = defaultCap,
            frameRateVote = true,
            hdrMode = HdrMode.AUTO,
            perfHudLevel = PerfHudLevel.OFF,
            claysongOverrides = overrides,
            // Decision #5: the experiments are strictly opt-in under Advanced / Experiments
            simplifiedRendering = SimplifiedRenderingConfig(),
            lossy = LossySwitch.entries.associateWith { it.valueFor(tier) }
        )
    }
}
