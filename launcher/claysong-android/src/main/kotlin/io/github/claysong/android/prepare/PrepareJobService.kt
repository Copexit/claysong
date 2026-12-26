// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.BatteryManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.Process
import android.os.StatFs
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.SafeIoHandler
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.launchercore.PrepareCoordinator
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.text.NumberFormat
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Backend contract for REQ-13 (on-device lift + compile of the player's dump).
 * Production builds invoke the Engine Session's native builder (libclaysong_builder.so);
 * host/Robolectric tests can inject [SamplePrepareBuilder] to exercise the full
 * Prepare pipeline end-to-end without any game dump.
 */
interface PrepareBuilderBackend {
    data class BuildRequest(
        val dumpPath: String,
        val dataDir: File,
        val outPackDir: File,
        val buildCacheDir: File,
        val jobs: Int,
        val warmCache: Boolean,
        val isPaused: () -> Boolean,
        val thermalStatusProvider: () -> Int,
        val onProgress: (phase: PrepareCoordinator.State, percent: Int, message: String) -> Unit,
        val totalRamBytes: Long = 0L,
        val simulateLowStorage: Boolean = false,
        val availableBytesProvider: ((File) -> Long)? = null,
        val progressPollIntervalMs: Long = 1_000L,
        val onSeedProgress: ((NativePrepareBuilderBackend.SeedProgressSnapshot) -> Unit)? = null,
        /** The game build's ([GameBuild]): what it needs to run and where it reports. */
        val context: Context? = null,
        val nativeLibDir: File? = null,
        val internalFilesDir: File? = null,
        val onGameProgress: ((GameBuild.Progress, etaSeconds: Long) -> Unit)? = null,
        /** The game build optimized for this phone ([GameBuild.requestOptimize]); a failure falls back to the normal one. */
        val optimizeForPhone: Boolean = false,
    )

    sealed class BuildResult {
        data class Completed(
            val packDir: File,
            val usedWarmCache: Boolean,
            val technicalDetail: String = "",
        ) : BuildResult()
        data class Paused(val reason: String, val thermal: Boolean) : BuildResult()
        data class Failed(
            val reason: String,
            val errorCode: Int = 0,
            val missingBytes: Long = 0L,
        ) : BuildResult()
    }

    fun runBuild(request: BuildRequest): BuildResult
}

/**
 * Default backend delegating to the Stage A native seed builder (`libclaysong_builder.so`)
 * via [NativeBuilderBridge].
 *
 * Performs a fail-closed 2.0 GB free-space check, resolves the engine game folder, polls
 * `build_seed_progress.json` at 1 Hz, invokes [NativeBuilderBridge.buildSeed], and verifies
 * that both `claysong_shaders.bin` and the romfs index are non-empty before returning
 * [PrepareBuilderBackend.BuildResult.Completed].
 */
object NativePrepareBuilderBackend : PrepareBuilderBackend {
    /** Failure reason when the native builder library is not part of this APK; the UI shows its own explanation for it. */
    const val REASON_BUILDER_MISSING = "builder_missing"

    /** Sentinel errorCode for insufficient free storage before seed build. */
    const val ERROR_CODE_LOW_STORAGE = -100

    /** Whether libclaysong_builder.so ships in this APK (or a test provider is installed). */
    val isAvailable: Boolean
        get() = NativeBuilderBridge.isAvailable

    data class SeedProgressSnapshot(
        val phase: String,
        val done: Int,
        val total: Int,
        val unit: String,
        val seconds: Double = -1.0,
        val rc: Int? = null,
        val programs: Int = 0,
        val stages: Int = 0,
        val bytes: Long = 0L,
        val files: Int = 0,
        val standIns: Int = 0,
        val skipped: Int = 0,
        val code: String? = null,
        val error: String? = null,
    )

    internal fun readSeedProgress(progressPath: File): SeedProgressSnapshot? {
        if (!progressPath.isFile) return null
        return runCatching {
            val text = progressPath.readText(Charsets.UTF_8)
            if (text.isBlank()) return null
            val json = JSONObject(text)
            val phase = json.optString("phase", "").trim().ifBlank { "preparing" }
            val done = json.optInt("done", 0).coerceAtLeast(0)
            val total = json.optInt("total", 0).coerceAtLeast(0)
            val unit = json.optString("unit", "").trim()
            val seconds = if (json.has("seconds") && !json.isNull("seconds")) {
                json.optDouble("seconds", -1.0).takeIf { !it.isNaN() } ?: -1.0
            } else {
                -1.0
            }
            val rc = if (json.has("rc") && !json.isNull("rc")) json.optInt("rc") else null
            val programs = json.optInt("programs", 0).coerceAtLeast(0)
            val stages = json.optInt("stages", 0).coerceAtLeast(0)
            val bytes = json.optLong("bytes", 0L).coerceAtLeast(0L)
            val files = json.optInt("files", 0).coerceAtLeast(0)
            val standIns = json.optInt("stand_ins", 0).coerceAtLeast(0)
            val skipped = json.optInt("skipped", 0).coerceAtLeast(0)
            val code = if (json.isNull("code")) {
                null
            } else {
                json.optString("code", "").takeIf { it.isNotBlank() }
            }
            val error = if (json.isNull("error")) {
                null
            } else {
                json.optString("error", "").takeIf { it.isNotBlank() }
            }
            SeedProgressSnapshot(
                phase = phase,
                done = done,
                total = total,
                unit = unit,
                seconds = seconds,
                rc = rc,
                programs = programs,
                stages = stages,
                bytes = bytes,
                files = files,
                standIns = standIns,
                skipped = skipped,
                code = code,
                error = error,
            )
        }.getOrNull()
    }

    override fun runBuild(request: PrepareBuilderBackend.BuildRequest): PrepareBuilderBackend.BuildResult {
        val outDir = PrepareJobService.resolveSeedGameFolder(request.dataDir).apply { mkdirs() }

        // 1) Free-space pre-check BEFORE touching any existing files or calling native builder.
        val freeBytes = if (request.availableBytesProvider != null) {
            request.availableBytesProvider.invoke(outDir)
        } else {
            val statFsBytes = runCatching { StatFs(outDir.absolutePath).availableBytes }.getOrDefault(0L)
            if (statFsBytes > 0L) statFsBytes else runCatching { outDir.usableSpace }.getOrDefault(Long.MAX_VALUE)
        }
        // (what an earlier run of this preparation already wrote counts toward the need: a resume is not refused for it)
        val written = PrepareJobService.preparedBytes(request.dataDir, request.internalFilesDir)
        if (request.simulateLowStorage || freeBytes + written < PrepareJobService.MIN_SEED_BUILD_FREE_BYTES) {
            val reqMb = PrepareJobService.MIN_SEED_BUILD_FREE_BYTES / 1_000_000L
            val missingBytes = if (request.simulateLowStorage) {
                PrepareJobService.MIN_SEED_BUILD_FREE_BYTES
            } else {
                (PrepareJobService.MIN_SEED_BUILD_FREE_BYTES - written - freeBytes).coerceAtLeast(1L)
            }
            val msg = if (request.simulateLowStorage) {
                "Not enough free storage to build shader seed (need at least ${reqMb} MB free). Free up space and retry."
            } else {
                val freeMb = (freeBytes / 1_000_000L).coerceAtLeast(0L)
                "Not enough free storage to build shader seed (${freeMb} MB free, need at least ${reqMb} MB). Free up space and retry."
            }
            return PrepareBuilderBackend.BuildResult.Failed(
                reason = msg,
                errorCode = ERROR_CODE_LOW_STORAGE,
                missingBytes = missingBytes,
            )
        }

        if (!isAvailable) {
            return PrepareBuilderBackend.BuildResult.Failed(REASON_BUILDER_MISSING)
        }

        // (no pack yet: the game library is built here first, when this APK carries the compiler)
        if (!GameBuild.isInstalled(request.dataDir, request.internalFilesDir) && GameBuild.isShipped(request.nativeLibDir)) {
            GameBuild.run(request)?.let { return it }
        }

        val cacheDir = File(request.dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        val progressPath = File(cacheDir, PrepareJobService.SEED_BUILD_PROGRESS_FILENAME)
        runCatching { if (progressPath.exists()) progressPath.delete() }

        val jobs = NativeBuilderBridge.recommendedSeedBuildJobs(request.totalRamBytes)
        val stopPolling = AtomicBoolean(false)
        val lastError = AtomicReference<String?>(null)
        val lastCode = AtomicReference<String?>(null)
        val lastStandIns = AtomicInteger(0)
        val lastPrograms = AtomicInteger(0)
        val lastSkipped = AtomicInteger(0)
        val pollIntervalMs = request.progressPollIntervalMs.coerceAtLeast(10L)

        fun emitProgressSnapshot(snap: SeedProgressSnapshot) {
            if (!snap.error.isNullOrBlank()) lastError.set(snap.error)
            if (!snap.code.isNullOrBlank()) lastCode.set(snap.code)
            if (snap.standIns > 0) lastStandIns.set(snap.standIns)
            if (snap.programs > 0) lastPrograms.set(snap.programs)
            if (snap.skipped > 0) lastSkipped.set(snap.skipped)

            val pct = if (snap.total > 0 && snap.done > 0) {
                ((snap.done.toLong() * 100L) / snap.total.toLong()).toInt().coerceIn(5, 95)
            } else {
                5
            }
            val secsSuffix = if (snap.seconds >= 0.0) " (${snap.seconds.toInt()}s)" else ""
            val detail = when {
                snap.done == 0 && snap.seconds >= 0.0 -> "${snap.phase}$secsSuffix"
                snap.total > 0 -> "${snap.phase} (${snap.done}/${snap.total})$secsSuffix"
                else -> "${snap.phase}$secsSuffix"
            }
            request.onSeedProgress?.invoke(snap)
            request.onProgress(PrepareCoordinator.State.BUILDING, pct, detail)
        }

        val pollerThread = Thread(
            {
                var lastPhase = ""
                var lastDone = -1
                var lastTotal = -1
                var lastSecondsInt = -1
                while (!stopPolling.get()) {
                    val snap = readSeedProgress(progressPath)
                    val secsInt = if (snap != null && snap.seconds >= 0.0) snap.seconds.toInt() else -1
                    if (snap != null && (
                            snap.phase != lastPhase ||
                            snap.done != lastDone ||
                            snap.total != lastTotal ||
                            secsInt != lastSecondsInt ||
                            snap.error != null
                        )
                    ) {
                        lastPhase = snap.phase
                        lastDone = snap.done
                        lastTotal = snap.total
                        lastSecondsInt = secsInt
                        emitProgressSnapshot(snap)
                    }
                    try {
                        Thread.sleep(pollIntervalMs)
                    } catch (_: InterruptedException) {
                        break
                    }
                }
            },
            "claysong-seed-progress-poller",
        ).apply {
            isDaemon = true
            start()
        }

        val rc = try {
            NativeBuilderBridge.buildSeed(
                nupPath = request.dumpPath,
                outDir = outDir.absolutePath,
                jobs = jobs,
                progressPath = progressPath,
            )
        } finally {
            stopPolling.set(true)
            pollerThread.interrupt()
            runCatching { pollerThread.join(2_000L) }
            readSeedProgress(progressPath)?.let { finalSnap ->
                emitProgressSnapshot(finalSnap)
            }
        }

        if (rc != 0) {
            val codeVal = lastCode.get()
            val errDetail = lastError.get()
            val codePart = if (!codeVal.isNullOrBlank()) ", code=$codeVal" else ""
            val errPart = if (!errDetail.isNullOrBlank()) ": $errDetail" else ""
            // (a full storage mid-build, from any step: "free some space", never "could not read the game")
            if (codeVal == "disk_full" || io.github.claysong.android.DiskFull.text(errDetail)) {
                val free = request.availableBytesProvider?.invoke(outDir)
                    ?: runCatching { StatFs(outDir.absolutePath).availableBytes }.getOrDefault(0L)
                return PrepareBuilderBackend.BuildResult.Failed(
                    reason = "Seed builder failed (rc=$rc$codePart)$errPart",
                    errorCode = ERROR_CODE_LOW_STORAGE,
                    missingBytes = (PrepareJobService.MIN_SEED_BUILD_FREE_BYTES - free).coerceAtLeast(1L),
                )
            }
            return PrepareBuilderBackend.BuildResult.Failed(
                reason = "Seed builder failed (rc=$rc$codePart)$errPart",
                errorCode = rc,
            )
        }

        val seedFile = File(outDir, ShaderCacheManager.SHADER_SEED_FILENAME)
        val romfsIdxFile = File(outDir, ShaderCacheManager.ROMFS_INDEX_FILENAME)
        if (!seedFile.isFile || seedFile.length() <= 0L || !romfsIdxFile.isFile || romfsIdxFile.length() <= 0L) {
            return PrepareBuilderBackend.BuildResult.Failed(
                "Seed builder completed without required outputs (${ShaderCacheManager.SHADER_SEED_FILENAME}, ${ShaderCacheManager.ROMFS_INDEX_FILENAME})"
            )
        }

        val standIns = lastStandIns.get()
        val techDetail = if (standIns > 0) {
            "Seed built with $standIns stand-in shader(s) (programs=${lastPrograms.get()}, skipped=${lastSkipped.get()})"
        } else {
            ""
        }
        request.onProgress(PrepareCoordinator.State.BUILDING, 95, "Shader seed ready")
        return PrepareBuilderBackend.BuildResult.Completed(outDir, request.warmCache, technicalDetail = techDetail)
    }
}

/**
 * Deterministic game-free sample builder for end-to-end host/Robolectric testing of
 * progress reporting, pause/resume checkpointing, thermal pause, warm build_cache,
 * and atomic pack output verification.
 */
class SamplePrepareBuilder(
    private val stepCount: Int = 5,
    private val onEachStep: ((stepIndex: Int) -> Unit)? = null,
) : PrepareBuilderBackend {
    override fun runBuild(request: PrepareBuilderBackend.BuildRequest): PrepareBuilderBackend.BuildResult {
        request.buildCacheDir.mkdirs()
        val checkpointFile = File(request.buildCacheDir, "checkpoint.txt")
        val startStep = if (checkpointFile.isFile) {
            checkpointFile.readText(Charsets.UTF_8).trim().toIntOrNull() ?: 0
        } else {
            0
        }

        val phases = listOf(
            PrepareCoordinator.State.VERIFYING,
            PrepareCoordinator.State.EXTRACTING,
            PrepareCoordinator.State.BUILDING,
            PrepareCoordinator.State.BUILDING,
            PrepareCoordinator.State.PRECOMPILING,
        )

        for (step in startStep until stepCount) {
            onEachStep?.invoke(step)
            val thermalAction = PrepareJobService.evaluateThermalStatus(request.thermalStatusProvider())
            if (thermalAction == PrepareJobService.ThermalPolicyAction.PAUSE_FOR_HEAT) {
                checkpointFile.writeText(step.toString(), Charsets.UTF_8)
                return PrepareBuilderBackend.BuildResult.Paused(
                    reason = "Paused for device heat at step $step/$stepCount",
                    thermal = true
                )
            }
            if (request.isPaused()) {
                checkpointFile.writeText(step.toString(), Charsets.UTF_8)
                return PrepareBuilderBackend.BuildResult.Paused(
                    reason = "Paused by user at step $step/$stepCount",
                    thermal = false
                )
            }
            val pct = (((step + 1).toFloat() / stepCount.toFloat()) * 95f).toInt().coerceIn(5, 95)
            val phase = phases[step.coerceAtMost(phases.lastIndex)]
            request.onProgress(phase, pct, "Step ${step + 1}/$stepCount (${phase.name}, ${request.jobs} threads)")
            // Write incremental cache entry so subsequent runs detect warm cache
            File(request.buildCacheDir, "unit_$step.obj").writeBytes(byteArrayOf(0x43, 0x4C, step.toByte()))
            checkpointFile.writeText((step + 1).toString(), Charsets.UTF_8)
        }

        // Produce a valid, game-free 64-bit AArch64 ELF fixture + pack_meta.json via PackImporter atomic swap
        val stageDir = File(request.dataDir, "sample_stage").apply {
            deleteRecursively()
            mkdirs()
        }
        val fakeElf = ByteArray(64).apply {
            this[0] = 0x7f.toByte()
            this[1] = 'E'.code.toByte()
            this[2] = 'L'.code.toByte()
            this[3] = 'F'.code.toByte()
            this[4] = 2.toByte()
            this[5] = 1.toByte()
            this[18] = 183.toByte()
            this[19] = 0.toByte()
        }
        val libFile = File(stageDir, "libclaysong.so").apply { writeBytes(fakeElf) }
        val libSha = PackImporter.sha256File(libFile)
        val meta = JSONObject().apply {
            put("pack_format_version", PackImporter.EXPECTED_PACK_FORMAT_VERSION)
            put("engine_abi_version", "0.1.0")
            put("title_id", PackImporter.EXPECTED_TITLE_ID)
            put("update_version", 131072)
            put("lib_sha256", libSha)
        }
        File(stageDir, "pack_meta.json").writeText(meta.toString(2), Charsets.UTF_8)
        File(stageDir, "image.bin").writeBytes(ByteArray(1024).also { it[0] = 0x43; it[1] = 0x53; it[2] = 0x01 })

        val imported = PackImporter.importFromDirectory(stageDir, request.dataDir)
        stageDir.deleteRecursively()
        return when (imported) {
            is PackImporter.ImportResult.Success -> {
                val seedOutDir = PrepareJobService.resolveSeedGameFolder(request.dataDir).apply { mkdirs() }
                File(seedOutDir, ShaderCacheManager.SHADER_SEED_FILENAME).writeBytes(byteArrayOf(0x48, 0x4B, 0x53, 0x44))
                File(seedOutDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).writeBytes(byteArrayOf(0x52, 0x46, 0x49, 0x58))
                request.onProgress(PrepareCoordinator.State.COMPLETE, 100, "Pack ready (${imported.packDir.name})")
                PrepareBuilderBackend.BuildResult.Completed(imported.packDir, request.warmCache)
            }
            is PackImporter.ImportResult.Failed -> PrepareBuilderBackend.BuildResult.Failed(imported.reason)
        }
    }
}

/**
 * Foreground Android Service running in `android:process=":prepare"` (Recompia BuildService pattern).
 *
 * Orchestrates both on-device pack building (REQ-13) and headless shader/pipeline preparation (REQ-14):
 * - Foreground service (`FOREGROUND_SERVICE_TYPE_SPECIAL_USE` on API 34+), non-reference-counted
 *   `PARTIAL_WAKE_LOCK` (12h cap), `START_NOT_STICKY`, single-job guard
 * - Persistent `IMPORTANCE_LOW` notification with 1 Hz throttled progress, tap-to-reopen, Cancel action,
 *   and completion/failure end notification
 * - Cross-process atomic `prepare_job_state.json` + package-scoped `ACTION_PREPARE_STATE_CHANGED` broadcasts
 * - Thermal throttle (`MODERATE` -> half cores, `SEVERE` -> 2 workers), thermal pause
 *   (`>= THERMAL_STATUS_CRITICAL`), and hysteresis auto-resume (`<= THERMAL_STATUS_SEVERE`)
 * - Stall watchdog (`NO_PROGRESS_TIMEOUT_MS = 10 min` without status activity, paused during thermal/user pause)
 * - Per-artifact invalidation (A5) and Section 11.7 engine-truth readiness verification (`checkPrePlayReady`)
 */
class PrepareJobService : Service() {

    enum class ThermalPolicyAction {
        FULL_SPEED,
        THROTTLE_HALF_CORES,
        THROTTLE_TWO_WORKERS,
        PAUSE_FOR_HEAT,
    }

    /**
     * Tracks unpaused inactivity against [NO_PROGRESS_TIMEOUT_MS].
     * While paused (thermal or user pause), [lastProgressWallMs] advances with wall time
     * so the watchdog never trips during a pause of any duration.
     */
    class StallWatchdog(
        private val timeoutMs: Long = NO_PROGRESS_TIMEOUT_MS,
        initialNowMs: Long = System.currentTimeMillis(),
    ) {
        @Volatile
        var lastProgressWallMs: Long = initialNowMs
            private set

        fun recordProgress(nowMs: Long = System.currentTimeMillis()) {
            lastProgressWallMs = nowMs
        }

        fun onResume(nowMs: Long = System.currentTimeMillis()) {
            lastProgressWallMs = nowMs
        }

        fun evaluate(nowMs: Long, isPaused: Boolean): Boolean {
            if (isPaused) {
                lastProgressWallMs = nowMs
                return false
            }
            return (nowMs - lastProgressWallMs) >= timeoutMs
        }
    }

    enum class JobKind {
        PREPARE_PACK,
        SHADERS,
    }

    enum class JobStatus {
        IDLE,
        RUNNING,
        PAUSED_USER,
        PAUSED_THERMAL,
        CANCELLING,
        COMPLETED,
        FAILED,
        CANCELLED,
        INTERRUPTED;

        val isActive: Boolean
            get() = this == RUNNING || this == CANCELLING

        val isPaused: Boolean
            get() = this == PAUSED_USER || this == PAUSED_THERMAL
    }

    fun interface ShaderPrecompileRunner {
        /** Returns 0 on success, 2 on resumable cancel/interrupt, or non-zero on error. */
        fun run(requestJsonPath: String): Int
    }

    data class PersistedJobState(
        val status: JobStatus = JobStatus.IDLE,
        val jobKind: JobKind = JobKind.SHADERS,
        val phase: String = "",
        val percent: Int = 0,
        val detail: String = "",
        val gfxBuilt: Int = 0,
        val csBuilt: Int = 0,
        val failedCount: Int = 0,
        val errorMessage: String = "",
        val technicalDetail: String = "",
        val updatedAtMs: Long = 0L,
        val lastProgressUpdatedMs: Long = updatedAtMs,
        val pid: Int = 0,
        val isResuming: Boolean = false,
        val shaderPhase: String? = null,
        val programsCompleted: Int = 0,
        val programsTotal: Int = 0,
        val stepIdx: Int = 0,
        val stepTotal: Int = 0,
        val done: Int = programsCompleted,
        val total: Int = programsTotal,
        val unit: String = "",
        val etaSeconds: Long = -1L,
        val phaseName: String = "",
        val stepId: String = "",
        val overallEtaSeconds: Long = -1L,
        /** The engine's memory floor cut steps short (prepare_status.json cut_short): INTERRUPTED, Continue finishes them. */
        val cutShort: Int = 0,
    ) {
        fun effectiveLastProgressMs(): Long =
            if (lastProgressUpdatedMs > 0L) lastProgressUpdatedMs else updatedAtMs

        fun toJson(): JSONObject = JSONObject().apply {
            put("status", status.name)
            put("job_kind", jobKind.name)
            put("phase", phase)
            put("percent", percent.coerceIn(0, 100))
            put("detail", detail)
            put("gfx_built", gfxBuilt.coerceAtLeast(0))
            put("cs_built", csBuilt.coerceAtLeast(0))
            put("failed_count", failedCount.coerceAtLeast(0))
            put("error_message", errorMessage)
            if (technicalDetail.isNotBlank()) {
                put("technical_detail", technicalDetail)
            }
            put("updated_at_ms", updatedAtMs)
            put("last_progress_updated_ms", effectiveLastProgressMs())
            put("pid", pid)
            put("is_resuming", isResuming)
            if (!shaderPhase.isNullOrBlank()) {
                put("shader_phase", shaderPhase)
            }
            put("programs_completed", programsCompleted.coerceAtLeast(0))
            put("programs_total", programsTotal.coerceAtLeast(0))
            put("step_idx", stepIdx.coerceAtLeast(0))
            put("step_total", stepTotal.coerceAtLeast(0))
            put("done", done.coerceAtLeast(0))
            put("total", total.coerceAtLeast(0))
            if (unit.isNotBlank()) {
                put("unit", unit)
            }
            put("eta_seconds", etaSeconds)
            if (phaseName.isNotBlank()) {
                put("phase_name", phaseName)
            }
            if (stepId.isNotBlank()) {
                put("step_id", stepId)
            }
            put("overall_eta_seconds", overallEtaSeconds)
            if (cutShort > 0) {
                put("cut_short", cutShort)
            }
        }

        companion object {
            fun fromJson(json: JSONObject): PersistedJobState {
                val programsCompleted = json.optInt("programs_completed", 0).coerceAtLeast(0)
                val programsTotal = json.optInt("programs_total", 0).coerceAtLeast(0)
                val doneVal = if (json.has("done")) {
                    json.optInt("done", 0).coerceAtLeast(0)
                } else {
                    programsCompleted
                }
                val totalVal = if (json.has("total")) {
                    json.optInt("total", 0).coerceAtLeast(0)
                } else {
                    programsTotal
                }
                val updatedAt = json.optLong("updated_at_ms", 0L)
                val lastProgressAt = if (json.has("last_progress_updated_ms")) {
                    json.optLong("last_progress_updated_ms", updatedAt)
                } else {
                    updatedAt
                }
                return PersistedJobState(
                    status = runCatching { JobStatus.valueOf(json.optString("status", JobStatus.IDLE.name)) }
                        .getOrDefault(JobStatus.IDLE),
                    jobKind = runCatching { JobKind.valueOf(json.optString("job_kind", JobKind.SHADERS.name)) }
                        .getOrDefault(JobKind.SHADERS),
                    phase = json.optString("phase", ""),
                    percent = json.optInt("percent", 0).coerceIn(0, 100),
                    detail = json.optString("detail", ""),
                    gfxBuilt = json.optInt("gfx_built", 0).coerceAtLeast(0),
                    csBuilt = json.optInt("cs_built", 0).coerceAtLeast(0),
                    failedCount = json.optInt("failed_count", 0).coerceAtLeast(0),
                    errorMessage = json.optString("error_message", ""),
                    technicalDetail = json.optString("technical_detail", ""),
                    updatedAtMs = updatedAt,
                    lastProgressUpdatedMs = lastProgressAt,
                    pid = json.optInt("pid", 0),
                    isResuming = json.optBoolean("is_resuming", false),
                    shaderPhase = json.optString("shader_phase", "").takeIf { it.isNotBlank() },
                    programsCompleted = programsCompleted,
                    programsTotal = programsTotal,
                    stepIdx = json.optInt("step_idx", 0).coerceAtLeast(0),
                    stepTotal = json.optInt("step_total", 0).coerceAtLeast(0),
                    done = doneVal,
                    total = totalVal,
                    unit = json.optString("unit", "").trim(),
                    etaSeconds = json.optLong("eta_seconds", -1L),
                    phaseName = json.optString("phase_name", "").trim(),
                    stepId = json.optString("step_id", "").trim(),
                    overallEtaSeconds = json.optLong("overall_eta_seconds", -1L),
                    cutShort = json.optInt("cut_short", 0).coerceAtLeast(0),
                )
            }
        }
    }

    data class JobSnapshot(
        val phase: PrepareCoordinator.State = PrepareCoordinator.State.IDLE,
        val percentComplete: Int = 0,
        val etaSeconds: Long = -1L,
        val activeJobs: Int = 4,
        val warmCacheHit: Boolean = false,
        val isCharging: Boolean = false,
        val thermalAction: ThermalPolicyAction = ThermalPolicyAction.FULL_SPEED,
        val statusMessage: String = "Idle",
        val jobKind: JobKind = JobKind.PREPARE_PACK,
        val isResuming: Boolean = false,
        val shaderPhase: ShaderPreparePhase? = null,
        val shaderProgramsCompleted: Int = 0,
        val shaderProgramsTotal: Int = 0,
        val stepIdx: Int = 0,
        val stepTotal: Int = 0,
        val done: Int = 0,
        val total: Int = 0,
        val unit: String = "",
        val phaseName: String = "",
    )

    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO + SafeIoHandler)
    private var activeJob: Job? = null
    private var monitorJob: Job? = null
    private var thermalListener: PowerManager.OnThermalStatusChangedListener? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var lastNotifyMs: Long = 0L
    private val nativeRunning = AtomicBoolean(false)
    private val cancelled = AtomicBoolean(false)
    private val stallWatchdog = StallWatchdog()

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        EngineApiBridge.configureNativeLibDir(this)
        ensureNotificationChannel()
        registerThermalListener()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val dataDir = resolveDataDir(intent)
        return try {
            handleStartCommand(intent, dataDir, startId)
        } catch (exc: Exception) {
            // A start the system refused (ForegroundServiceStartNotAllowedException, a missing FGS permission) or an I/O
            // error while setting up must not kill :prepare: the job becomes FAILED with Try again.
            Log.e("Claysong", "prepare service could not handle ${intent?.action}: $exc", exc)
            activeJob?.cancel()
            activeJob = null
            failAndStop(
                dataDir,
                _state.value.jobKind,
                getString(R.string.preplay_err_start_process, exc.javaClass.simpleName),
                exc.toString(),
            )
            START_NOT_STICKY
        }
    }

    private fun handleStartCommand(intent: Intent?, dataDir: File, startId: Int): Int {
        val action = intent?.action
        when (action) {
            ACTION_CANCEL -> {
                handleCancel(dataDir)
                return START_NOT_STICKY
            }
            ACTION_PAUSE -> {
                writePauseFlag(dataDir, true)
                EngineApiBridge.setPrecompilePaused(true, dataDir)
                val nowMs = System.currentTimeMillis()
                val snap = _state.value.copy(
                    phase = PrepareCoordinator.State.PAUSED_USER,
                    statusMessage = getString(R.string.preplay_status_paused_user)
                )
                _state.value = snap
                publishPersistedState(
                    dataDir,
                    PersistedJobState(
                        status = JobStatus.PAUSED_USER,
                        jobKind = snap.jobKind,
                        phase = snap.phase.name,
                        percent = snap.percentComplete,
                        detail = snap.statusMessage,
                        updatedAtMs = nowMs,
                        lastProgressUpdatedMs = nowMs,
                        pid = Process.myPid(),
                        isResuming = snap.isResuming,
                        shaderPhase = snap.shaderPhase?.name,
                        programsCompleted = snap.shaderProgramsCompleted,
                        programsTotal = snap.shaderProgramsTotal,
                        stepIdx = snap.stepIdx,
                        stepTotal = snap.stepTotal,
                        done = snap.done,
                        total = snap.total,
                        unit = snap.unit,
                        etaSeconds = snap.etaSeconds,
                        phaseName = snap.phaseName,
                    ),
                    forceNotify = true,
                )
                return START_NOT_STICKY
            }
            ACTION_RESUME -> {
                setCancelFlag(dataDir, false)
                writePauseFlag(dataDir, false)
                EngineApiBridge.setPrecompilePaused(false, dataDir)
                stallWatchdog.onResume()
                val activeDriver = resolveDriverName(intent)
                val persisted = readPersistedState(dataDir)
                val isShadersJob = _state.value.jobKind == JobKind.SHADERS ||
                    persisted?.jobKind == JobKind.SHADERS ||
                    intent.getStringExtra(EXTRA_DUMP_PATH).isNullOrBlank()
                if (activeJob?.isActive == true) {
                    val snap = _state.value.copy(
                        phase = PrepareCoordinator.State.PRECOMPILING,
                        statusMessage = getString(R.string.shader_status_resuming),
                    )
                    _state.value = snap
                    publishPersistedState(
                        dataDir,
                        PersistedJobState(
                            status = JobStatus.RUNNING,
                            jobKind = snap.jobKind,
                            phase = snap.phase.name,
                            percent = snap.percentComplete,
                            detail = snap.statusMessage,
                            updatedAtMs = System.currentTimeMillis(),
                            pid = Process.myPid(),
                            isResuming = true,
                            shaderPhase = snap.shaderPhase?.name,
                            programsCompleted = snap.shaderProgramsCompleted,
                            programsTotal = snap.shaderProgramsTotal,
                            // (the step under way, as the pause kept it: without them the breadcrumb jumps past the game build)
                            stepIdx = snap.stepIdx,
                            stepTotal = snap.stepTotal,
                            done = snap.done,
                            total = snap.total,
                            unit = snap.unit,
                            phaseName = snap.phaseName,
                            stepId = persisted?.stepId.orEmpty(),
                        ),
                        forceNotify = true,
                    )
                    return START_NOT_STICKY
                }
                if (isShadersJob) {
                    val nowMs = System.currentTimeMillis()
                    val initialPhase = persisted?.phaseName?.takeIf { it.isNotBlank() } ?: "scanning"
                    val initialDetail = localizedPhaseLabel(this, initialPhase)
                    _state.value = _state.value.copy(
                        phase = PrepareCoordinator.State.PRECOMPILING,
                        statusMessage = initialDetail,
                        jobKind = JobKind.SHADERS,
                        isResuming = true,
                        phaseName = initialPhase,
                    )
                    publishPersistedState(
                        dataDir,
                        PersistedJobState(
                            status = JobStatus.RUNNING,
                            jobKind = JobKind.SHADERS,
                            phase = PrepareCoordinator.State.PRECOMPILING.name,
                            percent = persisted?.percent ?: 0,
                            detail = initialDetail,
                            updatedAtMs = nowMs,
                            lastProgressUpdatedMs = nowMs,
                            pid = Process.myPid(),
                            isResuming = true,
                            shaderPhase = persisted?.shaderPhase ?: ShaderPreparePhase.COMPUTE_VARIANTS.name,
                            done = persisted?.done ?: 0,
                            total = persisted?.total ?: 0,
                            unit = persisted?.unit.orEmpty(),
                            phaseName = initialPhase,
                        ),
                        forceNotify = true,
                    )
                    startForegroundCompat(
                        getString(R.string.shader_notif_title),
                        initialDetail,
                        percent = persisted?.percent ?: 0,
                        indeterminate = (persisted?.total ?: 0) <= 0,
                        appendPercent = false,
                    )
                    startShaderPrecompileRun(dataDir, activeDriver)
                    return START_NOT_STICKY
                }
                val dumpPath = intent.getStringExtra(EXTRA_DUMP_PATH).orEmpty().trim()
                startForegroundCompat(
                    getString(R.string.build_notif_title),
                    getString(R.string.build_status_resuming),
                    percent = 0,
                    indeterminate = true,
                )
                if (dumpPath.isBlank()) {
                    failAndStop(dataDir, JobKind.PREPARE_PACK, "No dump path provided to resume preparation.")
                    return START_NOT_STICKY
                }
                startPrepareRun(dataDir, dumpPath, activeDriver)
                return START_NOT_STICKY
            }
            ACTION_START -> {
                if (activeJob?.isActive == true) return START_NOT_STICKY
                cancelled.set(false)
                setCancelFlag(dataDir, false)
                writePauseFlag(dataDir, false)
                val dumpPath = intent.getStringExtra(EXTRA_DUMP_PATH).orEmpty().trim()
                val activeDriver = resolveDriverName(intent)
                val simulateLowStorage = BuildConfig.DEBUG &&
                    intent.getBooleanExtra(EXTRA_SIMULATE_LOW_STORAGE, false)
                startForegroundCompat(
                    getString(R.string.build_notif_title),
                    getString(R.string.prepare_phase_reading_game),
                    percent = 0,
                    indeterminate = true,
                    appendPercent = false,
                )
                if (dumpPath.isBlank()) {
                    failAndStop(dataDir, JobKind.PREPARE_PACK, "No dump path selected. Pick a dump in Setup first.")
                    return START_NOT_STICKY
                }
                // (RUNNING at once, so the setup's Build step and Home show the progress card before the first unit is done)
                val startMs = System.currentTimeMillis()
                publishPersistedState(
                    dataDir,
                    PersistedJobState(
                        status = JobStatus.RUNNING,
                        jobKind = JobKind.PREPARE_PACK,
                        phase = PrepareCoordinator.State.BUILDING.name,
                        updatedAtMs = startMs,
                        lastProgressUpdatedMs = startMs,
                        pid = Process.myPid(),
                        stepId = if (GameBuild.isInstalled(dataDir, filesDir)) PrepareSteps.SEED else PrepareSteps.GAME,
                    ),
                )
                startPrepareRun(dataDir, dumpPath, activeDriver, simulateLowStorage = simulateLowStorage)
                return START_NOT_STICKY
            }
            ACTION_START_SHADERS -> {
                if (activeJob?.isActive == true) return START_NOT_STICKY
                cancelled.set(false)
                setCancelFlag(dataDir, false)
                writePauseFlag(dataDir, false)
                val activeDriver = resolveDriverName(intent)
                val simulateLowStorage = BuildConfig.DEBUG &&
                    intent.getBooleanExtra(EXTRA_SIMULATE_LOW_STORAGE, false)
                val nowMs = System.currentTimeMillis()
                val initialDetail = getString(R.string.prepare_phase_scanning)
                _state.value = JobSnapshot(
                    phase = PrepareCoordinator.State.PRECOMPILING,
                    percentComplete = 0,
                    etaSeconds = -1L,
                    statusMessage = initialDetail,
                    jobKind = JobKind.SHADERS,
                    shaderPhase = ShaderPreparePhase.COMPUTE_VARIANTS,
                    phaseName = "scanning",
                )
                publishPersistedState(
                    dataDir,
                    PersistedJobState(
                        status = JobStatus.RUNNING,
                        jobKind = JobKind.SHADERS,
                        phase = PrepareCoordinator.State.PRECOMPILING.name,
                        percent = 0,
                        detail = initialDetail,
                        updatedAtMs = nowMs,
                        lastProgressUpdatedMs = nowMs,
                        pid = Process.myPid(),
                        shaderPhase = ShaderPreparePhase.COMPUTE_VARIANTS.name,
                        phaseName = "scanning",
                    ),
                    forceNotify = true,
                )
                startForegroundCompat(
                    getString(R.string.shader_notif_title),
                    initialDetail,
                    percent = 0,
                    indeterminate = true,
                    appendPercent = false,
                )
                startShaderPrecompileRun(dataDir, activeDriver, simulateLowStorage = simulateLowStorage)
                return START_NOT_STICKY
            }
            else -> {
                if (activeJob?.isActive != true) {
                    stopSelf(startId)
                }
                return START_NOT_STICKY
            }
        }
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        val dataDir = resolveDataDir(null)
        writePauseFlag(dataDir, true)
        val snap = _state.value.copy(
            phase = PrepareCoordinator.State.PAUSED_USER,
            statusMessage = "Paused: Android foreground service time limit reached (cache preserved; tap Resume to continue)."
        )
        _state.value = snap
        publishPersistedState(
            dataDir,
            PersistedJobState(
                status = JobStatus.PAUSED_USER,
                jobKind = snap.jobKind,
                phase = snap.phase.name,
                percent = snap.percentComplete,
                detail = snap.statusMessage,
                updatedAtMs = System.currentTimeMillis(),
                pid = Process.myPid(),
            ),
            forceNotify = true,
        )
        activeJob?.cancel()
        activeJob = null
        monitorJob?.cancel()
        monitorJob = null
        releaseWakeLock()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf(startId)
    }

    private fun handleCancel(dataDir: File) {
        cancelled.set(true)
        // Section 11.6: create cancel_flag_path and remove pause_flag_path if present
        setCancelFlag(dataDir, true)
        writePauseFlag(dataDir, false)
        EngineApiBridge.setPrecompilePaused(false, dataDir)
        val wasNativeRunning = nativeRunning.get()
        activeJob?.cancel()
        activeJob = null
        monitorJob?.cancel()
        monitorJob = null
        _state.value = JobSnapshot(phase = PrepareCoordinator.State.IDLE, statusMessage = "Cancelled", jobKind = _state.value.jobKind)
        val cancelState = PersistedJobState(
            status = JobStatus.CANCELLED,
            jobKind = _state.value.jobKind,
            phase = PrepareCoordinator.State.IDLE.name,
            percent = 0,
            detail = "Cancelled",
            updatedAtMs = System.currentTimeMillis(),
            pid = Process.myPid(),
        )
        publishPersistedState(dataDir, cancelState, forceNotify = false)
        releaseWakeLock()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
        if (wasNativeRunning && isRunningInPrepareProcess()) {
            Process.killProcess(Process.myPid())
        }
    }

    private fun failAndStop(dataDir: File, kind: JobKind, reason: String, technicalDetail: String = "") {
        publishFailed(dataDir, kind, reason, technicalDetail)
        finishJob(JobStatus.FAILED, reason)
    }

    private fun publishFailed(dataDir: File, kind: JobKind, reason: String, technicalDetail: String) {
        _state.value = JobSnapshot(
            phase = PrepareCoordinator.State.FAILED,
            statusMessage = reason,
            jobKind = kind,
        )
        val failedState = PersistedJobState(
            status = JobStatus.FAILED,
            jobKind = kind,
            phase = PrepareCoordinator.State.FAILED.name,
            percent = 0,
            detail = reason,
            errorMessage = reason,
            technicalDetail = technicalDetail,
            updatedAtMs = System.currentTimeMillis(),
            pid = Process.myPid(),
        )
        publishPersistedState(dataDir, failedState, forceNotify = false)
    }

    /** An exception out of a prepare run: logged, persisted as FAILED (Try again), never a dead :prepare process. */
    private fun runFailed(dataDir: File, kind: JobKind, error: Throwable): String {
        Log.e("Claysong", "prepare run ($kind) failed: $error", error)
        val reason = getString(if (io.github.claysong.android.DiskFull.error(error)) R.string.err_no_space else R.string.preplay_err_process_died)
        publishFailed(dataDir, kind, reason, error.toString())
        return reason
    }

    private fun finishJob(endStatus: JobStatus, summaryText: String) {
        monitorJob?.cancel()
        monitorJob = null
        releaseWakeLock()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        if (endStatus == JobStatus.IDLE || endStatus == JobStatus.CANCELLED) {
            cancelPrepareNotification(this)
        } else if (endStatus == JobStatus.COMPLETED || endStatus == JobStatus.FAILED) {
            notifyEnd(endStatus, summaryText)
        }
        stopSelf()
    }

    private fun startPrepareRun(
        dataDir: File,
        dumpPath: String,
        activeDriver: String,
        simulateLowStorage: Boolean = false,
    ) {
        if (activeJob?.isActive == true) return
        acquireWakeLock()
        val currentJob = serviceScope.launch(start = CoroutineStart.LAZY) {
            var endStatus = JobStatus.COMPLETED
            var endText = ""
            try {
                val result = runPreparePipelineSync(
                    dumpPath = dumpPath,
                    dataDir = dataDir,
                    backend = activeBackend,
                    isCharging = isDeviceCharging(this@PrepareJobService),
                    thermalStatusProvider = { currentThermalStatus(this@PrepareJobService) },
                    internalFilesDir = filesDir,
                    activeDriver = activeDriver,
                    shaderRunner = activeShaderRunner,
                    totalRamBytes = totalDeviceRamBytes(this@PrepareJobService),
                    nativeLibDir = File(applicationInfo?.nativeLibraryDir.orEmpty()),
                    context = applicationContext,
                    simulateLowStorage = simulateLowStorage,
                    errorMessageMapper = { failed -> formatSeedBuildErrorMessage(this@PrepareJobService, failed) },
                    onPersistedState = { st -> publishPersistedState(dataDir, st) },
                    onShaderPrecompileStarting = {
                        nativeRunning.set(true)
                        stallWatchdog.recordProgress()
                        monitorJob?.cancel()
                        monitorJob = serviceScope.launch {
                            monitorShaderProgressAndWatchdog(dataDir)
                        }
                    },
                    onShaderPrecompileFinished = {
                        nativeRunning.set(false)
                        monitorJob?.cancel()
                        monitorJob = null
                    },
                )
                endStatus = when (result) {
                    // (the engine's memory floor cut steps short: persisted INTERRUPTED, no "ready" notification)
                    is PrepareBuilderBackend.BuildResult.Completed ->
                        if ((readPersistedState(dataDir)?.cutShort ?: 0) > 0) JobStatus.INTERRUPTED else JobStatus.COMPLETED
                    is PrepareBuilderBackend.BuildResult.Paused ->
                        if (result.thermal) JobStatus.PAUSED_THERMAL else JobStatus.PAUSED_USER
                    is PrepareBuilderBackend.BuildResult.Failed -> JobStatus.FAILED
                }
                endText = _state.value.statusMessage
            } catch (e: CancellationException) {
                throw e
            } catch (t: Throwable) {
                endStatus = JobStatus.FAILED
                endText = runFailed(dataDir, JobKind.PREPARE_PACK, t)
            } finally {
                if (activeJob === coroutineContext[Job]) {
                    activeJob = null
                    if (resumedWhilePausing(dataDir, endStatus)) {
                        startPrepareRun(dataDir, dumpPath, activeDriver)
                    } else {
                        finishJob(endStatus, endText)
                    }
                }
            }
        }
        activeJob = currentJob
        currentJob.start()
    }

    /**
     * A run that stopped for the user's pause after Resume already came (Resume saw the run still winding down and
     * only cleared the pause): it goes on at once, never stopping the foreground service with the job marked RUNNING.
     */
    private fun resumedWhilePausing(dataDir: File, endStatus: JobStatus): Boolean =
        endStatus == JobStatus.PAUSED_USER && !isPauseFlagSet(dataDir) && !cancelled.get() && serviceScope.isActive

    private fun startShaderPrecompileRun(
        dataDir: File,
        activeDriver: String,
        simulateLowStorage: Boolean = false,
    ) {
        if (activeJob?.isActive == true) return
        acquireWakeLock()
        stallWatchdog.recordProgress()
        val preset = runCatching {
            ClaysongSettingsStore(this).toEnginePreset(displayRefreshHz = 60, isInnerFoldScreen = false)
        }.getOrNull()
        val dumpPath = runCatching { ClaysongSettingsStore(this).dumpPath.takeIf { it.isNotBlank() } }.getOrNull()

        val currentJob = serviceScope.launch(start = CoroutineStart.LAZY) {
            var endStatus = JobStatus.COMPLETED
            var endText = ""
            try {
                nativeRunning.set(true)
                val snap = runShaderPrecompileSync(
                    dataDir = dataDir,
                    internalFilesDir = filesDir,
                    activeDriver = activeDriver,
                    shaderRunner = activeShaderRunner,
                    isCharging = isDeviceCharging(this@PrepareJobService),
                    thermalStatusProvider = { currentThermalStatus(this@PrepareJobService) },
                    totalRamBytes = totalDeviceRamBytes(this@PrepareJobService),
                    nativeLibDir = File(applicationInfo?.nativeLibraryDir.orEmpty()),
                    context = applicationContext,
                    preset = preset,
                    nupPath = dumpPath,
                    simulateLowStorage = simulateLowStorage,
                    onPersistedState = { st ->
                        stallWatchdog.recordProgress()
                        publishPersistedState(dataDir, st)
                    },
                    onShaderPrecompileStarting = {
                        nativeRunning.set(true)
                        stallWatchdog.recordProgress()
                        monitorJob?.cancel()
                        monitorJob = serviceScope.launch {
                            monitorShaderProgressAndWatchdog(dataDir)
                        }
                    },
                    onShaderPrecompileFinished = {
                        nativeRunning.set(false)
                        monitorJob?.cancel()
                        monitorJob = null
                    },
                )
                endStatus = when (snap.phase) {
                    PrepareCoordinator.State.COMPLETE -> JobStatus.COMPLETED
                    PrepareCoordinator.State.PAUSED_THERMAL -> JobStatus.PAUSED_THERMAL
                    PrepareCoordinator.State.PAUSED_USER -> JobStatus.PAUSED_USER
                    PrepareCoordinator.State.IDLE -> if (cancelled.get()) JobStatus.CANCELLED else JobStatus.IDLE
                    PrepareCoordinator.State.FAILED -> JobStatus.FAILED
                    else -> if (cancelled.get()) JobStatus.CANCELLED else JobStatus.FAILED
                }
                endText = snap.statusMessage
            } catch (e: CancellationException) {
                throw e
            } catch (t: Throwable) {
                endStatus = JobStatus.FAILED
                endText = runFailed(dataDir, JobKind.SHADERS, t)
            } finally {
                nativeRunning.set(false)
                if (activeJob === coroutineContext[Job]) {
                    activeJob = null
                    if (resumedWhilePausing(dataDir, endStatus)) {
                        startShaderPrecompileRun(dataDir, activeDriver)
                    } else {
                        finishJob(endStatus, endText)
                    }
                }
            }
        }
        activeJob = currentJob
        currentJob.start()
    }

    private suspend fun monitorShaderProgressAndWatchdog(dataDir: File) {
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME)
        val etaEstimator = PrepareEtaEstimator()
        val stepTimer = PrepareSteps.Timer(dataDir)
        var lastUpdatedMs = 0L
        var lastDone = -1
        var lastTotal = -1
        var lastPhase = ""
        var lastEtaSeconds = Long.MIN_VALUE
        var lastProgressWallMs = System.currentTimeMillis()
        var lastQuietBroadcastMs = 0L

        while (serviceScope.isActive && activeJob?.isActive == true && !cancelled.get()) {
            delay(MONITOR_POLL_INTERVAL_MS)
            val nowMs = System.currentTimeMillis()
            val status = ShaderCacheManager.readPrepareStatus(cacheDir)
            val currentPhase = _state.value.phase
            val paused = currentPhase == PrepareCoordinator.State.PAUSED_THERMAL ||
                currentPhase == PrepareCoordinator.State.PAUSED_USER ||
                status?.phase == "paused" ||
                isPauseFlagSet(dataDir)

            if (paused) {
                lastProgressWallMs = nowMs
            }

            if (status != null && status.schema == ShaderCacheManager.PREPARE_STATUS_SCHEMA) {
                stepTimer.observe(status.stepId, status.phase == "done", nowMs)
                val etaSeconds = if (!paused && status.total > 0) {
                    // (per step: its own rate, from 0 again at each step)
                    etaEstimator.updateSeconds(status.stepId.ifBlank { status.phase }, status.done.toLong(), status.total.toLong(), nowMs) ?: -1L
                } else {
                    if (status.total <= 0) {
                        etaEstimator.reset()
                    }
                    -1L
                }
                val progressAdvanced = status.updatedMs > lastUpdatedMs ||
                    status.done != lastDone ||
                    status.total != lastTotal ||
                    status.phase != lastPhase
                val quietTickNeeded = !paused &&
                    (nowMs - lastProgressWallMs) >= QUIET_INDICATOR_THRESHOLD_MS &&
                    (nowMs - lastQuietBroadcastMs) >= 15_000L
                val changed = progressAdvanced || etaSeconds != lastEtaSeconds || quietTickNeeded
                if (changed) {
                    if (progressAdvanced) {
                        lastUpdatedMs = status.updatedMs.coerceAtLeast(lastUpdatedMs)
                        lastDone = status.done
                        lastTotal = status.total
                        lastPhase = status.phase
                        lastProgressWallMs = nowMs
                        stallWatchdog.recordProgress(nowMs)
                    } else if (quietTickNeeded) {
                        lastQuietBroadcastMs = nowMs
                    }
                    lastEtaSeconds = etaSeconds

                    if (!paused) {
                        val mappedPhase = mapEnginePhase(status.phase)
                        val pct = if (status.total > 0) {
                            ((status.done.toLong() * 100L) / status.total.toLong()).toInt().coerceIn(0, 100)
                        } else if (status.phase == "done") {
                            100
                        } else {
                            0
                        }
                        val detail = formatShaderProgressLine(this@PrepareJobService, status, etaSeconds)
                        val prev = _state.value
                        val next = prev.copy(
                            phase = if (status.phase == "done") PrepareCoordinator.State.COMPLETE else PrepareCoordinator.State.PRECOMPILING,
                            percentComplete = pct,
                            etaSeconds = etaSeconds,
                            statusMessage = detail,
                            shaderPhase = mappedPhase,
                            shaderProgramsCompleted = status.done,
                            shaderProgramsTotal = status.total,
                            stepIdx = status.stepIdx,
                            stepTotal = status.stepTotal,
                            done = status.done,
                            total = status.total,
                            unit = status.unit,
                            phaseName = status.phase,
                            jobKind = JobKind.SHADERS,
                        )
                        _state.value = next
                        publishPersistedState(
                            dataDir,
                            PersistedJobState(
                                status = JobStatus.RUNNING,
                                jobKind = JobKind.SHADERS,
                                phase = next.phase.name,
                                percent = next.percentComplete,
                                detail = next.statusMessage,
                                gfxBuilt = status.gfxBuilt,
                                csBuilt = status.csBuilt,
                                failedCount = status.failedCount,
                                updatedAtMs = nowMs,
                                lastProgressUpdatedMs = lastProgressWallMs,
                                pid = Process.myPid(),
                                isResuming = next.isResuming,
                                shaderPhase = next.shaderPhase?.name,
                                programsCompleted = status.done,
                                programsTotal = status.total,
                                stepIdx = status.stepIdx,
                                stepTotal = status.stepTotal,
                                done = status.done,
                                total = status.total,
                                unit = status.unit,
                                etaSeconds = etaSeconds,
                                phaseName = status.phase,
                                stepId = status.stepId,
                                overallEtaSeconds = PrepareSteps.overallEtaSeconds(dataDir, status.stepId, etaSeconds),
                            ),
                        )
                    }
                }
            }

            if (stallWatchdog.evaluate(nowMs = nowMs, isPaused = paused)) {
                val prev = _state.value
                val interruptedDetail = getString(R.string.preplay_status_interrupted)
                val timeoutMsg = getString(R.string.preplay_err_timeout)
                _state.value = prev.copy(
                    phase = PrepareCoordinator.State.PAUSED_USER,
                    statusMessage = interruptedDetail,
                )
                publishPersistedState(
                    dataDir,
                    PersistedJobState(
                        status = JobStatus.INTERRUPTED,
                        jobKind = JobKind.SHADERS,
                        phase = PrepareCoordinator.State.PAUSED_USER.name,
                        percent = prev.percentComplete,
                        detail = interruptedDetail,
                        errorMessage = timeoutMsg,
                        technicalDetail = "No progress reported for 10 minutes (pid=${Process.myPid()})",
                        updatedAtMs = nowMs,
                        lastProgressUpdatedMs = lastProgressWallMs,
                        pid = Process.myPid(),
                        isResuming = prev.isResuming,
                        shaderPhase = prev.shaderPhase?.name,
                        programsCompleted = prev.shaderProgramsCompleted,
                        programsTotal = prev.shaderProgramsTotal,
                        stepIdx = prev.stepIdx,
                        stepTotal = prev.stepTotal,
                        done = prev.done,
                        total = prev.total,
                        unit = prev.unit,
                        etaSeconds = -1L,
                        phaseName = prev.phaseName,
                    ),
                    forceNotify = false,
                )
                cancelPrepareNotification(this@PrepareJobService)
                releaseWakeLock()
                ServiceCompat.stopForeground(this@PrepareJobService, ServiceCompat.STOP_FOREGROUND_REMOVE)
                stopSelf()
                if (nativeRunning.get() && isRunningInPrepareProcess()) {
                    Process.killProcess(Process.myPid())
                }
                return
            }
        }
    }

    private fun resolveDataDir(intent: Intent?): File {
        val explicit = intent?.getStringExtra(EXTRA_DATA_DIR)?.takeIf { it.isNotBlank() }
        return if (explicit != null) File(explicit) else (getExternalFilesDir(null) ?: filesDir)
    }

    private fun resolveDriverName(intent: Intent?): String {
        val fromIntent = intent?.getStringExtra(EXTRA_DRIVER_NAME)?.takeIf { it.isNotBlank() }
        if (fromIntent != null) return fromIntent
        return runCatching {
            ShaderCacheManager.resolveActiveDriver(ClaysongSettingsStore(this).customTurnipDriverPath)
        }.getOrDefault(ShaderCacheManager.DEFAULT_BUNDLED_DRIVER)
    }

    private fun writePauseFlag(dataDir: File, paused: Boolean) {
        setPauseFlag(dataDir, paused)
    }

    private fun registerThermalListener() {
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
        val listener = PowerManager.OnThermalStatusChangedListener { status ->
            val dataDir = resolveDataDir(null)
            handleThermalStatusChange(
                status = status,
                dataDir = dataDir,
                onStateChanged = { updatedState ->
                    publishPersistedState(dataDir, updatedState, forceNotify = true)
                },
                onResumed = {
                    stallWatchdog.onResume()
                },
            )
        }
        thermalListener = listener
        runCatching { pm.addThermalStatusListener(listener) }
    }

    private fun acquireWakeLock() {
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
        if (wakeLock == null) {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Claysong:PrepareJob").apply {
                setReferenceCounted(false)
            }
        }
        runCatching {
            if (wakeLock?.isHeld == false) {
                wakeLock?.acquire(TimeUnit.HOURS.toMillis(12))
            }
        }
    }

    private fun releaseWakeLock() {
        runCatching { if (wakeLock?.isHeld == true) wakeLock?.release() }
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.build_channel),
                NotificationManager.IMPORTANCE_LOW
            )
            nm.createNotificationChannel(channel)
        }
    }

    private fun startForegroundCompat(
        title: String,
        text: String,
        percent: Int,
        indeterminate: Boolean,
        appendPercent: Boolean = true,
    ) {
        ensureNotificationChannel()
        val fgsType = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            buildProgressNotification(title, text, percent, indeterminate, appendPercent),
            fgsType,
        )
        lastNotifyMs = System.currentTimeMillis()
    }

    private fun openObserverPendingIntent(): PendingIntent =
        createOpenHomePendingIntent(this)

    private fun cancelPendingIntent(): PendingIntent {
        val cancelIntent = Intent(this, PrepareJobService::class.java).setAction(ACTION_CANCEL)
        return PendingIntent.getService(
            this,
            1,
            cancelIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }

    private fun buildProgressNotification(
        title: String,
        text: String,
        percent: Int,
        indeterminate: Boolean,
        appendPercent: Boolean = true,
    ): Notification {
        ensureNotificationChannel()
        val clampedPct = percent.coerceIn(0, 100)
        val contentText = if (appendPercent && !indeterminate && clampedPct > 0) {
            getString(R.string.shader_notif_progress, text, clampedPct)
        } else {
            text
        }
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_auto_awesome_rounded)
            .setContentTitle(title)
            .setContentText(contentText)
            .setStyle(NotificationCompat.BigTextStyle().bigText(contentText))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setProgress(100, clampedPct, indeterminate)
            .setContentIntent(openObserverPendingIntent())
            .addAction(0, getString(R.string.action_cancel), cancelPendingIntent())
            .build()
    }

    private fun notifyEnd(endStatus: JobStatus, summaryText: String) {
        ensureNotificationChannel()
        val title = if (endStatus == JobStatus.COMPLETED) {
            getString(R.string.shader_notif_done_title)
        } else {
            getString(R.string.shader_notif_failed_title)
        }
        val body = if (endStatus == JobStatus.COMPLETED) {
            getString(R.string.shader_notif_done_body)
        } else {
            summaryText.ifBlank { getString(R.string.preplay_status_halted) }
        }
        val notification = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_auto_awesome_rounded)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .setContentIntent(openObserverPendingIntent())
            .build()
        runCatching {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            nm?.notify(NOTIFICATION_ID + 1, notification)
        }
    }

    private fun publishPersistedState(
        dataDir: File,
        state: PersistedJobState,
        forceNotify: Boolean = false,
    ) {
        runCatching { writePersistedState(dataDir, state) }
            .onFailure { Log.e("Claysong", "prepare_job_state.json could not be written: $it", it) }
        val broadcast = Intent(ACTION_PREPARE_STATE_CHANGED).apply {
            setPackage(packageName)
            putExtra(EXTRA_JOB_STATE_JSON, state.toJson().toString())
        }
        runCatching { sendBroadcast(broadcast) }

        val now = System.currentTimeMillis()
        if (state.status.isActive || state.status.isPaused) {
            if (forceNotify || now - lastNotifyMs >= NOTIFY_THROTTLE_MS) {
                lastNotifyMs = now
                val title = if (state.jobKind == JobKind.SHADERS) {
                    getString(R.string.shader_notif_title)
                } else {
                    getString(R.string.build_notif_title)
                }
                val isShaders = state.jobKind == JobKind.SHADERS
                val useStructuredProgress = isShaders || state.done > 0 || state.total > 0 || state.phaseName.isNotBlank()
                val text = when (state.status) {
                    JobStatus.PAUSED_THERMAL -> getString(R.string.shader_notif_paused_thermal)
                    JobStatus.PAUSED_USER -> getString(R.string.preplay_status_paused_user)
                    else -> if (useStructuredProgress) {
                        if (state.unit == "permille" && state.done == 0 && state.detail.isNotBlank()) {
                            "${localizedPhaseLabel(this, state.phaseName)} (${state.detail.substringAfter('(', "").substringBefore(')', "0s")})"
                        } else if (state.done > 0 || state.total > 0) {
                            formatShaderProgressLine(
                                context = this,
                                phaseName = state.phaseName,
                                done = state.done,
                                total = state.total,
                                unit = state.unit,
                                etaSeconds = state.etaSeconds,
                                error = state.errorMessage.takeIf { it.isNotBlank() },
                            )
                        } else if (state.phaseName.isNotBlank()) {
                            localizedPhaseLabel(this, state.phaseName)
                        } else {
                            state.detail.ifBlank { getString(R.string.prepare_upfront_expectation) }
                        }
                    } else {
                        state.detail.ifBlank { getString(R.string.shader_status_starting) }
                    }
                }
                // (the percent is the current step's: name the step out of the whole prepare's seven)
                val stepAt = PrepareSteps.currentIndex(state)
                val notifText = if (stepAt >= 0 && state.status == JobStatus.RUNNING) {
                    getString(R.string.prepare_step_counter, stepAt + 1, PrepareSteps.IDS.size) + " · " + text
                } else {
                    text
                }
                val indeterminate = if (useStructuredProgress) {
                    state.status == JobStatus.RUNNING && (state.total <= 0 || (state.unit == "permille" && state.done == 0))
                } else {
                    state.status == JobStatus.RUNNING && state.percent <= 0
                }
                val notifPct = if (useStructuredProgress && state.total > 0) {
                    ((state.done.toLong() * 100L) / state.total.toLong()).toInt().coerceIn(0, 100)
                } else {
                    state.percent.coerceIn(0, 100)
                }
                runCatching {
                    val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                    nm?.notify(
                        NOTIFICATION_ID,
                        buildProgressNotification(
                            title = title,
                            text = notifText,
                            percent = notifPct,
                            indeterminate = indeterminate,
                            appendPercent = !useStructuredProgress,
                        ),
                    )
                }
            }
        }
    }

    private fun isRunningInPrepareProcess(): Boolean {
        val am = getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return false
        val myPid = Process.myPid()
        return am.runningAppProcesses.orEmpty().any { it.pid == myPid && it.processName.endsWith(":prepare") }
    }

    override fun onDestroy() {
        thermalListener?.let { listener ->
            val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
            runCatching { pm?.removeThermalStatusListener(listener) }
        }
        monitorJob?.cancel()
        monitorJob = null
        releaseWakeLock()
        serviceScope.cancel()
        super.onDestroy()
    }

    companion object {
        const val ACTION_START = "io.github.claysong.android.prepare.START"
        const val ACTION_START_SHADERS = "io.github.claysong.action.START_SHADERS"
        const val ACTION_PAUSE = "io.github.claysong.android.prepare.PAUSE"
        const val ACTION_RESUME = "io.github.claysong.android.prepare.RESUME"
        const val ACTION_CANCEL = "io.github.claysong.android.prepare.CANCEL"
        const val ACTION_PREPARE_STATE_CHANGED = "io.github.claysong.android.prepare.STATE_CHANGED"
        const val EXTRA_DUMP_PATH = "extra_dump_path"
        const val EXTRA_DRIVER_NAME = "extra_driver_name"
        const val EXTRA_DATA_DIR = "extra_data_dir"
        const val EXTRA_JOB_STATE_JSON = "extra_job_state_json"
        const val EXTRA_SIMULATE_LOW_STORAGE = "extra_simulate_low_storage"
        const val MIN_SHADER_PREPARE_FREE_BYTES = 512L * 1024L * 1024L
        /**
         * Free storage the seed and the shader prepare need with the game installed: measured on a test phone:
         * 3.06 GB from the installed pack to the prepare's end (its lowest free point), less
         * the 0.2 GB program copy the engine no longer writes on Android and the 0.57 GB seed it lets go before the driver's
         * cache step: ~2.29 GB, plus a 0.6 GB margin (a run that keeps the seed, cut short by the memory floor: ~2.86 GB).
         * At most GameBuild.MIN_FREE_BYTES less what the build keeps (~0.63 GB), so a build that passed its check passes this.
         */
        const val MIN_SEED_BUILD_FREE_BYTES = 2_900_000_000L

        /**
         * The seed left after a prepare verified ready (the engine lets it go once the translation is recorded; a run that
         * kept it, such as a resume that rebuilt it, leaves it here): removed, as Settings' "Reclaim seed storage" does.
         * A later prepare for another key builds it again from the game's files (Setup's build step).
         */
        internal fun reclaimSeedAfterVerifiedPrepare(dataDir: File) {
            val freed = runCatching { ShaderCacheManager.reclaimShaderSeedIfPrepared(dataDir) }.getOrDefault(0L)
            if (freed > 0L) runCatching { Log.i("Claysong", "prepare verified: shader seed removed (${freed / 1_000_000L} MB)") }
        }

        /** What this preparation already wrote (the seed, `<dataDir>/cache`, the driver's cache): counted toward the need. */
        fun preparedBytes(dataDir: File, internalFilesDir: File?): Long {
            val seedDir = resolveSeedGameFolder(dataDir)
            return File(seedDir, ShaderCacheManager.SHADER_SEED_FILENAME).length() +
                File(seedDir, ShaderCacheManager.ROMFS_INDEX_FILENAME).length() +
                GameBuild.bytesIn(File(dataDir, ShaderCacheManager.CACHE_DIRNAME)) +
                GameBuild.bytesIn(internalFilesDir?.let { File(it, ShaderCacheManager.MESA_CACHE_DIRNAME) })
        }
        const val SEED_BUILD_PROGRESS_FILENAME = "build_seed_progress.json"
        const val CHANNEL_ID = "claysong_prepare_channel"
        const val NOTIFICATION_ID = 4201
        const val JOB_STATE_FILENAME = "prepare_job_state.json"
        const val LOG_FILENAME = "claysong.log"
        const val NO_PROGRESS_TIMEOUT_MS = 10L * 60L * 1000L
        const val QUIET_INDICATOR_THRESHOLD_MS = 60L * 1000L
        private const val NOTIFY_THROTTLE_MS = 1_000L
        private const val MONITOR_POLL_INTERVAL_MS = 1_000L

        fun buildOpenHomeIntent(context: Context): Intent =
            Intent(context, MainLauncherActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            }

        fun createOpenHomePendingIntent(context: Context): PendingIntent =
            PendingIntent.getActivity(
                context,
                0,
                buildOpenHomeIntent(context),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )

        fun cancelPrepareNotification(context: Context) {
            runCatching { NotificationManagerCompat.from(context).cancel(NOTIFICATION_ID) }
        }

        const val COLD_BUILD_ESTIMATE_SECONDS = 9000L // ~2.5 h on 8 Elite
        const val WARM_CACHE_ESTIMATE_SECONDS = 420L  // ~7 min from restored build_cache
        const val SHADER_PRECOMPILE_ESTIMATE_SECONDS = 120L // ~2 min multi-threaded headless compile
        const val REASON_SHADER_HOOK_PENDING =
            "Waiting for engine headless pre-compile hook (REQ-14); shaders will pre-compile on first launch"

        @Volatile
        var activeBackend: PrepareBuilderBackend = NativePrepareBuilderBackend

        @Volatile
        var activeShaderRunner: ShaderPrecompileRunner =
            ShaderPrecompileRunner { requestJsonPath -> EngineApiBridge.runHeadlessShaderPrecompile(requestJsonPath) }

        private val _state = MutableStateFlow(JobSnapshot())
        val state: StateFlow<JobSnapshot> = _state.asStateFlow()

        private val uiOverlayEtaLock = Any()
        private val uiOverlayEtaEstimator = PrepareEtaEstimator()

        fun startShaderPrecompile(
            context: Context,
            driverName: String = ShaderCacheManager.DEFAULT_BUNDLED_DRIVER,
            dataDir: File? = null,
            simulateLowStorage: Boolean = false,
        ): Throwable? {
            val intent = Intent(context, PrepareJobService::class.java).apply {
                action = ACTION_START_SHADERS
                putExtra(EXTRA_DRIVER_NAME, driverName)
                dataDir?.let { putExtra(EXTRA_DATA_DIR, it.absolutePath) }
                if (simulateLowStorage && BuildConfig.DEBUG) {
                    putExtra(EXTRA_SIMULATE_LOW_STORAGE, true)
                }
            }
            return startForegroundSafely(context, intent)
        }

        /**
         * Starts the foreground prepare service; returns the error instead of throwing when Android refuses the start
         * (ForegroundServiceStartNotAllowedException from the background on Android 12+, SecurityException, a dead
         * system service). The caller shows preplay_err_start_process.
         */
        internal fun startForegroundSafely(context: Context, intent: Intent): Throwable? =
            runCatching { ContextCompat.startForegroundService(context, intent) }
                .exceptionOrNull()
                ?.also { Log.e("Claysong", "prepare service could not be started (${intent.action}): $it", it) }

        fun pause(context: Context, dataDir: File? = null) {
            val intent = Intent(context, PrepareJobService::class.java).apply {
                action = ACTION_PAUSE
                dataDir?.let { putExtra(EXTRA_DATA_DIR, it.absolutePath) }
            }
            runCatching { context.startService(intent) }
                .onFailure { Log.e("Claysong", "prepare pause could not be sent: $it", it) }
        }

        fun resume(
            context: Context,
            driverName: String = ShaderCacheManager.DEFAULT_BUNDLED_DRIVER,
            dumpPath: String = "",
            dataDir: File? = null,
        ): Throwable? {
            val intent = Intent(context, PrepareJobService::class.java).apply {
                action = ACTION_RESUME
                putExtra(EXTRA_DRIVER_NAME, driverName)
                if (dumpPath.isNotBlank()) putExtra(EXTRA_DUMP_PATH, dumpPath)
                dataDir?.let { putExtra(EXTRA_DATA_DIR, it.absolutePath) }
            }
            return startForegroundSafely(context, intent)
        }

        fun cancel(context: Context, dataDir: File? = null) {
            val intent = Intent(context, PrepareJobService::class.java).apply {
                action = ACTION_CANCEL
                dataDir?.let { putExtra(EXTRA_DATA_DIR, it.absolutePath) }
            }
            runCatching { context.startService(intent) }
                .onFailure { Log.e("Claysong", "prepare cancel could not be sent: $it", it) }
        }

        fun pauseFlagFile(dataDir: File): File =
            File(File(dataDir, ShaderCacheManager.CACHE_DIRNAME), ShaderCacheManager.PREPARE_PAUSE_FLAG_FILENAME)

        fun cancelFlagFile(dataDir: File): File =
            File(File(dataDir, ShaderCacheManager.CACHE_DIRNAME), ShaderCacheManager.PREPARE_CANCEL_FLAG_FILENAME)

        fun setPauseFlag(dataDir: File, paused: Boolean) {
            val flag = pauseFlagFile(dataDir)
            flag.parentFile?.mkdirs()
            if (paused) {
                writeFlagAtomic(flag)
            } else {
                runCatching { if (flag.exists()) flag.delete() }
            }
        }

        fun isPauseFlagSet(dataDir: File): Boolean = pauseFlagFile(dataDir).exists()

        /**
         * The engine's adaptive prepare pool reads PowerManager's thermal status from this file every 500 ms
         * (RX_VK_PREPARE_THERMAL_FILE, gpu/vk/vk_draw.cpp prepare_thermal_status): moderate stops it adding workers, severe
         * parks one. Without it the engine reads /sys thermal zones, which an app often may not, and sees "cool".
         */
        fun thermalStatusFile(dataDir: File): File =
            File(File(dataDir, ShaderCacheManager.CACHE_DIRNAME), "prepare_thermal.txt")

        fun writeThermalStatus(dataDir: File, status: Int) {
            runCatching {
                val f = thermalStatusFile(dataDir)
                f.parentFile?.mkdirs()
                val tmp = File(f.parentFile, f.name + ".tmp")
                tmp.writeText(status.toString(), Charsets.UTF_8)
                if (!tmp.renameTo(f)) f.writeText(status.toString(), Charsets.UTF_8)
            }
        }

        fun setCancelFlag(dataDir: File, cancelled: Boolean) {
            val flag = cancelFlagFile(dataDir)
            flag.parentFile?.mkdirs()
            if (cancelled) {
                writeFlagAtomic(flag)
            } else {
                runCatching { if (flag.exists()) flag.delete() }
            }
        }

        fun isCancelFlagSet(dataDir: File): Boolean = cancelFlagFile(dataDir).exists()

        private fun writeFlagAtomic(flag: File) {
            runCatching {
                val tmp = File(flag.parentFile, "${flag.name}.tmp")
                tmp.writeText("1", Charsets.UTF_8)
                try {
                    Files.move(
                        tmp.toPath(),
                        flag.toPath(),
                        StandardCopyOption.REPLACE_EXISTING,
                        StandardCopyOption.ATOMIC_MOVE,
                    )
                } catch (_: Exception) {
                    if (!tmp.renameTo(flag)) {
                        tmp.copyTo(flag, overwrite = true)
                        tmp.delete()
                    }
                }
            }
        }

        internal fun mapEnginePhase(phase: String): ShaderPreparePhase = when (phase.lowercase()) {
            "scanning", "predicting" -> ShaderPreparePhase.COMPUTE_VARIANTS
            "translating" -> ShaderPreparePhase.GRAPHICS_SHADERS
            "precompiling", "recording", "finalizing" -> ShaderPreparePhase.PIPELINE_PRECOMPILE
            "done" -> ShaderPreparePhase.COMPLETE
            else -> ShaderPreparePhase.COMPUTE_VARIANTS
        }

        fun localizedPhaseLabel(context: Context, phase: String): String = when (phase.lowercase()) {
            "reading_game", "index", "seed", "write" -> context.getString(R.string.prepare_phase_reading_game)
            "exefs", "image", "lift", "compile", "c", "linking" -> context.getString(R.string.prepare_step_game)
            "scanning" -> context.getString(R.string.prepare_phase_scanning)
            "translating" -> context.getString(R.string.prepare_phase_translating)
            "predicting" -> context.getString(R.string.prepare_phase_predicting)
            "precompiling", "recording" -> context.getString(R.string.prepare_phase_precompiling)
            "finalizing" -> context.getString(R.string.prepare_phase_finalizing)
            else -> context.getString(R.string.prepare_phase_preparing)
        }

        fun formatSeedBuildErrorMessage(
            context: Context,
            failed: PrepareBuilderBackend.BuildResult.Failed,
        ): String = when (failed.errorCode) {
            NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE -> {
                val bytes = failed.missingBytes.coerceAtLeast(1L)
                val formatted = android.text.format.Formatter.formatShortFileSize(context, bytes)
                context.getString(R.string.prepare_build_err_space, formatted)
            }
            GameBuild.ERROR_CODE_DUMP -> context.getString(R.string.prepare_build_err_dump)
            GameBuild.ERROR_CODE_TOOLCHAIN -> context.getString(R.string.prepare_build_err_toolchain)
            GameBuild.ERROR_CODE_KILLED -> context.getString(R.string.prepare_build_err_killed)
            else -> context.getString(R.string.home_note_failed)
        }

        fun formatEtaRemaining(context: Context, etaSeconds: Long): String {
            if (etaSeconds < 60L) {
                return context.getString(R.string.prepare_eta_under_min)
            }
            val totalMinutes = ((etaSeconds + 30L) / 60L).coerceAtLeast(1L)
            return if (totalMinutes >= 60L) {
                val hours = (totalMinutes / 60L).toInt()
                val mins = (totalMinutes % 60L).toInt()
                context.getString(R.string.prepare_eta_hours_mins, hours, mins)
            } else {
                context.getString(R.string.prepare_eta_mins, totalMinutes.toInt())
            }
        }

        fun formatShaderProgressLine(
            context: Context,
            status: ShaderCacheManager.PrepareStatusSnapshot,
            etaSeconds: Long = -1L,
        ): String = formatShaderProgressLine(
            context = context,
            phaseName = status.phase,
            done = status.done,
            total = status.total,
            unit = status.unit,
            etaSeconds = etaSeconds,
            error = status.error,
        )

        fun formatShaderProgressLine(
            context: Context,
            phaseName: String,
            done: Int,
            total: Int,
            unit: String = "",
            etaSeconds: Long = -1L,
            error: String? = null,
            label: String = localizedPhaseLabel(context, phaseName),
        ): String {
            when (phaseName.lowercase()) {
                "paused" -> return context.getString(R.string.preplay_status_paused_user)
                "done" -> return context.getString(R.string.preplay_status_ready)
                "cancelled" -> return context.getString(R.string.preplay_status_halted)
                "error" -> return error?.takeIf { it.isNotBlank() } ?: context.getString(R.string.preplay_status_halted)
            }
            val safeDone = done.coerceAtLeast(0)
            val safeTotal = total.coerceAtLeast(0)
            if (safeDone == 0 && safeTotal == 0) {
                return context.getString(R.string.prepare_upfront_expectation)
            }
            val nf = NumberFormat.getIntegerInstance()
            val phaseLabel = label
            if (safeTotal <= 0) {
                return context.getString(R.string.prepare_progress_found, phaseLabel, nf.format(safeDone))
            }
            val pct = ((safeDone.toLong() * 100L) / safeTotal.toLong()).toInt().coerceIn(0, 100)
            val doneStr = nf.format(safeDone)
            val totalStr = nf.format(safeTotal)
            return if (etaSeconds >= 0L) {
                context.getString(
                    R.string.prepare_progress_counted_eta,
                    phaseLabel,
                    doneStr,
                    totalStr,
                    pct,
                    formatEtaRemaining(context, etaSeconds),
                )
            } else {
                context.getString(
                    R.string.prepare_progress_counted,
                    phaseLabel,
                    doneStr,
                    totalStr,
                    pct,
                )
            }
        }

        fun formatHomePreparingLine(context: Context, jobState: PersistedJobState?): String {
            if (jobState != null && (jobState.jobKind == JobKind.SHADERS || jobState.phase == PrepareCoordinator.State.PRECOMPILING.name)) {
                val safeDone = jobState.done.coerceAtLeast(0)
                val safeTotal = jobState.total.coerceAtLeast(0)
                if (safeTotal > 0) {
                    val nf = NumberFormat.getIntegerInstance()
                    val phaseLabel = localizedPhaseLabel(context, jobState.phaseName)
                    val doneStr = nf.format(safeDone)
                    val totalStr = nf.format(safeTotal)
                    return if (jobState.etaSeconds >= 0L) {
                        context.getString(
                            R.string.prepare_progress_home_counted_eta,
                            phaseLabel,
                            doneStr,
                            totalStr,
                            formatEtaRemaining(context, jobState.etaSeconds),
                        )
                    } else {
                        context.getString(
                            R.string.prepare_progress_home_counted,
                            phaseLabel,
                            doneStr,
                            totalStr,
                        )
                    }
                }
                if (safeDone > 0) {
                    val nf = NumberFormat.getIntegerInstance()
                    val phaseLabel = localizedPhaseLabel(context, jobState.phaseName)
                    return context.getString(R.string.prepare_progress_found, phaseLabel, nf.format(safeDone))
                }
            }
            return jobState?.detail?.takeIf { it.isNotBlank() }
                ?: context.getString(R.string.prepare_upfront_expectation)
        }

        internal fun formatStatusDetail(status: ShaderCacheManager.PrepareStatusSnapshot): String {
            val nf = NumberFormat.getIntegerInstance()
            val phaseLabel = when (status.phase.lowercase()) {
                "scanning" -> "Scanning shaders"
                "translating" -> "Translating programs"
                "predicting" -> "Predicting pipelines"
                "precompiling", "recording" -> "Building pipelines"
                "finalizing" -> "Finalizing cache"
                "paused" -> return "Paused"
                "done" -> return "Shader preparation complete"
                "cancelled" -> return "Shader preparation cancelled"
                "error" -> return status.error?.takeIf { it.isNotBlank() } ?: "Shader preparation failed"
                else -> "Preparing shaders"
            }
            return when {
                status.total > 0 -> {
                    val pct = ((status.done.toLong() * 100L) / status.total.toLong()).toInt().coerceIn(0, 100)
                    "$phaseLabel ${nf.format(status.done)} / ${nf.format(status.total)} ($pct%)"
                }
                status.done > 0 -> "$phaseLabel... ${nf.format(status.done)} found"
                else -> phaseLabel
            }
        }

        /**
         * Atomically writes `<dataDir>/prepare_job_state.json`.
         */
        fun writePersistedState(dataDir: File, jobState: PersistedJobState): File {
            dataDir.mkdirs()
            val target = File(dataDir, JOB_STATE_FILENAME)
            val tmp = File(dataDir, "$JOB_STATE_FILENAME.tmp")
            tmp.writeText(jobState.toJson().toString(2), Charsets.UTF_8)
            try {
                Files.move(
                    tmp.toPath(),
                    target.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                    StandardCopyOption.ATOMIC_MOVE,
                )
            } catch (_: Exception) {
                if (!tmp.renameTo(target)) {
                    tmp.copyTo(target, overwrite = true)
                    tmp.delete()
                }
            }
            return target
        }

        /**
         * Reads `<dataDir>/prepare_job_state.json`, returning `null` if absent or unreadable.
         */
        fun readPersistedState(dataDir: File): PersistedJobState? {
            val file = File(dataDir, JOB_STATE_FILENAME)
            if (!file.isFile) return null
            return runCatching {
                PersistedJobState.fromJson(JSONObject(file.readText(Charsets.UTF_8)))
            }.onFailure { Log.e("Claysong", "unreadable $JOB_STATE_FILENAME: $it", it) }.getOrNull()
        }

        /**
         * Reconciles persisted job state against `:prepare` process liveness, `<cache_dir>/prepare_status.json`,
         * the 10-minute no-progress watchdog (Rule 3), and the 0-programs/0-pipelines check (Rule 4).
         *
         * Called periodically (every 2 s) from `MainLauncherActivity` while an active/paused prepare state is shown
         * and on startup/resume via [restoreIfInterrupted]. Never leaves `RUNNING` with a dead `:prepare` PID.
         */
        fun reconcileLivenessAndState(
            context: Context,
            dataDir: File,
            internalFilesDir: File = context.filesDir,
            envFile: File = File(dataDir, EngineConfigWriter.ENV_FILENAME),
            nowMs: Long = System.currentTimeMillis(),
            isPidAliveOverride: ((Int) -> Boolean)? = null,
            killPidOverride: ((Int) -> Unit)? = null,
        ): PersistedJobState? {
            val current = readPersistedState(dataDir) ?: return null
            if (!current.status.isActive && !current.status.isPaused) {
                return current
            }
            val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME)
            val status = ShaderCacheManager.readPrepareStatus(cacheDir)
            val alive = isPidAliveOverride?.invoke(current.pid) ?: isPreparePidAlive(context, current.pid)
            if (alive) {
                // Rule 3: 10-minute no-progress watchdog while RUNNING (thermal/user pause is immune).
                if (current.status == JobStatus.RUNNING && !isPauseFlagSet(dataDir)) {
                    var lastProgressMs = current.effectiveLastProgressMs()
                    if (status != null && status.schema == ShaderCacheManager.PREPARE_STATUS_SCHEMA) {
                        val statusUpdated = status.updatedMs
                        if (statusUpdated > 0L && statusUpdated <= nowMs + 60_000L) {
                            lastProgressMs = maxOf(lastProgressMs, statusUpdated)
                        }
                    }
                    if (lastProgressMs > 0L && (nowMs - lastProgressMs) >= NO_PROGRESS_TIMEOUT_MS) {
                        if (current.pid > 0) {
                            if (killPidOverride != null) {
                                killPidOverride(current.pid)
                            } else {
                                runCatching { Process.killProcess(current.pid) }
                            }
                        }
                        cancelPrepareNotification(context)
                        val interrupted = current.copy(
                            status = JobStatus.INTERRUPTED,
                            detail = context.getString(R.string.preplay_status_interrupted),
                            errorMessage = context.getString(R.string.preplay_err_timeout),
                            technicalDetail = "No progress reported for 10 minutes (pid=${current.pid})",
                            updatedAtMs = nowMs,
                            lastProgressUpdatedMs = lastProgressMs,
                        )
                        writePersistedState(dataDir, interrupted)
                        return interrupted
                    }
                    // Belt-and-suspenders: while :prepare is alive in PRECOMPILING, also read
                    // <cache_dir>/prepare_status.json directly so the UI reflects live progress + ETA
                    // even if a broadcast was dropped or prepare_job_state.json lags behind.
                    if (
                        current.phase == PrepareCoordinator.State.PRECOMPILING.name &&
                        status != null &&
                        status.schema == ShaderCacheManager.PREPARE_STATUS_SCHEMA &&
                        status.phase !in setOf("paused", "done", "cancelled", "error")
                    ) {
                        val statusUpdated = if (status.updatedMs in 1L..(nowMs + 60_000L)) status.updatedMs else 0L
                        val countsDiffer = status.phase != current.phaseName ||
                            status.done != current.done ||
                            status.total != current.total
                        if (countsDiffer || statusUpdated > current.effectiveLastProgressMs()) {
                            val etaSeconds = if (status.total > 0) {
                                // One source of truth: the service's own estimate (also in the notification)
                                // wins; this overlay estimate is only the fallback when the service has none.
                                val overlayEta = synchronized(uiOverlayEtaLock) {
                                    uiOverlayEtaEstimator.updateSeconds(
                                        status.stepId.ifBlank { status.phase },
                                        status.done.toLong(),
                                        status.total.toLong(),
                                        nowMs,
                                    )
                                }
                                current.etaSeconds.takeIf { it >= 0L && status.phase == current.phaseName && status.stepId == current.stepId }
                                    ?: overlayEta ?: -1L
                            } else {
                                synchronized(uiOverlayEtaLock) { uiOverlayEtaEstimator.reset() }
                                -1L
                            }
                            val pct = if (status.total > 0) {
                                ((status.done.toLong() * 100L) / status.total.toLong()).toInt().coerceIn(0, 100)
                            } else {
                                0
                            }
                            val effectiveProgressMs = maxOf(
                                current.effectiveLastProgressMs(),
                                statusUpdated,
                                if (countsDiffer) nowMs else 0L,
                            )
                            val mappedPhase = mapEnginePhase(status.phase)
                            val detail = formatShaderProgressLine(context, status, etaSeconds)
                            return current.copy(
                                jobKind = JobKind.SHADERS,
                                percent = pct,
                                detail = detail,
                                gfxBuilt = status.gfxBuilt,
                                csBuilt = status.csBuilt,
                                failedCount = status.failedCount,
                                updatedAtMs = maxOf(current.updatedAtMs, effectiveProgressMs),
                                lastProgressUpdatedMs = effectiveProgressMs,
                                shaderPhase = mappedPhase.name,
                                programsCompleted = status.done,
                                programsTotal = status.total,
                                stepIdx = status.stepIdx,
                                stepTotal = status.stepTotal,
                                done = status.done,
                                total = status.total,
                                unit = status.unit,
                                etaSeconds = etaSeconds,
                                phaseName = status.phase,
                                stepId = status.stepId,
                                overallEtaSeconds = PrepareSteps.overallEtaSeconds(dataDir, status.stepId, etaSeconds),
                            )
                        }
                    }
                }
                return current
            }

            // Rule 2: :prepare PID is NOT alive while persisted status is active/paused -> cancel stale notification
            // and ALWAYS reconcile against <cache_dir>/prepare_status.json FIRST (regardless of jobKind, phase, or done).
            cancelPrepareNotification(context)

            if (status != null && status.schema == ShaderCacheManager.PREPARE_STATUS_SCHEMA) {
                if (status.phase == "done" && status.rc == 0 && status.cutShort > 0) {
                    // (the memory floor cut steps short: resumable, never COMPLETED or FAILED)
                    val interrupted = current.copy(
                        status = JobStatus.INTERRUPTED,
                        detail = context.getString(R.string.preplay_status_cut_short),
                        errorMessage = "",
                        technicalDetail = "Cut short by low memory: ${status.cutShort} step(s), first ${status.cutShortStep}",
                        updatedAtMs = nowMs,
                        cutShort = status.cutShort,
                    )
                    writePersistedState(dataDir, interrupted)
                    return interrupted
                }
                if (status.phase == "done" && status.rc == 0) {
                    // Rule 4: 0 programs or 0 pipelines is ALWAYS FAILED, never COMPLETED/READY/INTERRUPTED.
                    val nothingPrepared = status.programsCount <= 0 || status.gfxBuilt <= 0 || status.csBuilt <= 0
                    if (nothingPrepared) {
                        val techDetail =
                            "Prepared ${status.programsCount} programs, ${status.gfxBuilt} graphics / ${status.csBuilt} compute pipelines (rc=${status.rc})"
                        val failed = current.copy(
                            status = JobStatus.FAILED,
                            phase = PrepareCoordinator.State.FAILED.name,
                            detail = context.getString(R.string.preplay_err_verify, techDetail),
                            gfxBuilt = status.gfxBuilt,
                            csBuilt = status.csBuilt,
                            failedCount = status.failedCount,
                            errorMessage = context.getString(R.string.home_note_failed),
                            technicalDetail = techDetail,
                            updatedAtMs = nowMs,
                        )
                        writePersistedState(dataDir, failed)
                        return failed
                    }
                    val verified = ShaderCacheManager.checkPrePlayReady(
                        dataDir = dataDir,
                        internalFilesDir = internalFilesDir,
                        envFile = envFile,
                        cacheDir = cacheDir,
                    )
                    if (!verified.ready) {
                        val techDetail = verified.reason
                        val failed = current.copy(
                            status = JobStatus.FAILED,
                            phase = PrepareCoordinator.State.FAILED.name,
                            detail = context.getString(R.string.preplay_err_verify, techDetail),
                            gfxBuilt = status.gfxBuilt,
                            csBuilt = status.csBuilt,
                            failedCount = status.failedCount,
                            errorMessage = context.getString(R.string.home_note_failed),
                            technicalDetail = techDetail,
                            updatedAtMs = nowMs,
                        )
                        writePersistedState(dataDir, failed)
                        return failed
                    }
                    if (status.cacheKey.isNotBlank()) {
                        ShaderCacheManager.pruneOldProgramCaches(cacheDir, status.cacheKey, verified.liveCacheKey)
                    }
                    reclaimSeedAfterVerifiedPrepare(dataDir)
                    val completed = current.copy(
                        status = JobStatus.COMPLETED,
                        phase = PrepareCoordinator.State.COMPLETE.name,
                        percent = 100,
                        detail = context.getString(R.string.preplay_status_ready),
                        gfxBuilt = status.gfxBuilt,
                        csBuilt = status.csBuilt,
                        failedCount = status.failedCount,
                        errorMessage = "",
                        technicalDetail = "",
                        updatedAtMs = nowMs,
                        shaderPhase = ShaderPreparePhase.COMPLETE.name,
                    )
                    writePersistedState(dataDir, completed)
                    return completed
                }
                if (status.phase == "error" || (status.phase == "done" && status.rc > 0)) {
                    val techDetail = status.error.orEmpty().ifBlank { "Shader preparation failed (rc=${status.rc})." }
                    val failed = current.copy(
                        status = JobStatus.FAILED,
                        phase = PrepareCoordinator.State.FAILED.name,
                        detail = techDetail,
                        gfxBuilt = status.gfxBuilt,
                        csBuilt = status.csBuilt,
                        failedCount = status.failedCount,
                        // (a cache written into a full storage: "free some space", Try again goes on)
                        errorMessage = context.getString(
                            if (io.github.claysong.android.DiskFull.text(status.error)) R.string.err_no_space else R.string.home_note_failed
                        ),
                        technicalDetail = techDetail,
                        updatedAtMs = nowMs,
                    )
                    writePersistedState(dataDir, failed)
                    return failed
                }
                if (status.phase == "cancelled" || status.rc == 2) {
                    val interrupted = current.copy(
                        status = JobStatus.INTERRUPTED,
                        detail = context.getString(R.string.preplay_status_interrupted),
                        errorMessage = "",
                        technicalDetail = "",
                        updatedAtMs = nowMs,
                    )
                    writePersistedState(dataDir, interrupted)
                    return interrupted
                }
            }

            if (current.jobKind == JobKind.SHADERS) {
                // Process died without writing done/cancelled/error!
                val hasPartialProgress = current.done > 0 || current.gfxBuilt > 0 || current.csBuilt > 0
                if (hasPartialProgress) {
                    val interrupted = current.copy(
                        status = JobStatus.INTERRUPTED,
                        detail = context.getString(R.string.preplay_status_interrupted),
                        errorMessage = "",
                        technicalDetail = "Prepare worker process (pid=${current.pid}) exited unexpectedly",
                        updatedAtMs = nowMs,
                    )
                    writePersistedState(dataDir, interrupted)
                    return interrupted
                }
                val diedMsg = context.getString(R.string.preplay_err_process_died)
                val failed = current.copy(
                    status = JobStatus.FAILED,
                    phase = PrepareCoordinator.State.FAILED.name,
                    detail = diedMsg,
                    errorMessage = diedMsg,
                    technicalDetail = "Prepare worker process (pid=${current.pid}) exited unexpectedly",
                    updatedAtMs = nowMs,
                )
                writePersistedState(dataDir, failed)
                return failed
            }

            val interrupted = current.copy(
                status = JobStatus.INTERRUPTED,
                detail = context.getString(R.string.preplay_status_interrupted),
                errorMessage = "",
                technicalDetail = "Prepare worker process (pid=${current.pid}) exited unexpectedly",
                updatedAtMs = nowMs,
            )
            writePersistedState(dataDir, interrupted)
            return interrupted
        }

        /**
         * Delegates to [reconcileLivenessAndState] for backward compatibility with existing callers/tests.
         */
        fun restoreIfInterrupted(
            context: Context,
            dataDir: File,
            isPidAliveOverride: ((Int) -> Boolean)? = null,
        ): PersistedJobState? = reconcileLivenessAndState(
            context = context,
            dataDir = dataDir,
            isPidAliveOverride = isPidAliveOverride,
        )

        private fun isPreparePidAlive(context: Context, pid: Int): Boolean {
            if (pid <= 0) return false
            val am = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
            return am?.runningAppProcesses.orEmpty().any { proc ->
                proc.pid == pid && proc.processName == "${context.packageName}:prepare"
            }
        }

        /**
         * Thermal throttle/pause/resume policy handler:
         * - `< THERMAL_STATUS_MODERATE` (`NONE`, `LIGHT`): `FULL_SPEED` (not paused).
         * - `THERMAL_STATUS_MODERATE`: `THROTTLE_HALF_CORES` (not paused).
         * - `THERMAL_STATUS_SEVERE`: `THROTTLE_TWO_WORKERS` (not paused).
         * - `>= THERMAL_STATUS_CRITICAL` (`CRITICAL`, `EMERGENCY`, `SHUTDOWN`): atomically writes `pause_flag_path`,
         *   pauses native prepare, transitions to `PAUSED_THERMAL`.
         * - `<= THERMAL_STATUS_SEVERE` while `PAUSED_THERMAL`: hysteresis auto-resume; deletes `pause_flag_path`,
         *   resumes native prepare with the appropriate worker tier, and transitions back to `RUNNING`.
         */
        fun handleThermalStatusChange(
            status: Int,
            dataDir: File,
            maxCores: Int = Runtime.getRuntime().availableProcessors().coerceAtLeast(2),
            onStateChanged: ((PersistedJobState) -> Unit)? = null,
            onResumed: (() -> Unit)? = null,
        ): JobSnapshot {
            val action = evaluateThermalStatus(status)
            val current = _state.value
            writeThermalStatus(dataDir, status)
            if (action == ThermalPolicyAction.PAUSE_FOR_HEAT) {
                setPauseFlag(dataDir, true)
                EngineApiBridge.setPrecompilePaused(true, dataDir)
                val updated = current.copy(
                    phase = PrepareCoordinator.State.PAUSED_THERMAL,
                    activeJobs = 0,
                    thermalAction = action,
                    statusMessage = "Paused for device heat (thermal status $status); will resume when cool."
                )
                _state.value = updated
                onStateChanged?.invoke(
                    PersistedJobState(
                        status = JobStatus.PAUSED_THERMAL,
                        jobKind = updated.jobKind,
                        phase = updated.phase.name,
                        percent = updated.percentComplete,
                        detail = updated.statusMessage,
                        updatedAtMs = System.currentTimeMillis(),
                        pid = Process.myPid(),
                        isResuming = updated.isResuming,
                        shaderPhase = updated.shaderPhase?.name,
                        programsCompleted = updated.shaderProgramsCompleted,
                        programsTotal = updated.shaderProgramsTotal,
                    )
                )
                return updated
            }
            val tierJobs = recommendedJobCount(maxCores, action, current.isCharging)
            if (status <= PowerManager.THERMAL_STATUS_SEVERE && current.phase == PrepareCoordinator.State.PAUSED_THERMAL) {
                setPauseFlag(dataDir, false)
                EngineApiBridge.setPrecompilePaused(false, dataDir)
                onResumed?.invoke()
                val resumedPhase = if (current.jobKind == JobKind.SHADERS) {
                    PrepareCoordinator.State.PRECOMPILING
                } else {
                    PrepareCoordinator.State.BUILDING
                }
                val updated = current.copy(
                    phase = resumedPhase,
                    activeJobs = tierJobs,
                    thermalAction = action,
                    statusMessage = "Device cooled down; resuming preparation.",
                )
                _state.value = updated
                onStateChanged?.invoke(
                    PersistedJobState(
                        status = JobStatus.RUNNING,
                        jobKind = updated.jobKind,
                        phase = updated.phase.name,
                        percent = updated.percentComplete,
                        detail = updated.statusMessage,
                        updatedAtMs = System.currentTimeMillis(),
                        pid = Process.myPid(),
                        isResuming = true,
                        shaderPhase = updated.shaderPhase?.name,
                        programsCompleted = updated.shaderProgramsCompleted,
                        programsTotal = updated.shaderProgramsTotal,
                    )
                )
                return updated
            }
            val updated = current.copy(
                activeJobs = tierJobs,
                thermalAction = action,
            )
            _state.value = updated
            return updated
        }

        /**
         * Synchronous orchestration entrypoint shared by the foreground Service and
         * end-to-end host tests. Writes `prepare_request.json` and `prepare_status.json`,
         * and seamlessly runs headless shader pre-compilation (REQ-14) as the final phase
         * once the game pack is ready.
         */
        fun resolveSeedGameFolder(dataDir: File): File =
            ShaderCacheManager.resolveGameFolder(dataDir)

        internal fun normalizeSeedPhase(rawPhase: String): String = when (rawPhase.trim().lowercase()) {
            "reading_game", "index", "indexing", "romfs", "romfs_index", "seed", "census", "write", "writing" -> "reading_game"
            "scanning" -> "scanning"
            "translating" -> "translating"
            "predicting" -> "predicting"
            "precompiling", "recording" -> "precompiling"
            "finalizing", "done" -> "finalizing"
            else -> "reading_game"
        }

        fun runPreparePipelineSync(
            dumpPath: String,
            dataDir: File,
            backend: PrepareBuilderBackend = activeBackend,
            isCharging: Boolean = false,
            maxCores: Int = Runtime.getRuntime().availableProcessors().coerceAtLeast(2),
            thermalStatusProvider: () -> Int = { PowerManager.THERMAL_STATUS_NONE },
            internalFilesDir: File = File(dataDir, "internal"),
            activeDriver: String = ShaderCacheManager.DEFAULT_BUNDLED_DRIVER,
            shaderRunner: ShaderPrecompileRunner = activeShaderRunner,
            totalRamBytes: Long = 0L,
            nativeLibDir: File? = null,
            context: Context? = null,
            simulateLowStorage: Boolean = false,
            availableBytesProvider: ((File) -> Long)? = null,
            progressPollIntervalMs: Long = 1_000L,
            errorMessageMapper: ((PrepareBuilderBackend.BuildResult.Failed) -> String)? = null,
            onPersistedState: ((PersistedJobState) -> Unit)? = null,
            onShaderPrecompileStarting: (() -> Unit)? = null,
            onShaderPrecompileFinished: (() -> Unit)? = null,
        ): PrepareBuilderBackend.BuildResult {
            if (dumpPath.isBlank()) {
                val reason = "No dump path provided."
                _state.value = JobSnapshot(
                    phase = PrepareCoordinator.State.FAILED,
                    statusMessage = reason,
                    jobKind = JobKind.PREPARE_PACK
                )
                return PrepareBuilderBackend.BuildResult.Failed(reason)
            }
            dataDir.mkdirs()
            val cacheDir = File(dataDir, "build_cache").apply { mkdirs() }
            val warmCache = (cacheDir.listFiles()?.any { it.name.endsWith(".obj") } == true)
            val estimatedTotalSeconds = if (warmCache) WARM_CACHE_ESTIMATE_SECONDS else COLD_BUILD_ESTIMATE_SECONDS
            val thermalAction = evaluateThermalStatus(thermalStatusProvider())
            val jobs = recommendedJobCount(maxCores, thermalAction, isCharging)

            val reqJson = JSONObject().apply {
                put("dump_path", dumpPath)
                put("out_pack_dir", File(dataDir, "pack").absolutePath)
                put("build_cache_dir", cacheDir.absolutePath)
                put("jobs", jobs)
                put("warm_cache", warmCache)
            }
            File(dataDir, "prepare_request.json").writeText(reqJson.toString(2), Charsets.UTF_8)

            _state.value = JobSnapshot(
                phase = PrepareCoordinator.State.VERIFYING,
                percentComplete = 5,
                etaSeconds = estimatedTotalSeconds,
                activeJobs = jobs,
                warmCacheHit = warmCache,
                isCharging = isCharging,
                thermalAction = thermalAction,
                statusMessage = if (warmCache) {
                    "Warm build_cache detected (~7 min rebuild)."
                } else {
                    "Cold build (~2.5 h on 8 Elite)."
                },
                jobKind = JobKind.PREPARE_PACK,
                phaseName = "scanning",
            )

            val result = backend.runBuild(
                PrepareBuilderBackend.BuildRequest(
                    dumpPath = dumpPath,
                    dataDir = dataDir,
                    outPackDir = File(dataDir, "pack"),
                    buildCacheDir = cacheDir,
                    jobs = jobs,
                    warmCache = warmCache,
                    isPaused = { isPauseFlagSet(dataDir) },
                    thermalStatusProvider = thermalStatusProvider,
                    totalRamBytes = totalRamBytes,
                    simulateLowStorage = simulateLowStorage,
                    availableBytesProvider = availableBytesProvider,
                    progressPollIntervalMs = progressPollIntervalMs,
                    context = context,
                    nativeLibDir = nativeLibDir,
                    internalFilesDir = internalFilesDir,
                    optimizeForPhone = GameBuild.isOptimizeRequested(dataDir),
                    onGameProgress = { p, eta ->
                        val detail = if (p.total > 1) "${p.phase} (${p.done}/${p.total})" else p.phase
                        val nowMs = System.currentTimeMillis()
                        _state.value = _state.value.copy(
                            phase = PrepareCoordinator.State.BUILDING,
                            percentComplete = p.percent,
                            etaSeconds = eta,
                            statusMessage = detail,
                            jobKind = JobKind.PREPARE_PACK,
                            done = p.done.toInt(),
                            total = p.total.toInt(),
                            unit = "units",
                            phaseName = p.phase,
                        )
                        val persisted = PersistedJobState(
                            status = JobStatus.RUNNING,
                            jobKind = JobKind.PREPARE_PACK,
                            phase = PrepareCoordinator.State.BUILDING.name,
                            percent = p.percent,
                            detail = detail,
                            updatedAtMs = nowMs,
                            lastProgressUpdatedMs = nowMs,
                            pid = Process.myPid(),
                            done = p.done.toInt(),
                            total = p.total.toInt(),
                            unit = "units",
                            etaSeconds = eta,
                            phaseName = p.phase,
                            stepId = PrepareSteps.GAME,
                        )
                        writePersistedState(dataDir, persisted)
                        onPersistedState?.invoke(persisted)
                    },
                    onSeedProgress = { snap ->
                        val phaseName = normalizeSeedPhase(snap.phase)
                        val pct = if (snap.total > 0 && snap.done > 0) {
                            ((snap.done.toLong() * 100L) / snap.total.toLong()).toInt().coerceIn(0, 95)
                        } else if (snap.done == 0) {
                            0
                        } else {
                            _state.value.percentComplete.coerceIn(5, 95)
                        }
                        val secsSuffix = if (snap.seconds >= 0.0) " (${snap.seconds.toInt()}s)" else ""
                        val detail = when {
                            !snap.error.isNullOrBlank() -> snap.error
                            snap.done == 0 && snap.seconds >= 0.0 -> "$phaseName$secsSuffix"
                            snap.total > 0 -> "$phaseName (${snap.done}/${snap.total})$secsSuffix"
                            else -> "$phaseName$secsSuffix"
                        }
                        val techDetail = if (snap.standIns > 0) {
                            "stand_ins=${snap.standIns}, programs=${snap.programs}, skipped=${snap.skipped}"
                        } else {
                            ""
                        }
                        val nowMs = System.currentTimeMillis()
                        _state.value = _state.value.copy(
                            phase = PrepareCoordinator.State.BUILDING,
                            percentComplete = pct,
                            statusMessage = detail,
                            jobKind = JobKind.PREPARE_PACK,
                            done = snap.done,
                            total = snap.total,
                            unit = snap.unit,
                            phaseName = phaseName,
                        )
                        val persisted = PersistedJobState(
                            status = JobStatus.RUNNING,
                            jobKind = JobKind.PREPARE_PACK,
                            phase = PrepareCoordinator.State.BUILDING.name,
                            percent = pct,
                            detail = detail,
                            technicalDetail = techDetail,
                            updatedAtMs = nowMs,
                            lastProgressUpdatedMs = nowMs,
                            pid = Process.myPid(),
                            done = snap.done,
                            total = snap.total,
                            unit = snap.unit,
                            phaseName = phaseName,
                        )
                        writePersistedState(dataDir, persisted)
                        onPersistedState?.invoke(persisted)
                    },
                    onProgress = { phase, pct, msg ->
                        val scaledPct = pct.coerceIn(5, 95)
                        val remEta = ((100 - scaledPct).coerceAtLeast(0) * estimatedTotalSeconds) / 100L
                        val prev = _state.value
                        _state.value = prev.copy(
                            phase = phase,
                            percentComplete = scaledPct,
                            etaSeconds = remEta,
                            statusMessage = msg,
                            jobKind = JobKind.PREPARE_PACK,
                        )
                        val statusJson = JSONObject().apply {
                            put("phase", phase.name)
                            put("percent", scaledPct)
                            put("eta_seconds", remEta)
                            put("warm_cache", warmCache)
                            put("jobs", jobs)
                            put("message", msg)
                        }
                        File(dataDir, "prepare_status.json").writeText(statusJson.toString(2), Charsets.UTF_8)
                        val nowMs = System.currentTimeMillis()
                        onPersistedState?.invoke(
                            PersistedJobState(
                                status = JobStatus.RUNNING,
                                jobKind = JobKind.PREPARE_PACK,
                                phase = phase.name,
                                percent = scaledPct,
                                detail = msg,
                                updatedAtMs = nowMs,
                                lastProgressUpdatedMs = nowMs,
                                pid = Process.myPid(),
                                done = prev.done,
                                total = prev.total,
                                unit = prev.unit,
                                phaseName = prev.phaseName,
                            )
                        )
                    }
                )
            )

            when (result) {
                is PrepareBuilderBackend.BuildResult.Completed -> {
                    // Delete stale top-level <dataDir>/prepare_status.json written during seed build
                    // before transitioning into shader precompile (which uses <dataDir>/cache/prepare_status.json).
                    runCatching {
                        val staleSeedStatus = File(dataDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
                        if (staleSeedStatus.exists()) staleSeedStatus.delete()
                    }
                    val shaderReport = ShaderCacheManager.inspect(dataDir, internalFilesDir)
                    if (shaderReport.state != ShaderCacheManager.ShaderCacheState.READY) {
                        val shaderState = runShaderPrecompileSync(
                            dataDir = dataDir,
                            internalFilesDir = internalFilesDir,
                            activeDriver = activeDriver,
                            shaderRunner = shaderRunner,
                            isCharging = isCharging,
                            maxCores = maxCores,
                            thermalStatusProvider = thermalStatusProvider,
                            fromPackBuild = true,
                            totalRamBytes = totalRamBytes,
                            nativeLibDir = nativeLibDir,
                            context = context,
                            nupPath = dumpPath,
                            simulateLowStorage = simulateLowStorage,
                            availableBytesProvider = availableBytesProvider,
                            shaderStatusPollIntervalMs = progressPollIntervalMs,
                            onPersistedState = onPersistedState,
                            onShaderPrecompileStarting = onShaderPrecompileStarting,
                            onShaderPrecompileFinished = onShaderPrecompileFinished,
                        )
                        if (shaderState.phase == PrepareCoordinator.State.PAUSED_THERMAL) {
                            return PrepareBuilderBackend.BuildResult.Paused(shaderState.statusMessage, thermal = true)
                        }
                        if (shaderState.phase == PrepareCoordinator.State.PAUSED_USER) {
                            return PrepareBuilderBackend.BuildResult.Paused(shaderState.statusMessage, thermal = false)
                        }
                        if (shaderState.phase == PrepareCoordinator.State.FAILED) {
                            return PrepareBuilderBackend.BuildResult.Failed(shaderState.statusMessage)
                        }
                    } else {
                        _state.value = _state.value.copy(
                            phase = PrepareCoordinator.State.COMPLETE,
                            percentComplete = 100,
                            etaSeconds = 0L,
                            statusMessage = "Pack and shaders ready",
                            jobKind = JobKind.PREPARE_PACK
                        )
                    }
                }
                is PrepareBuilderBackend.BuildResult.Paused -> {
                    _state.value = _state.value.copy(
                        phase = if (result.thermal) PrepareCoordinator.State.PAUSED_THERMAL else PrepareCoordinator.State.PAUSED_USER,
                        statusMessage = result.reason,
                        jobKind = JobKind.PREPARE_PACK
                    )
                }
                is PrepareBuilderBackend.BuildResult.Failed -> {
                    val userErrorMsg = errorMessageMapper?.invoke(result) ?: result.reason
                    _state.value = _state.value.copy(
                        phase = PrepareCoordinator.State.FAILED,
                        statusMessage = userErrorMsg,
                        jobKind = JobKind.PREPARE_PACK
                    )
                    val failedPersisted = PersistedJobState(
                        status = JobStatus.FAILED,
                        jobKind = JobKind.PREPARE_PACK,
                        phase = PrepareCoordinator.State.FAILED.name,
                        percent = _state.value.percentComplete,
                        detail = userErrorMsg,
                        errorMessage = userErrorMsg,
                        technicalDetail = result.reason,
                        updatedAtMs = System.currentTimeMillis(),
                        pid = Process.myPid(),
                    )
                    writePersistedState(dataDir, failedPersisted)
                    onPersistedState?.invoke(failedPersisted)
                }
            }
            return result
        }

        /**
         * Headless pre-launch shader & pipeline pre-compilation (REQ-14 / Section 11.2-11.6).
         * Can be invoked standalone via [ACTION_START_SHADERS] or automatically as the final
         * phase of [runPreparePipelineSync].
         */
        fun runShaderPrecompileSync(
            dataDir: File,
            internalFilesDir: File,
            activeDriver: String = ShaderCacheManager.DEFAULT_BUNDLED_DRIVER,
            shaderRunner: ShaderPrecompileRunner = activeShaderRunner,
            isCharging: Boolean = false,
            maxCores: Int = Runtime.getRuntime().availableProcessors().coerceAtLeast(2),
            thermalStatusProvider: () -> Int = { PowerManager.THERMAL_STATUS_NONE },
            fromPackBuild: Boolean = false,
            totalRamBytes: Long = 0L,
            nativeLibDir: File? = null,
            context: Context? = null,
            preset: PresetCatalog.EnginePreset? = null,
            nupPath: String? = null,
            simulateLowStorage: Boolean = false,
            availableBytesProvider: ((File) -> Long)? = null,
            shaderStatusPollIntervalMs: Long = MONITOR_POLL_INTERVAL_MS,
            onPersistedState: ((PersistedJobState) -> Unit)? = null,
            onShaderPrecompileStarting: (() -> Unit)? = null,
            onShaderPrecompileFinished: (() -> Unit)? = null,
        ): JobSnapshot {
            val kind = if (fromPackBuild) JobKind.PREPARE_PACK else JobKind.SHADERS
            dataDir.mkdirs()
            // Never leave a stale top-level <dataDir>/prepare_status.json around during shader prepare.
            runCatching {
                val staleTopLevelStatus = File(dataDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
                if (staleTopLevelStatus.exists()) staleTopLevelStatus.delete()
            }
            val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
            val userDir = File(dataDir, "user").apply { mkdirs() }
            val mesaCacheDir = File(internalFilesDir, ShaderCacheManager.MESA_CACHE_DIRNAME).apply { mkdirs() }
            val statusFile = File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
            val pauseFlag = pauseFlagFile(dataDir)
            val cancelFlag = cancelFlagFile(dataDir)
            val requestFile = File(dataDir, "precompile_request.json")

            // Fail-closed low-storage preflight BEFORE touching any existing caches or saves (R9 Row 8).
            val freeCacheBytes = runCatching { availableBytesProvider?.invoke(cacheDir) ?: cacheDir.usableSpace }.getOrDefault(Long.MAX_VALUE)
            val freeInternalBytes = runCatching { availableBytesProvider?.invoke(mesaCacheDir) ?: mesaCacheDir.usableSpace }.getOrDefault(Long.MAX_VALUE)
            val minFreeBytes = minOf(freeCacheBytes, freeInternalBytes)
            if (simulateLowStorage || (minFreeBytes > 0L && minFreeBytes < MIN_SHADER_PREPARE_FREE_BYTES)) {
                val freeMb = (minFreeBytes / (1024L * 1024L)).coerceAtLeast(0L)
                val reqMb = MIN_SHADER_PREPARE_FREE_BYTES / (1024L * 1024L)
                val msg = if (simulateLowStorage) {
                    "Not enough free storage to prepare shaders (need at least ${reqMb} MB free). Free up space and retry."
                } else {
                    "Not enough free storage to prepare shaders (${freeMb} MB free, need at least ${reqMb} MB). Free up space and retry."
                }
                val snap = _state.value.copy(
                    phase = PrepareCoordinator.State.FAILED,
                    statusMessage = msg,
                    jobKind = kind,
                )
                _state.value = snap
                val persisted = PersistedJobState(
                    status = JobStatus.FAILED,
                    jobKind = kind,
                    phase = PrepareCoordinator.State.FAILED.name,
                    percent = 0,
                    detail = msg,
                    errorMessage = context?.getString(R.string.err_no_space) ?: msg,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return snap
            }

            ShaderCacheManager.migrateLegacyCacheFilenames(dataDir)

            val effectivePreset = preset ?: PresetCatalog.presetFor(
                deviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
                tier = PresetCatalog.DEFAULT_TIER,
                refreshHz = 120,
            ).copy(driverFilename = activeDriver)

            // Section 11.2: Single env.txt shared by prepare and gameplay (no separate env map).
            val envFile = EngineConfigWriter.writeToDataDir(
                dataDir = dataDir,
                preset = effectivePreset,
                nupPath = nupPath,
            )

            // Short-circuit if engine-truth readiness check is already READY.
            val existingCheck = ShaderCacheManager.checkPrePlayReady(
                dataDir = dataDir,
                internalFilesDir = internalFilesDir,
                envFile = envFile,
                cacheDir = cacheDir,
            )
            if (existingCheck.ready) {
                val readySnap = _state.value.copy(
                    phase = PrepareCoordinator.State.COMPLETE,
                    percentComplete = 100,
                    etaSeconds = 0L,
                    statusMessage = if (fromPackBuild) "Pack and shaders ready" else "Shader cache ready",
                    jobKind = kind,
                    isResuming = false,
                    shaderPhase = ShaderPreparePhase.COMPLETE,
                )
                _state.value = readySnap
                val persisted = PersistedJobState(
                    status = JobStatus.COMPLETED,
                    jobKind = kind,
                    phase = PrepareCoordinator.State.COMPLETE.name,
                    percent = 100,
                    detail = readySnap.statusMessage,
                    gfxBuilt = existingCheck.statusSnapshot?.gfxBuilt ?: 0,
                    csBuilt = existingCheck.statusSnapshot?.csBuilt ?: 0,
                    failedCount = 0,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                    shaderPhase = ShaderPreparePhase.COMPLETE.name,
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return readySnap
            }

            // Refuse to start native shader prepare without a valid shader seed file (Stage A Requirement 3), unless the
            // translation is recorded for this key (the engine let the seed go then: a resume needs none).
            // Must execute BEFORE cleaning any artifacts and BEFORE launching nativeRunHeadlessShaderPrecompile.
            if (existingCheck.missingShaderSeed) {
                val idleSnap = JobSnapshot(
                    phase = PrepareCoordinator.State.IDLE,
                    percentComplete = 0,
                    etaSeconds = -1L,
                    statusMessage = "",
                    jobKind = kind,
                    isResuming = false,
                )
                _state.value = idleSnap
                val idlePersisted = PersistedJobState(
                    status = JobStatus.IDLE,
                    jobKind = kind,
                    phase = PrepareCoordinator.State.IDLE.name,
                    percent = 0,
                    detail = "",
                    errorMessage = "",
                    technicalDetail = "",
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, idlePersisted)
                onPersistedState?.invoke(idlePersisted)
                return idleSnap
            }

            val thermalAction = evaluateThermalStatus(thermalStatusProvider())
            if (thermalAction == ThermalPolicyAction.PAUSE_FOR_HEAT) {
                val snap = _state.value.copy(
                    phase = PrepareCoordinator.State.PAUSED_THERMAL,
                    thermalAction = thermalAction,
                    isCharging = isCharging,
                    statusMessage = "Paused for device heat before shader pre-compilation; will resume when cool.",
                    jobKind = kind,
                )
                _state.value = snap
                val persisted = PersistedJobState(
                    status = JobStatus.PAUSED_THERMAL,
                    jobKind = kind,
                    phase = snap.phase.name,
                    percent = snap.percentComplete,
                    detail = snap.statusMessage,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return snap
            }
            if (isPauseFlagSet(dataDir)) {
                val snap = _state.value.copy(
                    phase = PrepareCoordinator.State.PAUSED_USER,
                    thermalAction = thermalAction,
                    isCharging = isCharging,
                    statusMessage = "Paused by user before shader pre-compilation.",
                    jobKind = kind,
                )
                _state.value = snap
                val persisted = PersistedJobState(
                    status = JobStatus.PAUSED_USER,
                    jobKind = kind,
                    phase = snap.phase.name,
                    percent = snap.percentComplete,
                    detail = snap.statusMessage,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return snap
            }

            // A5 Per-artifact invalidation: wipe mesa_cache ONLY when driverChanged == true.
            // Never delete programs-<key>.bin before prepare; old keys are pruned only after rc == 0.
            ShaderCacheManager.cleanStalePrepareArtifacts(
                dataDir = dataDir,
                internalFilesDir = internalFilesDir,
                driverChanged = existingCheck.driverChanged,
                cacheDir = cacheDir,
                keepTranslationRecord = !ShaderCacheManager.hasShaderSeed(dataDir),   // (past the guard: no seed = recorded)
            )

            val isResuming = existingCheck.liveCacheKey?.let { live ->
                ShaderCacheManager.programCacheFile(cacheDir, live.cacheKey).let { it.isFile && it.length() > 0L }
            } == true

            // Exact Section 11.2 precompile_request.json (no separate env map).
            // Section 11: use "most" (--compile-shaders most) to skip the OOMing predict-all path
            // and compile recorded/noted graphics + compute pipelines cleanly.
            val reqJson = JSONObject().apply {
                put("schema", 1)
                put("mode", "most")
                put("user_dir", userDir.absolutePath)
                put("cache_dir", cacheDir.absolutePath)
                put("mesa_cache_dir", mesaCacheDir.absolutePath)
                put("chdir_dir", dataDir.absolutePath)
                put("env_path", envFile.absolutePath)
                put("status_path", statusFile.absolutePath)
                put("pause_flag_path", pauseFlag.absolutePath)
                put("cancel_flag_path", cancelFlag.absolutePath)
                // (the worker count reaches the engine: the entry sets RX_VK_PREPARE_WORKERS from it; it was computed here and
                // never sent, so every phone prepared on the engine's 2-worker default)
                put("workers", recommendedShaderWorkerCount(totalRamBytes, thermalAction).coerceAtLeast(1).toString())
                // (the live thermal status for the engine's adaptive pool: thermalStatusFile; the entry's "env" map setenv()s it.
                // A prepare-only switch, not in the cache key: gpu/vk/cache_key_canon.h)
                writeThermalStatus(dataDir, thermalStatusProvider())
                put("env", JSONObject().put("RX_VK_PREPARE_THERMAL_FILE", thermalStatusFile(dataDir).absolutePath))
            }
            requestFile.writeText(reqJson.toString(2), Charsets.UTF_8)

            val workers = recommendedShaderWorkerCount(totalRamBytes, thermalAction)
            val startDetail = if (isResuming) {
                "Resuming - skipping already prepared shaders"
            } else {
                "Preparing shaders..."
            }
            val startNowMs = System.currentTimeMillis()
            _state.value = _state.value.copy(
                phase = PrepareCoordinator.State.PRECOMPILING,
                percentComplete = 0,
                etaSeconds = -1L,
                activeJobs = workers,
                isCharging = isCharging,
                thermalAction = thermalAction,
                statusMessage = startDetail,
                jobKind = kind,
                isResuming = isResuming,
                shaderPhase = ShaderPreparePhase.COMPUTE_VARIANTS,
                shaderProgramsCompleted = 0,
                shaderProgramsTotal = 0,
                stepIdx = 0,
                stepTotal = 0,
                done = 0,
                total = 0,
                unit = "",
                phaseName = "scanning",
            )
            val runningPersisted = PersistedJobState(
                status = JobStatus.RUNNING,
                jobKind = kind,
                phase = PrepareCoordinator.State.PRECOMPILING.name,
                percent = 0,
                detail = startDetail,
                updatedAtMs = startNowMs,
                lastProgressUpdatedMs = startNowMs,
                pid = Process.myPid(),
                isResuming = isResuming,
                shaderPhase = ShaderPreparePhase.COMPUTE_VARIANTS.name,
                done = 0,
                total = 0,
                unit = "",
                phaseName = "scanning",
            )
            writePersistedState(dataDir, runningPersisted)
            onPersistedState?.invoke(runningPersisted)

            if (context != null) {
                ShaderCacheManager.ensureShippedPipelineStatesCopied(
                    context = context.applicationContext ?: context,
                    dataDir = dataDir,
                )
            }
            runCatching { PackImporter.ensureExecutableGameLibStaged(dataDir, internalFilesDir) }
            EngineApiBridge.tryLoadNativeLibrary(internalFilesDir, nativeLibDir)

            val rc = if (onShaderPrecompileStarting != null) {
                onShaderPrecompileStarting.invoke()
                try {
                    runCatching { shaderRunner.run(requestFile.absolutePath) }.getOrDefault(-1)
                } finally {
                    onShaderPrecompileFinished?.invoke()
                }
            } else {
                val stopPolling = AtomicBoolean(false)
                val pollerEta = PrepareEtaEstimator()
                val pollIntervalMs = shaderStatusPollIntervalMs.coerceAtLeast(10L)
                val pollerThread = Thread(
                    {
                        var lastUpdatedMs = 0L
                        var lastDone = -1
                        var lastTotal = -1
                        var lastPhase = ""
                        var lastEtaSeconds = Long.MIN_VALUE
                        var lastProgressWallMs = startNowMs
                        while (!stopPolling.get()) {
                            try {
                                Thread.sleep(pollIntervalMs)
                            } catch (_: InterruptedException) {
                                break
                            }
                            if (stopPolling.get()) break
                            val status = ShaderCacheManager.readPrepareStatus(cacheDir) ?: continue
                            if (status.schema != ShaderCacheManager.PREPARE_STATUS_SCHEMA) continue
                            val currentPhase = _state.value.phase
                            val paused = currentPhase == PrepareCoordinator.State.PAUSED_THERMAL ||
                                currentPhase == PrepareCoordinator.State.PAUSED_USER ||
                                status.phase == "paused" ||
                                isPauseFlagSet(dataDir)
                            val nowMs = System.currentTimeMillis()
                            if (paused) {
                                lastProgressWallMs = nowMs
                                continue
                            }
                            val etaSeconds = if (status.total > 0) {
                                pollerEta.updateSeconds(
                                    status.phase,
                                    status.done.toLong(),
                                    status.total.toLong(),
                                    nowMs,
                                ) ?: -1L
                            } else {
                                pollerEta.reset()
                                -1L
                            }
                            val progressAdvanced = status.updatedMs > lastUpdatedMs ||
                                status.done != lastDone ||
                                status.total != lastTotal ||
                                status.phase != lastPhase
                            if (!progressAdvanced && etaSeconds == lastEtaSeconds) continue
                            if (progressAdvanced) {
                                lastUpdatedMs = status.updatedMs.coerceAtLeast(lastUpdatedMs)
                                lastDone = status.done
                                lastTotal = status.total
                                lastPhase = status.phase
                                lastProgressWallMs = nowMs
                            }
                            lastEtaSeconds = etaSeconds
                            val mappedPhase = mapEnginePhase(status.phase)
                            val pct = if (status.total > 0) {
                                ((status.done.toLong() * 100L) / status.total.toLong()).toInt().coerceIn(0, 100)
                            } else if (status.phase == "done") {
                                100
                            } else {
                                0
                            }
                            val detail = if (context != null) {
                                formatShaderProgressLine(context, status, etaSeconds)
                            } else {
                                formatStatusDetail(status)
                            }
                            val prev = _state.value
                            val next = prev.copy(
                                phase = if (status.phase == "done") PrepareCoordinator.State.COMPLETE else PrepareCoordinator.State.PRECOMPILING,
                                percentComplete = pct,
                                etaSeconds = etaSeconds,
                                statusMessage = detail,
                                shaderPhase = mappedPhase,
                                shaderProgramsCompleted = status.done,
                                shaderProgramsTotal = status.total,
                                stepIdx = status.stepIdx,
                                stepTotal = status.stepTotal,
                                done = status.done,
                                total = status.total,
                                unit = status.unit,
                                phaseName = status.phase,
                                jobKind = JobKind.SHADERS,
                            )
                            _state.value = next
                            val persisted = PersistedJobState(
                                status = JobStatus.RUNNING,
                                jobKind = JobKind.SHADERS,
                                phase = next.phase.name,
                                percent = next.percentComplete,
                                detail = next.statusMessage,
                                gfxBuilt = status.gfxBuilt,
                                csBuilt = status.csBuilt,
                                failedCount = status.failedCount,
                                updatedAtMs = nowMs,
                                lastProgressUpdatedMs = lastProgressWallMs,
                                pid = Process.myPid(),
                                isResuming = next.isResuming,
                                shaderPhase = next.shaderPhase?.name,
                                programsCompleted = status.done,
                                programsTotal = status.total,
                                stepIdx = status.stepIdx,
                                stepTotal = status.stepTotal,
                                done = status.done,
                                total = status.total,
                                unit = status.unit,
                                etaSeconds = etaSeconds,
                                phaseName = status.phase,
                            )
                            writePersistedState(dataDir, persisted)
                            onPersistedState?.invoke(persisted)
                        }
                    },
                    "claysong-shader-status-poller",
                ).apply {
                    isDaemon = true
                    start()
                }
                try {
                    runCatching { shaderRunner.run(requestFile.absolutePath) }.getOrDefault(-1)
                } finally {
                    stopPolling.set(true)
                    pollerThread.interrupt()
                    runCatching { pollerThread.join(2_000L) }
                }
            }
            val statusSnapshot = ShaderCacheManager.readPrepareStatus(cacheDir)

            // Section 11.5 Exit Code 2: Resumable cancel / interrupt (MUST NOT wipe caches).
            if (rc == 2) {
                val cancelDetail = "Shader preparation cancelled; tap Resume to continue."
                val cancelSnap = _state.value.copy(
                    phase = PrepareCoordinator.State.IDLE,
                    statusMessage = cancelDetail,
                    jobKind = kind,
                    isResuming = false,
                )
                _state.value = cancelSnap
                val persisted = PersistedJobState(
                    status = JobStatus.CANCELLED,
                    jobKind = kind,
                    phase = PrepareCoordinator.State.IDLE.name,
                    percent = cancelSnap.percentComplete,
                    detail = cancelDetail,
                    gfxBuilt = statusSnapshot?.gfxBuilt ?: 0,
                    csBuilt = statusSnapshot?.csBuilt ?: 0,
                    failedCount = statusSnapshot?.failedCount ?: 0,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return cancelSnap
            }

            val postThermal = evaluateThermalStatus(thermalStatusProvider())
            if (postThermal == ThermalPolicyAction.PAUSE_FOR_HEAT) {
                val snap = _state.value.copy(
                    phase = PrepareCoordinator.State.PAUSED_THERMAL,
                    thermalAction = postThermal,
                    statusMessage = "Paused for device heat during shader pre-compilation.",
                    jobKind = kind
                )
                _state.value = snap
                val persisted = PersistedJobState(
                    status = JobStatus.PAUSED_THERMAL,
                    jobKind = kind,
                    phase = snap.phase.name,
                    percent = snap.percentComplete,
                    detail = snap.statusMessage,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return snap
            }
            if (isPauseFlagSet(dataDir)) {
                val snap = _state.value.copy(
                    phase = PrepareCoordinator.State.PAUSED_USER,
                    statusMessage = "Paused by user during shader pre-compilation.",
                    jobKind = kind
                )
                _state.value = snap
                val persisted = PersistedJobState(
                    status = JobStatus.PAUSED_USER,
                    jobKind = kind,
                    phase = snap.phase.name,
                    percent = snap.percentComplete,
                    detail = snap.statusMessage,
                    updatedAtMs = System.currentTimeMillis(),
                    pid = Process.myPid(),
                )
                writePersistedState(dataDir, persisted)
                onPersistedState?.invoke(persisted)
                return snap
            }

            val finalSnap = when {
                rc == 0 && (statusSnapshot?.cutShort ?: 0) > 0 -> {
                    // (the engine's memory floor cut steps short: Play stays off, Home offers Continue, which finishes them)
                    val cut = statusSnapshot!!
                    val cutDetail = "Shader preparation cut short by low memory (${cut.cutShort} step(s), first: ${cut.cutShortStep}); tap Continue to finish."
                    val snap = _state.value.copy(
                        phase = PrepareCoordinator.State.IDLE,
                        statusMessage = cutDetail,
                        jobKind = kind,
                        isResuming = false,
                    )
                    val persisted = PersistedJobState(
                        status = JobStatus.INTERRUPTED,
                        jobKind = kind,
                        phase = PrepareCoordinator.State.IDLE.name,
                        percent = snap.percentComplete,
                        detail = cutDetail,
                        gfxBuilt = cut.gfxBuilt,
                        csBuilt = cut.csBuilt,
                        failedCount = cut.failedCount,
                        technicalDetail = cutDetail,
                        updatedAtMs = System.currentTimeMillis(),
                        pid = Process.myPid(),
                        stepIdx = cut.stepIdx,
                        stepTotal = cut.stepTotal,
                        done = cut.done,
                        total = cut.total,
                        cutShort = cut.cutShort,
                    )
                    writePersistedState(dataDir, persisted)
                    onPersistedState?.invoke(persisted)
                    snap
                }
                rc == 0 -> {
                    // Rule 4 & Section 11.5 / 11.7: Verify non-zero programs & pipelines AND engine-truth
                    // readiness before COMPLETED; prune stale programs-<old_key>.bin ONLY after rc == 0 verification.
                    val nothingPrepared = statusSnapshot == null ||
                        statusSnapshot.programsCount <= 0 ||
                        (statusSnapshot.gfxBuilt <= 0 && statusSnapshot.csBuilt <= 0)
                    val verified = ShaderCacheManager.checkPrePlayReady(
                        dataDir = dataDir,
                        internalFilesDir = internalFilesDir,
                        envFile = envFile,
                        cacheDir = cacheDir,
                    )
                    if (nothingPrepared || !verified.ready) {
                        val techDetail = if (nothingPrepared) {
                            val progs = statusSnapshot?.programsCount ?: 0
                            val gfx = statusSnapshot?.gfxBuilt ?: 0
                            val cs = statusSnapshot?.csBuilt ?: 0
                            "Prepared $progs programs, $gfx graphics / $cs compute pipelines (rc=$rc)"
                        } else {
                            verified.reason
                        }
                        val failDetail = "Shader verification failed: $techDetail"
                        val failSnap = _state.value.copy(
                            phase = PrepareCoordinator.State.FAILED,
                            statusMessage = failDetail,
                            jobKind = kind,
                            isResuming = false,
                        )
                        val persisted = PersistedJobState(
                            status = JobStatus.FAILED,
                            jobKind = kind,
                            phase = PrepareCoordinator.State.FAILED.name,
                            percent = failSnap.percentComplete,
                            detail = failDetail,
                            gfxBuilt = verified.statusSnapshot?.gfxBuilt ?: statusSnapshot?.gfxBuilt ?: 0,
                            csBuilt = verified.statusSnapshot?.csBuilt ?: statusSnapshot?.csBuilt ?: 0,
                            failedCount = verified.statusSnapshot?.failedCount ?: statusSnapshot?.failedCount ?: 0,
                            errorMessage = techDetail,
                            technicalDetail = techDetail,
                            updatedAtMs = System.currentTimeMillis(),
                            pid = Process.myPid(),
                        )
                        writePersistedState(dataDir, persisted)
                        onPersistedState?.invoke(persisted)
                        failSnap
                    } else {
                        verified.liveCacheKey?.let { live ->
                            ShaderCacheManager.pruneOldProgramCaches(cacheDir, live.cacheKey, live)
                        }
                        reclaimSeedAfterVerifiedPrepare(dataDir)
                        val completedSnap = _state.value.copy(
                            phase = PrepareCoordinator.State.COMPLETE,
                            percentComplete = 100,
                            etaSeconds = 0L,
                            statusMessage = if (fromPackBuild) "Pack and shaders ready" else "Shader cache ready",
                            jobKind = kind,
                            isResuming = false,
                            shaderPhase = ShaderPreparePhase.COMPLETE,
                        )
                        val persisted = PersistedJobState(
                            status = JobStatus.COMPLETED,
                            jobKind = kind,
                            phase = PrepareCoordinator.State.COMPLETE.name,
                            percent = 100,
                            detail = completedSnap.statusMessage,
                            gfxBuilt = verified.statusSnapshot?.gfxBuilt ?: 0,
                            csBuilt = verified.statusSnapshot?.csBuilt ?: 0,
                            failedCount = 0,
                            updatedAtMs = System.currentTimeMillis(),
                            pid = Process.myPid(),
                            shaderPhase = ShaderPreparePhase.COMPLETE.name,
                        )
                        writePersistedState(dataDir, persisted)
                        onPersistedState?.invoke(persisted)
                        completedSnap
                    }
                }
                else -> {
                    val errMsg = statusSnapshot?.error?.takeIf { it.isNotBlank() }
                        ?: "Shader pre-compilation exited with code $rc"
                    val snap = _state.value.copy(
                        phase = PrepareCoordinator.State.FAILED,
                        statusMessage = errMsg,
                        jobKind = kind,
                        isResuming = false,
                    )
                    val persisted = PersistedJobState(
                        status = JobStatus.FAILED,
                        jobKind = kind,
                        phase = PrepareCoordinator.State.FAILED.name,
                        percent = snap.percentComplete,
                        detail = errMsg,
                        gfxBuilt = statusSnapshot?.gfxBuilt ?: 0,
                        csBuilt = statusSnapshot?.csBuilt ?: 0,
                        failedCount = statusSnapshot?.failedCount ?: 0,
                        errorMessage = errMsg,
                        updatedAtMs = System.currentTimeMillis(),
                        pid = Process.myPid(),
                    )
                    writePersistedState(dataDir, persisted)
                    onPersistedState?.invoke(persisted)
                    snap
                }
            }
            _state.value = finalSnap
            return finalSnap
        }

        fun recommendedShaderWorkerCount(totalRamBytes: Long, thermal: ThermalPolicyAction): Int {
            val base = ShaderCacheManager.recommendedPrepareWorkers(totalRamBytes)
            return when (thermal) {
                ThermalPolicyAction.PAUSE_FOR_HEAT -> 0
                ThermalPolicyAction.THROTTLE_TWO_WORKERS -> base.coerceAtMost(2).coerceAtLeast(1)
                ThermalPolicyAction.THROTTLE_HALF_CORES -> (base / 2).coerceAtLeast(1)
                ThermalPolicyAction.FULL_SPEED -> base
            }
        }

        private fun totalDeviceRamBytes(context: Context): Long {
            val am = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return 0L
            val info = ActivityManager.MemoryInfo()
            am.getMemoryInfo(info)
            return info.totalMem.coerceAtLeast(0L)
        }

        fun evaluateThermalStatus(status: Int): ThermalPolicyAction = when {
            status >= PowerManager.THERMAL_STATUS_CRITICAL -> ThermalPolicyAction.PAUSE_FOR_HEAT
            status >= PowerManager.THERMAL_STATUS_SEVERE -> ThermalPolicyAction.THROTTLE_TWO_WORKERS
            status >= PowerManager.THERMAL_STATUS_MODERATE -> ThermalPolicyAction.THROTTLE_HALF_CORES
            else -> ThermalPolicyAction.FULL_SPEED
        }

        fun recommendedJobCount(maxCores: Int, thermal: ThermalPolicyAction, isCharging: Boolean): Int {
            val base = when (thermal) {
                ThermalPolicyAction.PAUSE_FOR_HEAT -> 0
                ThermalPolicyAction.THROTTLE_TWO_WORKERS -> 2
                ThermalPolicyAction.THROTTLE_HALF_CORES -> (maxCores / 2).coerceAtLeast(2)
                ThermalPolicyAction.FULL_SPEED -> (maxCores - 1).coerceAtLeast(2)
            }
            return if (isCharging && base > 2) (base - 1).coerceAtLeast(2) else base
        }

        private fun isDeviceCharging(context: Context): Boolean {
            val bm = context.getSystemService(Context.BATTERY_SERVICE) as? BatteryManager ?: return false
            return bm.isCharging
        }

        private fun currentThermalStatus(context: Context): Int {
            val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return PowerManager.THERMAL_STATUS_NONE
            return pm.currentThermalStatus
        }
    }
}
