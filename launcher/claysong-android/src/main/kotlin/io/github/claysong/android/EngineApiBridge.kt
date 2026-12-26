// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Context
import android.util.Log
import io.github.claysong.android.game.ControlBridgeClient
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.launchercore.PrepareCoordinator
import org.json.JSONObject
import java.io.File

/**
 * JNI bridge declaring all Engine <-> App hooks (REQ-01 through REQ-14).
 *
 * All calls degrade gracefully when libclaysong.so is not yet loaded or when
 * an optional hook is not implemented by the engine.
 */
object EngineApiBridge {

    @Volatile
    var isNativeLoaded: Boolean = false
        private set

    /**
     * Section 11.1 canonical engine-computed cache identity returned by [queryCacheKey].
     */
    data class LiveCacheKey(
        val schema: Int,
        val cacheKey: String,
        val driverBuildId: String,
        val engineBuildId: String,
    )

    /**
     * Optional test hook for JVM / Robolectric tests to supply deterministic Section 11.1
     * `nativeQueryCacheKey` JSON payloads without ARM64 native code. Reset to `null` in `@After`.
     */
    @Volatile
    var testCacheKeyProvider: ((String) -> String?)? = null

    // REQ-07 Rumble callback interface
    fun interface RumbleListener {
        fun onRumble(padIndex: Int, lowFreq: Float, highFreq: Float, durationMs: Int)
    }

    // REQ-08 DualSense / DualShock light bar RGB callback interface
    fun interface LedListener {
        fun onLedColor(padIndex: Int, red: Int, green: Int, blue: Int)
    }

    // REQ-10 In-game overlay panel trigger callback interface
    fun interface PanelTriggerListener {
        fun onOpenInGamePanel()
    }

    private var panelTriggerListener: PanelTriggerListener? = null

    @Volatile
    var defaultNativeLibDir: File? = null

    fun configureNativeLibDir(context: Context) {
        val dir = context.applicationInfo?.nativeLibraryDir?.takeIf { it.isNotBlank() }?.let(::File)
        if (dir != null) {
            defaultNativeLibDir = dir
        }
    }

    fun tryLoadNativeLibrary(internalFilesDir: File? = null, nativeLibDir: File? = null): Boolean {
        if (isNativeLoaded) return true
        try {
            System.loadLibrary("claysong")
            isNativeLoaded = true
            return true
        } catch (_: UnsatisfiedLinkError) {
            // Expected on publicDist where libclaysong.so is user-imported rather than bundled.
        }
        if (internalFilesDir != null) {
            val execLib = PackImporter.resolveExecutableGameLib(internalFilesDir)
            if (execLib != null) {
                val effectiveNativeLibDir = nativeLibDir ?: defaultNativeLibDir
                if (effectiveNativeLibDir != null) {
                    runCatching { PackImporter.ensureTurnipDriverSymlinks(internalFilesDir, effectiveNativeLibDir) }
                }
                runCatching {
                    execLib.setReadable(false, false)
                    execLib.setReadable(true, true)
                    execLib.setWritable(false, false)
                    execLib.setExecutable(false, false)
                    execLib.setExecutable(true, true)
                }
                for (dep in listOf("c++_shared", "claysong_vk")) {
                    try {
                        System.loadLibrary(dep)
                    } catch (_: UnsatisfiedLinkError) {
                        // Best-effort: dependency may already be loaded or absent in JVM tests.
                    }
                }
                try {
                    System.load(execLib.absolutePath)
                    isNativeLoaded = true
                    return true
                } catch (e: UnsatisfiedLinkError) {
                    Log.e("Claysong", "game library ${execLib.absolutePath} could not be loaded: $e", e)
                } catch (e: SecurityException) {
                    Log.e("Claysong", "game library ${execLib.absolutePath} could not be loaded: $e", e)
                }
            }
        }
        isNativeLoaded = false
        return false
    }

    // --- REQ-01: Pack format metadata ---
    fun checkPackCompatibility(dataDir: File, coordinator: PrepareCoordinator): PrepareCoordinator.PackCompatibility =
        coordinator.checkPackCompatibility(dataDir)

