// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import io.github.claysong.android.R
import org.json.JSONObject
import java.io.File

/**
 * The whole preparation's seven steps, from the dump pick to READY: 1 the game build (this app's, [GameBuild]; done at once
 * when a pack is installed), 2 the seed build (NativeBuilderBridge), then the engine's run, which reports 3 to 7 by id in
 * `prepare_status.json` (`step_id`, `step_idx`, `step_total`; engine gpu/vk/prepare_steps.h, which counts its six from the
 * seed). The Home card's breadcrumb shows them; an engine before the steps reports none and gets no breadcrumb.
 */
object PrepareSteps {
    const val GAME = "game"
    const val SEED = "seed"
    val IDS = listOf(GAME, SEED, "translate", "variants", "libraries", "pipelines", "finish")

    /** The game builder's own phases ([GameBuild.Progress.phase]), all inside the step [GAME]. */
    val GAME_PHASES = setOf("exefs", "image", "lift", "compile", "c", "linking")

    /** The steps the engine counts (`step_total`): all but the game build. */
    private val ENGINE_STEPS = IDS.size - 1
    private const val DURATIONS_FILENAME = "prepare_step_ms.json"

    fun labelRes(id: String): Int = when (id) {
        GAME -> R.string.prepare_step_game
        SEED -> R.string.prepare_phase_reading_game
        "translate" -> R.string.prepare_step_translate
        "variants" -> R.string.prepare_step_variants
        "libraries" -> R.string.prepare_step_libraries
        "pipelines" -> R.string.prepare_step_pipelines
        "finish" -> R.string.prepare_step_finish
        else -> R.string.prepare_phase_preparing
    }

    /** The step under way, an index into [IDS], or -1 when the state names none (no breadcrumb). */
    fun currentIndex(state: PrepareJobService.PersistedJobState): Int = when {
        state.stepId in IDS -> IDS.indexOf(state.stepId)
        // (a pause or a stopped process keeps the game build's phase but not its id)
        state.jobKind == PrepareJobService.JobKind.PREPARE_PACK && state.phaseName in GAME_PHASES -> IDS.indexOf(GAME)
        state.jobKind == PrepareJobService.JobKind.PREPARE_PACK -> IDS.indexOf(SEED)
        state.stepId.isNotBlank() -> -1
        // (a state copied without its id, e.g. at a pause: the engine's place out of its six, counted from the seed)
        state.stepTotal == ENGINE_STEPS && state.stepIdx in 1..ENGINE_STEPS -> state.stepIdx
        else -> -1
    }

    private fun durationsFile(dataDir: File) = File(dataDir, DURATIONS_FILENAME)

    /** Each step's measured duration (ms) from the last prepare that went through it. */
    fun durations(dataDir: File): Map<String, Long> = runCatching {
        val json = JSONObject(durationsFile(dataDir).readText(Charsets.UTF_8))
        IDS.filter { json.has(it) }.associateWith { json.getLong(it).coerceAtLeast(0L) }
    }.getOrDefault(emptyMap())

    /** The whole rest: this step's own ETA plus every later step's measured duration; -1 while any of those is unknown. */
    fun overallEtaSeconds(dataDir: File, stepId: String, stepEtaSeconds: Long): Long {
        val at = IDS.indexOf(stepId)
        if (at < 0 || stepEtaSeconds < 0L) return -1L
        val known = durations(dataDir)
        val later = IDS.drop(at + 1)
        if (later.any { it !in known }) return -1L
        return stepEtaSeconds + later.sumOf { known.getValue(it) } / 1000L
    }

    /**
     * Measures the steps as the prepare's monitor sees them: a step's duration is recorded when a later one begins or the run
     * is done; a step passed between two polls took less than one, recorded as 0.
     * ponytail: a run resumed in the middle of a step records only its rest; the next whole run overwrites it.
     */
    class Timer(private val dataDir: File) {
        private var at = -1
        private var sinceMs = 0L

        fun observe(stepId: String, done: Boolean, nowMs: Long) {
            val i = IDS.indexOf(stepId)
            if (i < 0 || i < at) return
            if (at < 0) {
                at = i
                sinceMs = nowMs
            }
            val measured = mutableMapOf<String, Long>()
            if (i > at) {
                measured[IDS[at]] = nowMs - sinceMs
                for (k in at + 1 until i) measured[IDS[k]] = 0L
                at = i
                sinceMs = nowMs
            }
            if (done && at < IDS.size) {
                measured[IDS[at]] = nowMs - sinceMs
                at = IDS.size
            }
            if (measured.isEmpty()) return
            runCatching {
                val json = JSONObject(durations(dataDir))
                measured.forEach { (k, v) -> json.put(k, v) }
                durationsFile(dataDir).writeText(json.toString(), Charsets.UTF_8)
            }
        }
    }
}
