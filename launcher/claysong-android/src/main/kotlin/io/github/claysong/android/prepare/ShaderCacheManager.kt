// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import android.content.Context
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.GeneratedEngineConfigSpec
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.io.FileOutputStream
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.zip.GZIPInputStream
import java.util.zip.ZipFile

/**
 * Manages pre-compiled Vulkan pipeline and Mesa shader caches using engine-truth readiness (A4)
 * and per-artifact invalidation (A5).
 *
 * Readiness is determined solely by `<cache_dir>/prepare_status.json`,
 * `EngineApiBridge.queryCacheKey(envFile)`, `<cache_dir>/programs-<cache_key>.bin`, and
 * `<internalFilesDir>/mesa_cache` (Section 11.7). No Kotlin fingerprint or stamp is computed.
 */
object ShaderCacheManager {

    const val CACHE_DIRNAME = "cache"
    const val DATA_SUBDIRNAME = "data"
    const val MESA_CACHE_DIRNAME = "mesa_cache"
    const val PREPARE_STATUS_FILENAME = "prepare_status.json"
    const val PREPARE_PAUSE_FLAG_FILENAME = "prepare.pause"
    const val PREPARE_CANCEL_FLAG_FILENAME = "prepare.cancel"
    const val PREPARE_STATUS_SCHEMA = 1
    const val PIPELINE_CACHE_FILENAME = "claysong_vk_pipelines.bin"
    const val LEGACY_PIPELINE_CACHE_FILENAME = "claysong_pipelines.bin"
    const val CLAYSONG_PIPELINES_FILENAME = "longshot_pipelines.bin"
    const val PIPELINE_STATES_FILENAME = "claysong_pipeline_states.bin"
    const val PROGRAMS_CACHE_FILENAME = "claysong_programs.bin"
    const val PROGRAMS_INDEX_FILENAME = "claysong_programs.idx"
    const val MESA_SHADER_CACHE_DB_FILENAME = "mesa_shader_cache_db"
    const val PREPARED_MARKER_FILENAME = "claysong_prepared.bin"
    const val SHADER_SEED_FILENAME = "claysong_shaders.bin"
    const val LEGACY_SHADER_SEED_FILENAME = "longshot_shaders.bin"
    const val ROMFS_INDEX_FILENAME = "longshot_romfs.idx"
    const val GAME_IMAGE_FILENAME = "image.bin"
    const val SHIPPED_PIPELINE_STATES_FILENAME = "claysong_pipeline_states_shipped.bin"
    const val SHIPPED_PIPELINE_STATES_ASSET = "claysong_pipeline_states_shipped.bin.gzip"
    private const val STATE_LIST_HEADER_BYTES = 12L
    private const val STATE_RECORD_BYTES = 552L

    /** Why the last [ensureShippedPipelineStatesCopied] did not install the list (null: installed or not wanted). */
    @Volatile
    var shippedPipelineStatesError: String? = null
        private set
    const val DEFAULT_BUNDLED_DRIVER = GeneratedEngineConfigSpec.PINNED_DRIVER_FILENAME
    const val PINNED_DRIVER_SHA256 = GeneratedEngineConfigSpec.PINNED_DRIVER_SHA256
    const val MESA_SHADER_CACHE_MAX_SIZE = "4G"
    val SPEC_MESA_SHADER_CACHE_MAX_SIZE: String =
        GeneratedEngineConfigSpec.MESA_ENV["MESA_SHADER_CACHE_MAX_SIZE"] ?: MESA_SHADER_CACHE_MAX_SIZE
    const val LEGACY_SHADER_CACHE_ENV_KEY = "LONGSHOT_SHADER_CACHE"

    /**
     * Single source of truth for the Spotless FP32 SPIR-V translator profile.
     */
    val SPOTLESS_FP32_ENV: Map<String, String> = linkedMapOf(
        "RX_VK_PRECOMPILE" to "1",
        "RX_VK_FAST_MATH" to "0",
        "RX_VK_NO_PROGRAM_CACHE" to "0",
        "RX_VK_FP16_FRAG" to "0",
        "RX_VK_FP16_COMPUTE" to "0",
        "RX_VK_W106_CS_FP16_EXPAND" to "0",
        "RX_VK_W106_CS_SAM_FP16" to "0",
        "RX_VK_W107_FMA_LOOP_FP16" to "0",
        "RX_VK_W107_SFU_BOUNDED_FWD_FP16" to "0",
        "RX_VK_W107_FRAG_EXPLICIT_SAM_FP16" to "0",
        "RX_VK_W108_FRAG_SAM_FP16_EXPAND" to "0",
        "RX_VK_W108_FRAG_FP16_EPILOGUE" to "0",
        "RX_VK_W112_MESH_CLIP_CULL" to "0",
        "RX_VK_W153_RT_UBWC_FIX" to "0",
        "RX_VK_W154_SGSR_16X8" to "1",
        "RX_VK_PART_W_DISP" to "32",
        "RX_VK_PART_W_MESH" to "4",
        "RX_VK_PHONE_TEX_MIP_SKIP" to "1",
        "RX_VK_PHONE_TEX_MIP_MIN_DIM" to "256",
        "NIR_MAX_UNROLL_INSTRS" to "8192",
        "RX_VK_ANDROID_PRECOMPILE_MAX_CS_WORDS" to "120000",
        "TU_CACHE_IGNORE_DISABLE_OPT" to "0",
        "MESA_SHADER_CACHE_MAX_SIZE" to "4G",
        "MESA_SHADER_CACHE_DISABLE" to "false",
        "MESA_DISK_CACHE_SINGLE_FILE" to "0",
        "MESA_DISK_CACHE_MULTI_FILE" to "1",
        "IR3_PVTMEM_PER_WAVE_GFX" to "1",
        "IR3_PREAMBLE_LOAD_GLOBAL" to "1",
        "IR3_POSTSCHED_MIN_NOP" to "1",
    )

