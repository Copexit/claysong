// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import kotlin.math.roundToInt

/**
 * Non-linear phases observed during Android headless `--prepare-shaders` execution.
 *
 * Phase 1 ([COMPUTE_VARIANTS], roughly the first ~7% / ~1-3,000 programs) compiles heavy
 * compute shaders taking 30-60s each, so progress appears slow before accelerating sharply
 * through [MESH_FALLBACK] and [GRAPHICS_SHADERS]. Never derive a linear ETA from early progress.
 */
enum class ShaderPreparePhase {
    COMPUTE_VARIANTS,
    MESH_FALLBACK,
    GRAPHICS_SHADERS,
    PIPELINE_PRECOMPILE,
    COMPLETE,
}

data class ShaderPrepareProgress(
    val phase: ShaderPreparePhase = ShaderPreparePhase.COMPUTE_VARIANTS,
    val stageId: String? = null,
    val stageLabel: String? = null,
    val progressFraction: Float = 0f,
    val percentComplete: Int = 0,
    val completedPrograms: Int = 0,
    val totalPrograms: Int = 0,
    val driverCompilingCompute: Boolean = false,
    val statusMessage: String = "",
    val isDone: Boolean = false,
)

/**
 * Parses stdout/log lines emitted by headless `--prepare-shaders` runs into
 * phase-aware [ShaderPrepareProgress] snapshots without naive linear ETAs.
 */
object ShaderPrepareLogParser {

    private const val COMPUTE_PHASE_FRACTION_END = 0.08f
    private const val MESH_PHASE_FRACTION_END = 0.65f
    private const val COMPUTE_PROGRAM_THRESHOLD = 3_000

    private val STAGE_REGEX = Regex("""^@@stage\s+(\S+)(?:\s+(.*))?$""")
    private val PROGRESS_REGEX = Regex("""^@@progress\s+([0-9]+(?:\.[0-9]+)?)$""")
    private val DONE_REGEX = Regex("""^@@done\s+(\S+)(?:\s+(.*))?$""")
    private val PROGRAMS_REGEX = Regex(
        """vk:\s*preparation:\s*still working on the shader programs:\s*(\d+)\s+of\s+(\d+)""",
        RegexOption.IGNORE_CASE
    )
    private val COMPUTE_COMPILING_REGEX = Regex(
        """vk:\s*compute pipelines:\s*the driver is compiling\b""",
        RegexOption.IGNORE_CASE
    )

    /**
     * Parses a single stdout/log line. Returns an updated [ShaderPrepareProgress] if the line
     * carried a recognized preparation signal, or `null` for unrelated log lines.
     */
    fun parseLine(
        rawLine: String,
        current: ShaderPrepareProgress = ShaderPrepareProgress(),
    ): ShaderPrepareProgress? {
        val line = rawLine.trim()
        if (line.isEmpty()) return null

        STAGE_REGEX.matchEntire(line)?.let { match ->
            val id = match.groupValues[1].trim()
            val label = match.groupValues[2].trim()
            val nextPhase = inferPhaseFromStage(id, label, current)
            return current.copy(
                phase = nextPhase,
                stageId = id,
                stageLabel = label.ifEmpty { id },
                driverCompilingCompute = nextPhase == ShaderPreparePhase.COMPUTE_VARIANTS,
                statusMessage = label.ifEmpty { defaultGuidanceForPhase(nextPhase) },
                isDone = nextPhase == ShaderPreparePhase.COMPLETE,
            )
        }

        PROGRESS_REGEX.matchEntire(line)?.let { match ->
            val fraction = match.groupValues[1].toFloatOrNull()?.coerceIn(0f, 1f) ?: return null
            val pct = (fraction * 100f).roundToInt().coerceIn(0, 100)
            val nextPhase = when (current.phase) {
                ShaderPreparePhase.PIPELINE_PRECOMPILE -> ShaderPreparePhase.PIPELINE_PRECOMPILE
                ShaderPreparePhase.COMPLETE -> ShaderPreparePhase.COMPLETE
                else -> inferPhaseFromFraction(fraction)
            }
            return current.copy(
                phase = nextPhase,
                progressFraction = fraction,
                percentComplete = pct,
                driverCompilingCompute = current.driverCompilingCompute && nextPhase == ShaderPreparePhase.COMPUTE_VARIANTS,
                statusMessage = current.statusMessage.ifBlank { defaultGuidanceForPhase(nextPhase) },
            )
        }

        DONE_REGEX.matchEntire(line)?.let { match ->
            val id = match.groupValues[1].trim()
            val lowerId = id.lowercase()
            val completesAll = lowerId == "all" ||
                lowerId == "prepare" ||
                lowerId == "complete" ||
                lowerId.contains("pipeline") ||
                current.phase == ShaderPreparePhase.PIPELINE_PRECOMPILE
            return if (completesAll) {
                current.copy(
                    phase = ShaderPreparePhase.COMPLETE,
                    stageId = id,
                    progressFraction = 1f,
                    percentComplete = 100,
                    driverCompilingCompute = false,
                    statusMessage = defaultGuidanceForPhase(ShaderPreparePhase.COMPLETE),
                    isDone = true,
                )
            } else {
                current.copy(
                    stageId = id,
                    driverCompilingCompute = false,
                    statusMessage = current.statusMessage.ifBlank { defaultGuidanceForPhase(current.phase) },
                )
            }
        }

        PROGRAMS_REGEX.find(line)?.let { match ->
            val completed = match.groupValues[1].toIntOrNull() ?: return null
            val total = match.groupValues[2].toIntOrNull() ?: return null
            val fraction = if (total > 0) (completed.toFloat() / total.toFloat()).coerceIn(0f, 1f) else current.progressFraction
            val pct = (fraction * 100f).roundToInt().coerceIn(0, 99)
            val nextPhase = inferPhaseFromCounts(completed, total, fraction)
            return current.copy(
                phase = nextPhase,
                progressFraction = fraction,
                percentComplete = pct,
                completedPrograms = completed,
                totalPrograms = total,
                driverCompilingCompute = false,
                statusMessage = "Shader programs: $completed / $total",
            )
        }

        if (COMPUTE_COMPILING_REGEX.containsMatchIn(line)) {
            return current.copy(
                phase = ShaderPreparePhase.COMPUTE_VARIANTS,
                driverCompilingCompute = true,
                statusMessage = defaultGuidanceForPhase(ShaderPreparePhase.COMPUTE_VARIANTS),
            )
        }

        return null
    }

