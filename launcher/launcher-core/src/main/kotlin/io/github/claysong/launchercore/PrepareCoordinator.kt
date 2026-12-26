// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

import java.io.File

/**
 * Coordinates the multi-stage pack preparation and first-boot shader pipeline
 * precompile flow. Supports on-device preparation, PC-prepared pack import,
 * thermal/charging guards, ETA calculation, and pack_meta.json ABI validation.
 */
class PrepareCoordinator(
    private val expectedPackFormatVersion: Int = CURRENT_PACK_FORMAT_VERSION,
    private val expectedEngineAbiVersion: String = CURRENT_ENGINE_ABI_VERSION,
    private val thermalPauseThreshold: Float = 0.85f,
    private val thermalResumeThreshold: Float = 0.65f,
    private val requireChargingForPrecompile: Boolean = false
) {

    companion object {
        const val CURRENT_PACK_FORMAT_VERSION: Int = 1
        const val CURRENT_ENGINE_ABI_VERSION: String = "0.1.0"
        const val PACK_META_FILENAME: String = "pack_meta.json"
        const val PRECOMPILE_STATUS_FILENAME: String = "precompile_status.json"
        const val PRECOMPILE_PAUSE_FLAG: String = "precompile_pause"
    }

    enum class State {
        IDLE,
        VERIFYING,
        EXTRACTING,
        BUILDING,
        PRECOMPILING,
        PAUSED_THERMAL,
        PAUSED_USER,
        COMPLETE,
        FAILED
    }

    enum class PrepMode {
        ON_DEVICE,
        PREPARE_ON_PC,
        IMPORT_PACK
    }

    data class PackMeta(
        val packFormatVersion: Int,
        val engineAbiVersion: String,
        val titleId: String,
        val updateVersion: Int,
        val driverId: String
    )

    data class PackCompatibility(
        val compatible: Boolean,
        val needsRebuild: Boolean,
        val reason: String,
        val meta: PackMeta?
    )

    data class PrecompileStatus(
        val state: String,
        val done: Int,
        val total: Int,
        val elapsedMs: Long,
        val memAvailMb: Int
    ) {
        val progressFraction: Float
            get() = if (total <= 0) 0f else (done.toFloat() / total.toFloat()).coerceIn(0f, 1f)
    }

    data class Snapshot(
        val state: State,
        val mode: PrepMode,
        val progressFraction: Float,
        val etaSeconds: Long?,
        val statusMessage: String,
        val errorMessage: String? = null,
        val thermalHeadroom: Float = 0f,
        val isCharging: Boolean = false
    )

    private var currentState: State = State.IDLE
    private var previousActiveState: State = State.BUILDING
    private var currentMode: PrepMode = PrepMode.ON_DEVICE
    private var progress: Float = 0f
    private var elapsedMs: Long = 0L
    private var statusMessage: String = "Ready to prepare your game pack."
    private var errorMessage: String? = null
    private var lastThermalHeadroom: Float = 0f
    private var lastCharging: Boolean = false

    fun snapshot(): Snapshot = Snapshot(
        state = currentState,
        mode = currentMode,
        progressFraction = progress,
        etaSeconds = estimateEtaSeconds(progress, elapsedMs),
        statusMessage = statusMessage,
        errorMessage = errorMessage,
        thermalHeadroom = lastThermalHeadroom,
        isCharging = lastCharging
    )

    fun start(mode: PrepMode): Snapshot {
        currentMode = mode
        progress = 0f
        elapsedMs = 0L
        errorMessage = null
        currentState = when (mode) {
            PrepMode.ON_DEVICE -> State.VERIFYING
            PrepMode.IMPORT_PACK -> State.VERIFYING
            PrepMode.PREPARE_ON_PC -> State.IDLE
        }
        statusMessage = when (mode) {
            PrepMode.ON_DEVICE -> "Verifying your dump..."
            PrepMode.IMPORT_PACK -> "Verifying imported pack metadata..."
            PrepMode.PREPARE_ON_PC -> "Follow the PC guide to build image.bin, then import it here."
        }
        return snapshot()
    }

    fun transitionTo(next: State, progressFraction: Float = progress, elapsedMillis: Long = elapsedMs, message: String? = null): Snapshot {
        if (next in setOf(State.VERIFYING, State.EXTRACTING, State.BUILDING, State.PRECOMPILING)) {
            previousActiveState = next
        }
        currentState = next
        progress = progressFraction.coerceIn(0f, 1f)
        elapsedMs = elapsedMillis.coerceAtLeast(0L)
        if (message != null) {
            statusMessage = message
        }
        if (next == State.COMPLETE) {
            progress = 1f
            errorMessage = null
        }
        return snapshot()
    }

    fun fail(reason: String): Snapshot {
        currentState = State.FAILED
        errorMessage = reason
        statusMessage = "Preparation failed."
        return snapshot()
    }

    fun pauseByUser(): Snapshot {
        if (isActiveWorkState(currentState)) {
            previousActiveState = currentState
            currentState = State.PAUSED_USER
            statusMessage = "Paused by user."
        }
        return snapshot()
    }

    fun resumeFromUserPause(): Snapshot {
        if (currentState == State.PAUSED_USER) {
            currentState = previousActiveState
            statusMessage = "Resuming preparation..."
        }
        return snapshot()
    }

    /**
     * Evaluates thermal headroom and charging policy during active work.
     * Automatically enters PAUSED_THERMAL when device is too warm, and resumes
     * once cooled below [thermalResumeThreshold].
     */
    fun updateDeviceConditions(thermalHeadroom: Float, isCharging: Boolean, dataDir: File? = null): Snapshot {
        lastThermalHeadroom = thermalHeadroom
        lastCharging = isCharging

        val needsThermalPause = thermalHeadroom >= thermalPauseThreshold ||
            (requireChargingForPrecompile && currentState == State.PRECOMPILING && !isCharging)

        if (isActiveWorkState(currentState) && needsThermalPause) {
            previousActiveState = currentState
            currentState = State.PAUSED_THERMAL
            statusMessage = if (thermalHeadroom >= thermalPauseThreshold) {
                "Paused to let the device cool down."
            } else {
                "Paused until charger is connected."
            }
            dataDir?.let { setPrecompilePauseFlag(it, paused = true) }
        } else if (currentState == State.PAUSED_THERMAL) {
            val cooled = thermalHeadroom <= thermalResumeThreshold
            val chargeOk = !requireChargingForPrecompile || isCharging
            if (cooled && chargeOk) {
                currentState = previousActiveState
                statusMessage = "Device cooled. Resuming..."
                dataDir?.let { setPrecompilePauseFlag(it, paused = false) }
            }
        }
        return snapshot()
    }

    fun applyPrecompileStatus(status: PrecompileStatus): Snapshot {
        elapsedMs = status.elapsedMs
        progress = status.progressFraction
        when (status.state.lowercase()) {
            "running" -> {
                currentState = State.PRECOMPILING
                previousActiveState = State.PRECOMPILING
                statusMessage = "Precompiling shaders (${status.done}/${status.total})..."
            }
            "paused_thermal" -> {
                previousActiveState = State.PRECOMPILING
                currentState = State.PAUSED_THERMAL
                statusMessage = "Precompile paused for thermal cooldown (${status.done}/${status.total})."
            }
            "complete" -> {
                currentState = State.COMPLETE
                progress = 1f
                statusMessage = "Pack and shader cache ready."
            }
            "error" -> {
                fail("Shader precompile reported an error.")
            }
        }
        return snapshot()
    }

    fun checkPackCompatibility(dataDir: File): PackCompatibility {
        val packDir = File(dataDir, "pack")
        val metaFile = File(packDir, PACK_META_FILENAME).takeIf { it.isFile }
            ?: File(dataDir, PACK_META_FILENAME)
        val imageFile = File(packDir, "image.bin").takeIf { it.isFile }
            ?: File(dataDir, "image.bin")
        if (!imageFile.exists()) {
            return PackCompatibility(
                compatible = false,
                needsRebuild = true,
                reason = "Prepared pack (image.bin) not found.",
                meta = null
            )
        }
        if (!metaFile.exists()) {
            return PackCompatibility(
                compatible = false,
                needsRebuild = true,
                reason = "Missing pack_meta.json. Rebuild your pack to match this engine version.",
                meta = null
            )
        }
        val meta = parsePackMeta(metaFile.readText(Charsets.UTF_8))
            ?: return PackCompatibility(
                compatible = false,
                needsRebuild = true,
                reason = "Could not parse pack_meta.json. Rebuild your pack.",
                meta = null
            )

        if (meta.packFormatVersion != expectedPackFormatVersion) {
            return PackCompatibility(
                compatible = false,
                needsRebuild = true,
                reason = "Pack format v${meta.packFormatVersion} does not match required v$expectedPackFormatVersion. Rebuild pack.",
                meta = meta
            )
        }
        if (meta.engineAbiVersion != expectedEngineAbiVersion) {
            return PackCompatibility(
                compatible = false,
                needsRebuild = true,
                reason = "Engine ABI updated (${meta.engineAbiVersion} -> $expectedEngineAbiVersion). Rebuild pack.",
                meta = meta
            )
        }
        if (!meta.titleId.equals(DumpVerifier.EXPECTED_TITLE_ID, ignoreCase = true) ||
            meta.updateVersion != DumpVerifier.EXPECTED_UPDATE_VERSION
        ) {
            return PackCompatibility(
                compatible = false,
                needsRebuild = true,
                reason = "Pack title/update (${meta.titleId} v${meta.updateVersion}) does not match expected dump.",
                meta = meta
            )
        }

        return PackCompatibility(
            compatible = true,
            needsRebuild = false,
            reason = "Pack is up to date.",
            meta = meta
        )
    }

    fun setPrecompilePauseFlag(dataDir: File, paused: Boolean) {
        val flag = File(dataDir, PRECOMPILE_PAUSE_FLAG)
        if (paused) {
            flag.parentFile?.mkdirs()
            flag.writeText("1\n", Charsets.UTF_8)
        } else if (flag.exists()) {
            flag.delete()
        }
    }

    private fun isActiveWorkState(state: State): Boolean =
        state in setOf(State.VERIFYING, State.EXTRACTING, State.BUILDING, State.PRECOMPILING)

    fun estimateEtaSeconds(progressFraction: Float, elapsedMillis: Long): Long? {
        if (progressFraction <= 0.01f || progressFraction >= 1.0f || elapsedMillis <= 0L) {
            return null
        }
        val totalEstimatedMs = (elapsedMillis.toDouble() / progressFraction.toDouble()).toLong()
        val remainingMs = (totalEstimatedMs - elapsedMillis).coerceAtLeast(0L)
        return remainingMs / 1000L
    }

    fun parsePackMeta(json: String): PackMeta? {
        val formatVer = extractJsonInt(json, "pack_format_version") ?: return null
        val abiVer = extractJsonString(json, "engine_abi_version") ?: return null
        val titleId = extractJsonString(json, "title_id") ?: return null
        val updateVer = extractJsonInt(json, "update_version") ?: return null
        val driverId = extractJsonString(json, "driver_id") ?: "unknown"
        return PackMeta(formatVer, abiVer, titleId, updateVer, driverId)
    }

    fun parsePrecompileStatus(json: String): PrecompileStatus? {
        val state = extractJsonString(json, "state") ?: return null
        val done = extractJsonInt(json, "done") ?: return null
        val total = extractJsonInt(json, "total") ?: return null
        val elapsed = extractJsonLong(json, "elapsed_ms") ?: 0L
        val memAvail = extractJsonInt(json, "mem_avail_mb") ?: 0
        return PrecompileStatus(state, done, total, elapsed, memAvail)
    }

    private fun extractJsonString(json: String, key: String): String? =
        Regex(""""$key"\s*:\s*"([^"]*)"""").find(json)?.groupValues?.get(1)

    private fun extractJsonInt(json: String, key: String): Int? =
        Regex(""""$key"\s*:\s*(-?\d+)""").find(json)?.groupValues?.get(1)?.toIntOrNull()

    private fun extractJsonLong(json: String, key: String): Long? =
        Regex(""""$key"\s*:\s*(-?\d+)""").find(json)?.groupValues?.get(1)?.toLongOrNull()
}