    private val LEGACY_CACHE_MIGRATION_PAIRS: List<Pair<String, String>> = listOf(
        // NOTE: Do NOT rename longshot_pipelines.bin -> claysong_pipelines.bin!
        // libclaysong_vk.so still reads "longshot_pipelines.bin" for recorded graphics pipeline notes.
        "longshot_programs.bin" to PROGRAMS_CACHE_FILENAME,
        "longshot_vk_pipelines.bin" to PIPELINE_CACHE_FILENAME,
        "longshot_prepared.bin" to PREPARED_MARKER_FILENAME,
        "longshot_shaders.bin" to SHADER_SEED_FILENAME,
        "longshot_pipeline_states_shipped.bin" to SHIPPED_PIPELINE_STATES_FILENAME,
        "longshot_pipeline_states.bin" to PIPELINE_STATES_FILENAME,
    )
    private val LEGACY_CACHE_MIGRATION_MAP: Map<String, String> = LEGACY_CACHE_MIGRATION_PAIRS.toMap()

    enum class ShaderCacheState {
        READY,
        INCOMPLETE,
        MISSING,
        DRIVER_MISMATCH,
    }

    /**
     * Structured snapshot parsed from `<cache_dir>/prepare_status.json` (Section 11.3).
     */
    data class PrepareStatusSnapshot(
        val schema: Int,
        val phase: String,
        val done: Int,
        val total: Int,
        val cacheKey: String,
        val driverBuildId: String,
        val programsCount: Int,
        val pipelineStatesCount: Int,
        val gfxBuilt: Int,
        val csBuilt: Int,
        val failedCount: Int,
        val rc: Int,
        val error: String?,
        val updatedMs: Long,
        val stepIdx: Int = 0,
        val stepTotal: Int = 0,
        val unit: String = "",
        /** The step's stable id (PrepareSteps.IDS); blank from an engine before the steps. */
        val stepId: String = "",
        /** Steps the engine's memory floor ended with work left (0 from an engine before the count): not ready, Continue finishes them. */
        val cutShort: Int = 0,
        /** The step id of the first of them. */
        val cutShortStep: String = "",
    )

    /**
     * Result of the single engine-truth pre-play readiness gate (Section 11.7).
     */
    data class PrePlayCacheCheck(
        val ready: Boolean,
        val reason: String,
        val driverChanged: Boolean = false,
        val keyChanged: Boolean = false,
        val missingShaderSeed: Boolean = false,
        val liveCacheKey: EngineApiBridge.LiveCacheKey? = null,
        val statusSnapshot: PrepareStatusSnapshot? = null,
    )

    data class ShaderCacheReport(
        val state: ShaderCacheState,
        val totalBytes: Long,
        val compiledCount: Int,
        val driverName: String?,
        val hasPipelineCache: Boolean,
        val hasMesaCache: Boolean,
        val hasPreparedMarker: Boolean = false,
        val hasShaderSeed: Boolean = false,
        val seedBytes: Long = 0L,
        val hasShippedPipelineStates: Boolean = false,
        val prePlayCheck: PrePlayCacheCheck? = null,
    )

    sealed class ImportResult {
        data class Success(
            val report: ShaderCacheReport,
            val extractedFiles: Int,
        ) : ImportResult()

        data class Failed(val reason: String) : ImportResult()
    }

    /**
     * Returns `<cacheDir>/programs-<cacheKey>.bin` (Section 11.2 / 11.7).
     */
    fun programCacheFile(cacheDir: File, cacheKey: String): File =
        File(cacheDir, "programs-$cacheKey.bin")

    /**
     * RAM-aware worker count for the shader prepare. The engine bounds the prepare's memory per step and degrades under a
     * MemAvailable floor (RX_VK_PREPARE_FLOOR_MB) instead of running out, so the count follows the phone's class: 6 on 12 GB
     * phones (Android reports ~10.7-11.5 GiB), 4 from ~7.5 GiB, 2 below. The thermal policy still lowers it when hot.
     */
    fun recommendedPrepareWorkers(totalRamBytes: Long): Int {
        val gib = totalRamBytes / (1024.0 * 1024.0 * 1024.0)
        return when {
            gib >= 10.0 -> 6
            gib >= 7.5 -> 4
            else -> 2
        }
    }

    /**
     * Resolves a stable driver identifier from the custom Turnip driver path setting.
     */
    fun resolveActiveDriver(customTurnipDriverPath: String): String {
        val trimmed = customTurnipDriverPath.trim()
        if (trimmed.isEmpty()) return DEFAULT_BUNDLED_DRIVER
        return File(trimmed).name.ifBlank { trimmed }
    }