    fun defaultGuidanceForPhase(phase: ShaderPreparePhase): String = when (phase) {
        ShaderPreparePhase.COMPUTE_VARIANTS ->
            "Compiling heavy compute shaders (30-60s each; progress speeds up sharply after ~7%)."
        ShaderPreparePhase.MESH_FALLBACK ->
            "Compiling extended mesh-fallback shader programs..."
        ShaderPreparePhase.GRAPHICS_SHADERS ->
            "Compiling standard graphics shaders at high speed..."
        ShaderPreparePhase.PIPELINE_PRECOMPILE ->
            "Linking graphics pipelines into the Vulkan and Mesa caches..."
        ShaderPreparePhase.COMPLETE ->
            "Shader preparation complete."
    }

    private fun inferPhaseFromStage(
        id: String,
        label: String,
        current: ShaderPrepareProgress,
    ): ShaderPreparePhase {
        val combined = "$id $label".lowercase()
        return when {
            combined.contains("complete") || combined.contains("finish") -> ShaderPreparePhase.COMPLETE
            combined.contains("pipeline") || combined.contains("linking") || combined.contains("predict") ->
                ShaderPreparePhase.PIPELINE_PRECOMPILE
            combined.contains("compute") -> ShaderPreparePhase.COMPUTE_VARIANTS
            combined.contains("mesh") -> ShaderPreparePhase.MESH_FALLBACK
            combined.contains("graphic") -> ShaderPreparePhase.GRAPHICS_SHADERS
            combined.contains("shader") || combined.contains("program") -> {
                if (current.completedPrograms == 0 && current.progressFraction < COMPUTE_PHASE_FRACTION_END) {
                    ShaderPreparePhase.COMPUTE_VARIANTS
                } else {
                    inferPhaseFromFraction(current.progressFraction)
                }
            }
            else -> current.phase
        }
    }

    private fun inferPhaseFromCounts(completed: Int, total: Int, fraction: Float): ShaderPreparePhase {
        if (total > 0 && completed < COMPUTE_PROGRAM_THRESHOLD && fraction < COMPUTE_PHASE_FRACTION_END) {
            return ShaderPreparePhase.COMPUTE_VARIANTS
        }
        return inferPhaseFromFraction(fraction)
    }

    private fun inferPhaseFromFraction(fraction: Float): ShaderPreparePhase = when {
        fraction < COMPUTE_PHASE_FRACTION_END -> ShaderPreparePhase.COMPUTE_VARIANTS
        fraction < MESH_PHASE_FRACTION_END -> ShaderPreparePhase.MESH_FALLBACK
        else -> ShaderPreparePhase.GRAPHICS_SHADERS
    }
}