    // --- REQ-02: First-boot pipeline precompile pause/resume ---
    fun setPrecompilePaused(paused: Boolean, dataDir: File? = null) {
        dataDir?.let { PrepareCoordinator().setPrecompilePauseFlag(it, paused) }
        if (isNativeLoaded) {
            runCatching { nativeSetPrecompilePaused(paused) }
        }
    }

    // --- REQ-04: Frame-rate vote ---
    fun setFrameRateVote(enabled: Boolean, targetFps: Int) {
        if (isNativeLoaded) {
            runCatching { nativeSetFrameRateVote(enabled, targetFps) }
        }
    }

    // --- REQ-05: Perf HUD runtime toggle ---
    // The engine's live flag RX_VK_PERF_HUD over the control socket: applied on the next frame and logged as
    // 'vk: perf HUD level N'. (No game running: the socket is closed and nothing happens.)
    fun setPerfHudLevel(level: PresetCatalog.PerfHudLevel) {
        ControlBridgeClient.sendVkFlag("RX_VK_PERF_HUD", level.envValue)
    }

    // --- REQ-07: Rumble bridge ---
    fun registerRumbleCallback(listener: RumbleListener?) {
        if (isNativeLoaded) {
            runCatching { nativeRegisterRumbleCallback(listener) }
        }
    }

    // --- REQ-08: Gyro aiming & DualSense LED ---
    fun submitGyroSample(
        gx: Float,
        gy: Float,
        gz: Float,
        ax: Float,
        ay: Float,
        az: Float,
        timestampNs: Long
    ) {
        if (isNativeLoaded) {
            runCatching { nativeSubmitGyroSample(gx, gy, gz, ax, ay, az, timestampNs) }
        }
    }

    fun registerLedCallback(listener: LedListener?) {
        if (isNativeLoaded) {
            runCatching { nativeRegisterLedCallback(listener) }
        }
    }

    // --- REQ-09: Eden-style on-screen gamepad & 5-note flute virtual pad ---
    fun submitVirtualPadState(
        buttonsMask: Int,
        lx: Float,
        ly: Float,
        rx: Float,
        ry: Float,
        lt: Float,
        rt: Float
    ) {
        if (isNativeLoaded) {
            runCatching { nativeSubmitVirtualPadState(buttonsMask, lx, ly, rx, ry, lt, rt) }
        }
    }

    // --- REQ-10: In-game panel trigger & clean pause ---
    fun setEmulationPaused(paused: Boolean) {
        if (isNativeLoaded) {
            runCatching { nativeSetEmulationPaused(paused) }
        }
    }

    fun setPanelTriggerListener(listener: PanelTriggerListener?) {
        panelTriggerListener = listener
    }

    /**
     * Called from native code when Guide/Home or L3+R3 combo is detected (REQ-10).
     */
    @Suppress("unused")
    @JvmStatic
    fun onOpenInGamePanel() {
        panelTriggerListener?.onOpenInGamePanel()
    }

    // --- REQ-11: Foldable cover <-> inner live screen preset ---
    fun applyScreenPreset(scalePct: Int, nativeHud: Boolean, renderScreenAspect: Boolean) {
        if (isNativeLoaded) {
            runCatching {
                nativeApplyScreenPreset(
                    scalePct.coerceIn(40, 100),
                    if (nativeHud) 1 else 0,
                    if (renderScreenAspect) 1 else 0
                )
            }
        }
    }

    // --- Live runtime upscaler & HDR hot-switching ---
    fun setUpscalerMode(mode: Int) {
        if (isNativeLoaded) {
            runCatching { nativeSetUpscalerMode(mode) }
        }
    }

    fun setHdrMode(mode: Int) {
        ControlBridgeClient.sendOptionSet("hdr", mode.coerceIn(0, 2))
    }

    fun setHdrOptions(
        mode: Int,
        paperWhiteNits: Int,
        peakBrightnessNits: Int,
        contrastPct: Int
    ) {
        ControlBridgeClient.sendOptionSet("hdr", mode.coerceIn(0, 2))
        ControlBridgeClient.sendOptionSet("hdr_paper_white", paperWhiteNits.coerceIn(80, 400))
        ControlBridgeClient.sendOptionSet("hdr_peak_brightness", peakBrightnessNits.coerceIn(400, 4000))
        ControlBridgeClient.sendOptionSet("hdr_contrast", contrastPct.coerceIn(50, 200))
    }