    /**
     * Idempotent O(1) migration of pre-rebrand cache filenames to canonical `claysong_*.bin` names.
     * Never overwrites an existing canonical file and never renames `longshot_pipelines.bin`.
     */
    fun migrateLegacyCacheFilenames(dataDir: File, sharedCacheDir: File? = null): Int {
        val dirs = linkedSetOf(
            dataDir,
            File(dataDir, CACHE_DIRNAME),
            File(dataDir, DATA_SUBDIRNAME),
        )
        if (sharedCacheDir != null) {
            dirs += sharedCacheDir
        }
        var migrated = 0
        for (dir in dirs) {
            if (!dir.isDirectory) continue
            for ((oldName, newName) in LEGACY_CACHE_MIGRATION_PAIRS) {
                val oldFile = File(dir, oldName)
                val newFile = File(dir, newName)
                if (oldFile.exists() && !newFile.exists()) {
                    val moved = runCatching {
                        try {
                            Files.move(oldFile.toPath(), newFile.toPath(), StandardCopyOption.ATOMIC_MOVE)
                            true
                        } catch (_: Exception) {
                            try {
                                Files.move(oldFile.toPath(), newFile.toPath())
                                true
                            } catch (_: Exception) {
                                oldFile.renameTo(newFile)
                            }
                        }
                    }.getOrDefault(false)
                    if (moved) {
                        migrated++
                    }
                }
            }
        }
        return migrated
    }

    /**
     * Reads and parses `<cacheDir>/prepare_status.json` per Section 11.3.
     * Returns `null` if the file does not exist or cannot be parsed.
     */
    fun readPrepareStatus(cacheDir: File): PrepareStatusSnapshot? = readPrepareStatusFile(File(cacheDir, PREPARE_STATUS_FILENAME))

    private fun isFinished(status: PrepareStatusSnapshot?, cacheKey: String? = null): Boolean =
        status != null && status.schema == PREPARE_STATUS_SCHEMA && status.phase == "done" && status.rc == 0 &&
            status.failedCount == 0 && status.cutShort == 0 && status.cacheKey.isNotBlank() && (cacheKey == null || status.cacheKey == cacheKey)

    /** The key of the finished prepare in prepare_status.json whose program file is there; null when there is none. */
    fun preparedCacheKey(cacheDir: File): String? = readPrepareStatus(cacheDir)
        ?.takeIf { isFinished(it) && programCacheFile(cacheDir, it.cacheKey).length() > 0L }?.cacheKey

    /**
     * Whether [live]'s key is playable without a prepare: the current prepare_status.json finished it, or its
     * `setup-<key>.json` ([PreparedSetups.recordFinished]) matches the live driver and engine build; its program file present.
     */
    fun isKeyPrepared(cacheDir: File, live: EngineApiBridge.LiveCacheKey): Boolean =
        (isFinished(readPrepareStatus(cacheDir), live.cacheKey) && programCacheFile(cacheDir, live.cacheKey).length() > 0L) ||
            PreparedSetups.finishedRecordFile(cacheDir, live) != null

    /**
     * Whether another preset's cache fits beside [keepKey]'s: the free space, less about one more program file of that
     * size, still leaves the prepare's minimum free space.
     */
    fun roomForAnotherCache(cacheDir: File, keepKey: String, freeBytes: (File) -> Long = { it.usableSpace }): Boolean {
        val free = runCatching { freeBytes(cacheDir) }.getOrDefault(Long.MAX_VALUE)
        return free - programCacheFile(cacheDir, keepKey).length() >= PrepareJobService.MIN_SHADER_PREPARE_FREE_BYTES
    }

    private fun readPrepareStatusFile(file: File): PrepareStatusSnapshot? {
        if (!file.isFile) return null
        return runCatching {
            val json = JSONObject(file.readText(Charsets.UTF_8))
            val errorVal = if (json.isNull("error")) {
                null
            } else {
                json.optString("error", "").takeIf { it.isNotBlank() }
            }
            PrepareStatusSnapshot(
                schema = json.optInt("schema", 0),
                phase = json.optString("phase", "").trim(),
                done = json.optInt("done", 0).coerceAtLeast(0),
                total = json.optInt("total", 0).coerceAtLeast(0),
                cacheKey = json.optString("cache_key", "").trim(),
                driverBuildId = json.optString("driver_build_id", "").trim(),
                programsCount = json.optInt("programs_count", 0).coerceAtLeast(0),
                pipelineStatesCount = json.optInt("pipeline_states_count", 0).coerceAtLeast(0),
                gfxBuilt = json.optInt("gfx_built", 0).coerceAtLeast(0),
                csBuilt = json.optInt("cs_built", 0).coerceAtLeast(0),
                failedCount = json.optInt("failed_count", 0).coerceAtLeast(0),
                rc = if (json.has("rc")) json.optInt("rc", -1) else -1,
                error = errorVal,
                updatedMs = json.optLong("updated_ms", 0L).coerceAtLeast(0L),
                stepIdx = json.optInt("step_idx", 0).coerceAtLeast(0),
                stepTotal = json.optInt("step_total", 0).coerceAtLeast(0),
                unit = json.optString("unit", "").trim(),
                stepId = json.optString("step_id", "").trim(),
                cutShort = json.optInt("cut_short", 0).coerceAtLeast(0),
                cutShortStep = json.optString("cut_short_step", "").trim(),
            )
        }.onFailure { android.util.Log.e("Claysong", "unreadable $PREPARE_STATUS_FILENAME: $it", it) }.getOrNull()
    }

    /**
     * Single engine-truth pre-play readiness gate (Section 11.7 / R1 / R2 / R4).
     *
     * Returns `ready = true` IF AND ONLY IF:
     * 1. `<cache_dir>/prepare_status.json` parses cleanly (`schema == 1`), `phase == "done"`,
     *    `rc == 0`, `failed_count == 0`, `cut_short == 0`, `gfx_built > 0`, `cs_built > 0`.
     * 2. `live = EngineApiBridge.queryCacheKey(envFile.absolutePath)` succeeds and
     *    `prepare_status.cache_key == live.cacheKey` and
     *    `prepare_status.driver_build_id == live.driverBuildId`.
     * 3. `<cache_dir>/programs-<live.cacheKey>.bin` exists and is non-empty (`> 0L`).
     * 4. `<internalFilesDir>/mesa_cache` exists and is non-empty.
     */
    fun checkPrePlayReady(
        dataDir: File,
        internalFilesDir: File,
        envFile: File = File(dataDir, EngineConfigWriter.ENV_FILENAME),
        cacheDir: File = File(dataDir, CACHE_DIRNAME),
    ): PrePlayCacheCheck = checkPrePlayReadyInner(dataDir, internalFilesDir, envFile, cacheDir).also {
        // (one line per check: why Home says Play or Needs a one-time setup, for support and tests)
        runCatching { android.util.Log.i("Claysong", "pre-play check: ready=${it.ready} reason=${it.reason} key=${it.liveCacheKey?.cacheKey}") }
    }