    // --- REQ-12: Safe suspend, transactional save flush & crash marker ---
    fun requestSaveFlushAndSuspend() {
        if (isNativeLoaded) {
            runCatching { nativeRequestSaveFlushAndSuspend() }
        }
    }

    fun crashMarkerFile(dataDir: File): File = File(dataDir, "claysong_crash.txt")

    fun hasCrashMarker(dataDir: File): Boolean = crashMarkerFile(dataDir).let { it.exists() && it.length() > 0L }

    // --- REQ-14: Headless pre-launch shader & pipeline pre-compilation ---
    fun runHeadlessShaderPrecompile(
        requestJsonPath: String,
        internalFilesDir: File? = null,
        nativeLibDir: File? = null,
    ): Int {
        if (!isNativeLoaded && !tryLoadNativeLibrary(internalFilesDir, nativeLibDir)) return -1
        return try {
            nativeRunHeadlessShaderPrecompile(requestJsonPath)
        } catch (_: UnsatisfiedLinkError) {
            -1
        }
    }

    // --- Section 11.1: Engine-computed canonical cache key query ---
    private val queryLock = Any()

    fun queryCacheKey(
        envPath: String,
        internalFilesDir: File? = null,
        nativeLibDir: File? = null,
    ): LiveCacheKey? {
        val rawJson = testCacheKeyProvider?.let { provider ->
            runCatching { provider.invoke(envPath) }.getOrNull()
        } ?: synchronized(queryLock) {
            // (one query at a time: each loads its env file into the process environment and starts the renderer's
            // init; two at once (Home's readiness and the Prepared setups probes) crashed in mkwvk_init, 2026-12-11)
            if (!isNativeLoaded && !tryLoadNativeLibrary(internalFilesDir, nativeLibDir)) return null
            try {
                nativeQueryCacheKey(envPath)
            } catch (_: UnsatisfiedLinkError) {
                null
            }
        }
        val trimmed = rawJson?.trim().orEmpty()
        if (trimmed.isEmpty()) return null
        return runCatching {
            val json = JSONObject(trimmed)
            val schema = json.optInt("schema", 0)
            if (schema != 1) return@runCatching null
            val cacheKey = json.optString("cache_key", "").trim()
            val driverBuildId = json.optString("driver_build_id", "").trim()
            val engineBuildId = json.optString("engine_build_id", "").trim()
            if (cacheKey.isBlank() || driverBuildId.isBlank()) return@runCatching null
            LiveCacheKey(
                schema = schema,
                cacheKey = cacheKey,
                driverBuildId = driverBuildId,
                engineBuildId = engineBuildId,
            )
        }.getOrNull()
    }

    // --- Native JNI declarations (REQ-02, REQ-04, REQ-05, REQ-07..REQ-12, REQ-14, Section 11.1) ---
    private external fun nativeSetPrecompilePaused(paused: Boolean)
    private external fun nativeSetFrameRateVote(enabled: Boolean, targetFps: Int)
    private external fun nativeRegisterRumbleCallback(listener: RumbleListener?)
    private external fun nativeSubmitGyroSample(
        gx: Float,
        gy: Float,
        gz: Float,
        ax: Float,
        ay: Float,
        az: Float,
        timestampNs: Long
    )
    private external fun nativeRegisterLedCallback(listener: LedListener?)
    private external fun nativeSubmitVirtualPadState(
        buttonsMask: Int,
        lx: Float,
        ly: Float,
        rx: Float,
        ry: Float,
        lt: Float,
        rt: Float
    )
    private external fun nativeSetEmulationPaused(paused: Boolean)
    private external fun nativeApplyScreenPreset(scalePct: Int, nativeHud: Int, aspectMode: Int)
    private external fun nativeRequestSaveFlushAndSuspend()
    private external fun nativeSetUpscalerMode(mode: Int)
    private external fun nativeRunHeadlessShaderPrecompile(requestJsonPath: String): Int
    private external fun nativeQueryCacheKey(envPath: String): String?
}