    private fun checkPrePlayReadyInner(
        dataDir: File,
        internalFilesDir: File,
        envFile: File = File(dataDir, EngineConfigWriter.ENV_FILENAME),
        cacheDir: File = File(dataDir, CACHE_DIRNAME),
    ): PrePlayCacheCheck {
        migrateLegacyCacheFilenames(dataDir, cacheDir)
        runCatching { PackImporter.ensureExecutableGameLibStaged(dataDir, internalFilesDir) }

        val statusFile = File(cacheDir, PREPARE_STATUS_FILENAME)
        val live = EngineApiBridge.queryCacheKey(envFile.absolutePath, internalFilesDir)
        // (a prepare needs the seed unless its translation is recorded for this key: the engine lets the seed go then)
        val missingSeed = !hasShaderSeed(dataDir) && !(live != null && translationRecordedFor(dataDir, live.cacheKey))
        // (prepare_status.json is the last prepare's; another preset's finished prepare is read from its setup-<key>.json
        // when that matches the live driver and engine build and its program file is there: switching back needs no prepare)
        val status = readPrepareStatus(cacheDir).let { current ->
            if (live == null || current?.cacheKey == live.cacheKey) current
            else PreparedSetups.finishedRecordFile(cacheDir, live)?.let { readPrepareStatusFile(it) } ?: current
        }

        if (live == null) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Engine cache key unavailable",
                missingShaderSeed = missingSeed,
                liveCacheKey = null,
                statusSnapshot = status,
            )
        }

        if (status == null) {
            val reason = if (statusFile.isFile) {
                "Prepare status corrupted"
            } else {
                "Shader preparation required"
            }
            return PrePlayCacheCheck(
                ready = false,
                reason = reason,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = null,
            )
        }

        val driverChanged = status.driverBuildId != live.driverBuildId
        val keyChanged = status.cacheKey != live.cacheKey

        if (status.schema != PREPARE_STATUS_SCHEMA) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Unsupported prepare status schema (${status.schema})",
                driverChanged = driverChanged,
                keyChanged = keyChanged,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (driverChanged) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Vulkan driver changed",
                driverChanged = true,
                keyChanged = keyChanged,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (keyChanged) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Build or shader settings changed",
                driverChanged = false,
                keyChanged = true,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (status.phase != "done") {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Shader preparation incomplete (phase=${status.phase})",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (status.rc != 0) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Shader preparation incomplete (rc=${status.rc})",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (status.failedCount != 0) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Shader preparation had ${status.failedCount} failed pipeline(s)",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (status.cutShort > 0) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Shader preparation cut short by low memory (${status.cutShort} step(s), first: ${status.cutShortStep})",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (status.programsCount <= 0 || status.gfxBuilt <= 0 || status.csBuilt <= 0) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Prepared ${status.programsCount} programs, ${status.gfxBuilt} graphics / ${status.csBuilt} compute pipelines (rc=${status.rc})",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        val programsFile = programCacheFile(cacheDir, live.cacheKey)
        if (!programsFile.isFile || programsFile.length() <= 0L) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Prepared shader program cache missing (${programsFile.name})",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        if (!hasNonEmptyMesaCache(internalFilesDir)) {
            return PrePlayCacheCheck(
                ready = false,
                reason = "Mesa shader cache missing",
                driverChanged = false,
                keyChanged = false,
                missingShaderSeed = missingSeed,
                liveCacheKey = live,
                statusSnapshot = status,
            )
        }

        return PrePlayCacheCheck(
            ready = true,
            reason = "Shader cache verified",
            driverChanged = false,
            keyChanged = false,
            missingShaderSeed = false,
            liveCacheKey = live,
            statusSnapshot = status,
        )
    }

    /**
     * Delegates directly to [checkPrePlayReady] (R1: ONE readiness function, zero shortcuts).
     */
    fun inspect(
        dataDir: File,
        internalFilesDir: File,
        envFile: File = File(dataDir, EngineConfigWriter.ENV_FILENAME),
        precomputed: PrePlayCacheCheck? = null,
    ): ShaderCacheReport {
        val cacheDir = File(dataDir, CACHE_DIRNAME)
        val mesaDir = File(internalFilesDir, MESA_CACHE_DIRNAME)
        val check = precomputed ?: checkPrePlayReady(
            dataDir = dataDir,
            internalFilesDir = internalFilesDir,
            envFile = envFile,
            cacheDir = cacheDir,
        )

        val hasPipelineCache = hasPipelineNotesFile(cacheDir) ||
            File(cacheDir, PIPELINE_CACHE_FILENAME).let { it.isFile && it.length() > 0L }
        val hasMesaCache = hasNonEmptyMesaCache(internalFilesDir)
        val hasProgramsCache = hasAnyProgramCacheFile(cacheDir)
        val hasPreparedMarker = findPreparedMarkerFile(dataDir) != null
        val seedFile = findShaderSeedFile(dataDir)
        val hasShaderSeed = seedFile != null && seedFile.length() > 0L
        val seedBytes = seedFile?.length() ?: 0L
        val shippedStatesFile = findShippedPipelineStatesFile(dataDir)
        val hasShippedPipelineStates = shippedStatesFile != null && shippedStatesFile.length() > 0L
        val totalBytes = directorySizeBytes(cacheDir) + directorySizeBytes(mesaDir)
        val status = check.statusSnapshot
        val compiledCount = if (status != null) (status.gfxBuilt + status.csBuilt) else 0

        val state = when {
            check.ready -> ShaderCacheState.READY
            check.driverChanged -> ShaderCacheState.DRIVER_MISMATCH
            status != null || hasPipelineCache || hasProgramsCache || hasMesaCache -> ShaderCacheState.INCOMPLETE
            else -> ShaderCacheState.MISSING
        }

        return ShaderCacheReport(
            state = state,
            totalBytes = totalBytes,
            compiledCount = compiledCount,
            driverName = check.liveCacheKey?.driverBuildId ?: status?.driverBuildId?.takeIf { it.isNotBlank() },
            hasPipelineCache = hasPipelineCache,
            hasMesaCache = hasMesaCache,
            hasPreparedMarker = hasPreparedMarker,
            hasShaderSeed = hasShaderSeed,
            seedBytes = seedBytes,
            hasShippedPipelineStates = hasShippedPipelineStates,
            prePlayCheck = check,
        )
    }

    /**
     * Returns `true` if a non-empty pipeline notes file (`claysong_pipelines.bin` OR
     * `longshot_pipelines.bin`) is present in [cacheDir].
     */
    fun hasPipelineNotesFile(cacheDir: File): Boolean {
        val claysongNotes = File(cacheDir, LEGACY_PIPELINE_CACHE_FILENAME)
        val longshotNotes = File(cacheDir, CLAYSONG_PIPELINES_FILENAME)
        return (claysongNotes.isFile && claysongNotes.length() > 0L) ||
            (longshotNotes.isFile && longshotNotes.length() > 0L)
    }

    private val TRANSIENT_PREPARE_MARKERS: List<String> = listOf(
        PREPARED_MARKER_FILENAME,
        "longshot_prepared.bin",
        "shader_precompile_meta.json",
        "shader_precompile_meta.json.tmp",
        "precompile_status.json",
        "precompile_status.json.tmp",
        PREPARE_PAUSE_FLAG_FILENAME,
        "$PREPARE_PAUSE_FLAG_FILENAME.tmp",
        PREPARE_CANCEL_FLAG_FILENAME,
        "$PREPARE_CANCEL_FLAG_FILENAME.tmp",
    )

    /**
     * A5 Per-artifact invalidation before running headless prepare:
     * - Wipes `mesa_cache` ONLY when [driverChanged] is `true`.
     * - Never deletes `programs-<key>.bin` before prepare (old keys are pruned via
     *   [pruneOldProgramCaches] only after a successful `rc == 0` prepare).
     * - Never deletes `claysong_pipeline_states.bin`, `longshot_pipelines.bin`, or `claysong_pipelines.bin`.
     * - Cleans transient flags and legacy markers.
     */
    fun cleanStalePrepareArtifacts(
        dataDir: File,
        internalFilesDir: File,
        driverChanged: Boolean,
        cacheDir: File = File(dataDir, CACHE_DIRNAME),
        // (no seed and the translation recorded for the live key, translationRecordedFor: the engine's record is all that
        // says so, and without it the engine would look for the seed it let go. Kept: the prepare makes the driver's part)
        keepTranslationRecord: Boolean = false,
    ) {
        if (driverChanged) {
            val mesaDir = File(internalFilesDir, MESA_CACHE_DIRNAME)
            if (mesaDir.exists()) {
                mesaDir.listFiles()?.forEach { child ->
                    runCatching { child.deleteRecursively() }
                }
            }
            runCatching { mesaDir.mkdirs() }
        }

        val markerDirs = linkedSetOf(
            cacheDir,
            dataDir,
            File(dataDir, DATA_SUBDIRNAME),
        )
        for (dir in markerDirs) {
            if (!dir.isDirectory) continue
            for (name in TRANSIENT_PREPARE_MARKERS) {
                if (keepTranslationRecord && (name == PREPARED_MARKER_FILENAME || name == "longshot_prepared.bin")) continue
                val target = File(dir, name)
                if (target.exists()) {
                    runCatching { target.delete() }
                }
            }
            dir.listFiles()?.forEach { file ->
                if (file.isFile && (file.name.endsWith(".built") || file.name.endsWith(".lock"))) {
                    runCatching { file.delete() }
                }
            }
        }
    }

    /**
     * A5 Post-success cleanup: prunes stale `programs-<old_key>.bin` (and `.idx`) files
     * ONLY after a successful (`rc == 0`) prepare for [keepKey].
     *
     * Keeps the other keys' caches that finished a prepare (Ready in [PreparedSetups]: the presets the player prepared;
     * Potato and Sweet Spot share one key, Original has its own) while the free space stays at the prepare's minimum or
     * above; under it they go least recently used first. Stale (another driver or engine build) and unfinished ones go.
     * Returns the number of keys removed.
     * Never deletes `programs-<keepKey>.bin`, `claysong_pipeline_states.bin`,
     * `longshot_pipelines.bin`, or `claysong_pipelines.bin`.
     */
    fun pruneOldProgramCaches(
        cacheDir: File,
        keepKey: String,
        live: EngineApiBridge.LiveCacheKey? = null,
        freeBytes: (File) -> Long = { it.usableSpace },
    ): Int {
        if (keepKey.isBlank() || !cacheDir.isDirectory) return 0
        PreparedSetups.recordFinished(cacheDir)
        val others = PreparedSetups.scan(cacheDir, live).filter { it.key != keepKey }
        var pruned = 0
        for (s in others.filter { it.state != PreparedSetups.State.READY }) {
            PreparedSetups.delete(cacheDir, s.key)
            pruned++
        }
        for (s in others.filter { it.state == PreparedSetups.State.READY }.sortedBy { it.lastUsedMs }) {
            if (runCatching { freeBytes(cacheDir) }.getOrDefault(Long.MAX_VALUE) >= PrepareJobService.MIN_SHADER_PREPARE_FREE_BYTES) break
            PreparedSetups.delete(cacheDir, s.key)
            pruned++
        }
        return pruned
    }

    /**
     * Zip-slip-safe import of a shader cache archive containing `cache/` and/or `mesa_cache/`.
     * Readiness is evaluated strictly via [inspect] after extraction.
     */
    fun importFromZip(
        zipFile: File,
        dataDir: File,
        internalFilesDir: File,
        envFile: File = File(dataDir, EngineConfigWriter.ENV_FILENAME),
    ): ImportResult {
        if (!zipFile.isFile) {
            return ImportResult.Failed("Shader cache archive does not exist: ${zipFile.name}")
        }

        val stageDir = File(dataDir, "shader_import.work").apply {
            if (exists()) deleteRecursively()
            mkdirs()
        }
        val stageCacheDir = File(stageDir, CACHE_DIRNAME).apply { mkdirs() }
        val stageMesaDir = File(stageDir, MESA_CACHE_DIRNAME).apply { mkdirs() }
        val canonicalStageRoot = stageDir.canonicalPath
        var extractedFiles = 0

        try {
            ZipFile(zipFile).use { zip ->
                val entries = zip.entries()
                while (entries.hasMoreElements()) {
                    val entry = entries.nextElement()
                    val normalized = entry.name.replace('\\', '/')
                    if (normalized.isBlank() || normalized.startsWith("/") || normalized.contains("..")) {
                        stageDir.deleteRecursively()
                        return ImportResult.Failed("Rejected unsafe path in shader archive: $normalized")
                    }

                    val remapped = remapLegacyZipEntry(normalized)
                    val target: File = when {
                        remapped == "$CACHE_DIRNAME/" || remapped.startsWith("$CACHE_DIRNAME/") ->
                            File(stageDir, remapped)
                        remapped == "$MESA_CACHE_DIRNAME/" || remapped.startsWith("$MESA_CACHE_DIRNAME/") ->
                            File(stageDir, remapped)
                        remapped.startsWith("programs-") && (remapped.endsWith(".bin") || remapped.endsWith(".idx")) ->
                            File(stageCacheDir, remapped)
                        remapped == PIPELINE_CACHE_FILENAME ||
                            remapped == LEGACY_PIPELINE_CACHE_FILENAME ||
                            remapped == CLAYSONG_PIPELINES_FILENAME ||
                            remapped == PROGRAMS_CACHE_FILENAME ||
                            remapped == PROGRAMS_INDEX_FILENAME ||
                            remapped == PREPARED_MARKER_FILENAME ||
                            remapped == SHADER_SEED_FILENAME ||
                            remapped == SHIPPED_PIPELINE_STATES_FILENAME ||
                            remapped == PIPELINE_STATES_FILENAME ||
                            remapped == PREPARE_STATUS_FILENAME ->
                            File(stageCacheDir, remapped)
                        else -> continue
                    }

                    val canonicalTarget = target.canonicalPath
                    if (!canonicalTarget.startsWith(canonicalStageRoot + File.separator) &&
                        canonicalTarget != canonicalStageRoot
                    ) {
                        stageDir.deleteRecursively()
                        return ImportResult.Failed("Rejected unsafe path in shader archive: $normalized")
                    }

                    if (entry.isDirectory) {
                        target.mkdirs()
                    } else {
                        target.parentFile?.mkdirs()
                        zip.getInputStream(entry).use { input ->
                            FileOutputStream(target).use { output -> input.copyTo(output, bufferSize = 65536) }
                        }
                        extractedFiles++
                    }
                }
            }
        } catch (exc: Exception) {
            stageDir.deleteRecursively()
            return ImportResult.Failed("Failed to extract shader archive: ${exc.message ?: exc.javaClass.simpleName}")
        }

        if (extractedFiles == 0) {
            stageDir.deleteRecursively()
            return ImportResult.Failed("Archive does not contain cache/ or mesa_cache/ shader files.")
        }

        return try {
            val destCacheDir = File(dataDir, CACHE_DIRNAME).apply { mkdirs() }
            if (hasAnyRegularFile(stageCacheDir)) {
                stageCacheDir.copyRecursively(destCacheDir, overwrite = true)
            }
            val destMesaDir = File(internalFilesDir, MESA_CACHE_DIRNAME).apply { mkdirs() }
            if (hasAnyRegularFile(stageMesaDir)) {
                stageMesaDir.copyRecursively(destMesaDir, overwrite = true)
            }
            stageDir.deleteRecursively()
            ImportResult.Success(
                report = inspect(dataDir, internalFilesDir, envFile),
                extractedFiles = extractedFiles,
            )
        } catch (exc: Exception) {
            stageDir.deleteRecursively()
            ImportResult.Failed("Failed to install shader cache: ${exc.message ?: exc.javaClass.simpleName}")
        }
    }

    private fun remapLegacyZipEntry(normalized: String): String {
        val lastSlash = normalized.lastIndexOf('/')
        val dirPrefix = if (lastSlash >= 0) normalized.substring(0, lastSlash + 1) else ""
        val baseName = if (lastSlash >= 0) normalized.substring(lastSlash + 1) else normalized
        val canonicalName = LEGACY_CACHE_MIGRATION_MAP[baseName] ?: return normalized
        return dirPrefix + canonicalName
    }

    /**
     * Whether the engine's record (`claysong_prepared.bin`, vk_draw.cpp prepared_write) says every seed program was
     * translated for [cacheKey]: its first word is the translator stamp, the same value as the live cache key
     * (`%016llx`). With it the engine needs no seed: a missing seed reads as the recorded one (prepare_check), so a prepare
     * for this key makes only the driver's part and the pipelines. On Android the engine removes the seed right after it
     * writes this record (seed_release_prepared): a prepare stopped after that resumes without one.
     */
    fun translationRecordedFor(dataDir: File, cacheKey: String): Boolean {
        val record = findPreparedMarkerFile(dataDir) ?: return false
        val head = runCatching { record.inputStream().use { it.readNBytes(8) } }.getOrNull() ?: return false
        if (head.size < 8) return false
        var stamp = 0L
        for (i in 7 downTo 0) stamp = (stamp shl 8) or (head[i].toLong() and 0xFF)
        return String.format(java.util.Locale.ROOT, "%016x", stamp).equals(cacheKey.trim(), ignoreCase = true)
    }

    /**
     * Deletes `claysong_shaders.bin` to reclaim mobile storage ONLY when shader preparation
     * is complete (`prepare_status.json` has `phase == "done"` and `rc == 0`, or prepared marker exists).
     */
    fun reclaimShaderSeedIfPrepared(dataDir: File): Long {
        migrateLegacyCacheFilenames(dataDir)
        val status = readPrepareStatus(File(dataDir, CACHE_DIRNAME))
        val isPrepared = findPreparedMarkerFile(dataDir) != null ||
            (status != null && status.schema == PREPARE_STATUS_SCHEMA && status.phase == "done" && status.rc == 0)
        if (!isPrepared) return 0L

        val candidates = listOf(
            File(dataDir, SHADER_SEED_FILENAME),
            File(File(dataDir, DATA_SUBDIRNAME), SHADER_SEED_FILENAME),
        )
        var reclaimed = 0L
        for (seed in candidates) {
            if (seed.isFile) {
                val len = seed.length()
                if (runCatching { seed.delete() }.getOrDefault(false)) {
                    reclaimed += len
                }
            }
        }
        return reclaimed
    }

    /**
     * Safely clears shader and pipeline caches for troubleshooting or driver changes.
     */
    fun clearCache(dataDir: File, internalFilesDir: File) {
        val targets = listOf(
            File(dataDir, CACHE_DIRNAME),
            File(dataDir, PREPARED_MARKER_FILENAME),
            File(File(dataDir, DATA_SUBDIRNAME), PREPARED_MARKER_FILENAME),
            File(dataDir, "shader_cache"),
            File(dataDir, "pipeline_cache"),
            File(dataDir, "mesa_shader_cache"),
            File(dataDir, "precompile_request.json"),
            File(dataDir, "precompile_status.json"),
            File(internalFilesDir, MESA_CACHE_DIRNAME),
        )
        for (target in targets) {
            runCatching {
                if (target.exists()) target.deleteRecursively()
            }
        }
    }

    private fun hasAnyProgramCacheFile(cacheDir: File): Boolean {
        if (!cacheDir.isDirectory) return false
        return cacheDir.listFiles()?.any { file ->
            file.isFile && file.length() > 0L && (
                (file.name.startsWith("programs-") && file.name.endsWith(".bin")) ||
                    file.name == PROGRAMS_CACHE_FILENAME
                )
        } == true
    }

    private fun findPreparedMarkerFile(dataDir: File): File? = listOf(
        File(dataDir, PREPARED_MARKER_FILENAME),
        File(File(dataDir, CACHE_DIRNAME), PREPARED_MARKER_FILENAME),
        File(File(dataDir, DATA_SUBDIRNAME), PREPARED_MARKER_FILENAME),
    ).firstOrNull { it.isFile }

    /**
     * Resolves the exact engine game folder: `<dataDir>/data` ONLY when `<dataDir>/data/image.bin`
     * exists; otherwise `<dataDir>`.
     */
    fun resolveGameFolder(dataDir: File): File {
        val nestedDataDir = File(dataDir, DATA_SUBDIRNAME)
        return if (File(nestedDataDir, GAME_IMAGE_FILENAME).isFile) nestedDataDir else dataDir
    }

    /**
     * Returns `true` iff a non-empty shader seed (`claysong_shaders.bin` or legacy
     * `longshot_shaders.bin`) exists in [resolveGameFolder].
     */
    fun hasShaderSeed(dataDir: File): Boolean = findShaderSeedFile(dataDir) != null

    /**
     * Returns the active non-empty shader seed file in [resolveGameFolder] (`claysong_shaders.bin`,
     * falling back to legacy `longshot_shaders.bin`), or `null` if absent/empty.
     * Never accepts `<dataDir>/data/claysong_shaders.bin` when `<dataDir>/data/image.bin` is absent.
     */
    fun findShaderSeedFile(dataDir: File): File? {
        val gameDir = resolveGameFolder(dataDir)
        return listOf(
            File(gameDir, SHADER_SEED_FILENAME),
            File(gameDir, LEGACY_SHADER_SEED_FILENAME),
        ).firstOrNull { it.isFile && it.length() > 0L }
    }

    private fun findShippedPipelineStatesFile(dataDir: File): File? = listOf(
        File(dataDir, SHIPPED_PIPELINE_STATES_FILENAME),
        File(File(dataDir, DATA_SUBDIRNAME), SHIPPED_PIPELINE_STATES_FILENAME),
    ).firstOrNull { it.isFile }

    /**
     * Unpacks the optional bundled gzip [SHIPPED_PIPELINE_STATES_ASSET] into [resolveGameFolder] as
     * [SHIPPED_PIPELINE_STATES_FILENAME] (the raw HKSTATE2 list the engine reads) when [enabled] is `true`
     * (`BuildConfig.INCLUDE_SHIPPED_PIPELINE_STATES`, default `false`). Checks the header, whole 552-byte records
     * and the exact size the build recorded ([expectedBytes]), writes a temp file and renames it atomically.
     * A target already of [expectedBytes] is kept. On failure returns `false` with [shippedPipelineStatesError] set.
     */
    fun ensureShippedPipelineStatesCopied(
        context: Context,
        dataDir: File,
        enabled: Boolean = BuildConfig.INCLUDE_SHIPPED_PIPELINE_STATES,
        expectedBytes: Long = BuildConfig.SHIPPED_PIPELINE_STATES_BYTES,
        assetOpener: ((String) -> InputStream)? = null,
    ): Boolean {
        shippedPipelineStatesError = null
        if (!enabled) return false
        val gameDir = resolveGameFolder(dataDir).apply { mkdirs() }
        val target = File(gameDir, SHIPPED_PIPELINE_STATES_FILENAME)
        if (target.isFile && target.length() == expectedBytes) return true
        val tmp = File(gameDir, "$SHIPPED_PIPELINE_STATES_FILENAME.tmp")
        fun fail(why: String): Boolean {
            runCatching { tmp.delete() }
            shippedPipelineStatesError = "Shipped pipeline list not installed: $why"
            android.util.Log.e("Claysong", shippedPipelineStatesError!!)
            return false
        }
        if (expectedBytes <= STATE_LIST_HEADER_BYTES || (expectedBytes - STATE_LIST_HEADER_BYTES) % STATE_RECORD_BYTES != 0L) {
            return fail("the build recorded no valid list size ($expectedBytes bytes)")
        }
        val stream = try {
            assetOpener?.invoke(SHIPPED_PIPELINE_STATES_ASSET) ?: context.assets.open(SHIPPED_PIPELINE_STATES_ASSET)
        } catch (_: FileNotFoundException) {
            return fail("$SHIPPED_PIPELINE_STATES_ASSET is not in this APK")
        } catch (e: Exception) {
            return fail("cannot open $SHIPPED_PIPELINE_STATES_ASSET ($e)")
        }
        try {
            var written = 0L
            val head = ByteArray(STATE_LIST_HEADER_BYTES.toInt())
            GZIPInputStream(stream, 65536).use { input ->
                FileOutputStream(tmp).use { output ->
                    val buf = ByteArray(65536)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        if (written < head.size) {
                            System.arraycopy(buf, 0, head, written.toInt(), minOf(n.toLong(), head.size - written).toInt())
                        }
                        written += n
                        // (stop at once past the expected size: a damaged or wrong asset never fills the disk)
                        if (written > expectedBytes) return fail("unpacks to more than the expected $expectedBytes bytes")
                        output.write(buf, 0, n)
                    }
                    output.fd.sync()
                }
            }
            val recSize = java.nio.ByteBuffer.wrap(head, 8, 4).order(java.nio.ByteOrder.LITTLE_ENDIAN).int.toLong()
            if (String(head, 0, 8, Charsets.US_ASCII) != "HKSTATE2" || recSize != STATE_RECORD_BYTES) {
                return fail("not an HKSTATE2 list of 552-byte records")
            }
            if (written != expectedBytes) return fail("unpacked $written bytes, expected $expectedBytes")
            try {
                Files.move(tmp.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
            } catch (_: Exception) {
                if (!tmp.renameTo(target)) return fail("cannot rename ${tmp.name} to ${target.name}")
            }
            val records = (expectedBytes - STATE_LIST_HEADER_BYTES) / STATE_RECORD_BYTES
            android.util.Log.i("Claysong", "shipped pipeline list installed: $records records, $expectedBytes bytes")
            return true
        } catch (e: Exception) {
            return fail("unpacking $SHIPPED_PIPELINE_STATES_ASSET failed ($e)")
        }
    }

    /**
     * Returns `true` iff `<internalFilesDir>/mesa_cache` exists and contains at least one
     * non-empty file.
     */
    fun hasNonEmptyMesaCache(internalFilesDir: File): Boolean {
        val mesaDir = File(internalFilesDir, MESA_CACHE_DIRNAME)
        val mesaDb = File(mesaDir, MESA_SHADER_CACHE_DB_FILENAME)
        return isNonEmptyFileOrDir(mesaDb) || hasAnyRegularFile(mesaDir)
    }

    private fun isNonEmptyFileOrDir(file: File): Boolean {
        if (!file.exists()) return false
        if (file.isFile) return file.length() > 0L
        if (file.isDirectory) return hasAnyRegularFile(file)
        return false
    }

    private fun hasAnyRegularFile(dir: File): Boolean {
        if (!dir.isDirectory) return false
        return dir.walkTopDown().any { it.isFile && it.length() > 0L }
    }

    private fun directorySizeBytes(dir: File): Long {
        if (!dir.exists()) return 0L
        return dir.walkTopDown().filter { it.isFile }.sumOf { it.length() }
    }
}
