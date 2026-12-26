// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

/**
 * Sliding-window ETA estimator for shader/pipeline preparation, mirroring
 * Recompia's `BuildProtocol.kt` `Eta` rules:
 * - Rate measured over the last 3 minutes ([WINDOW_MS])
 * - Returns `null` before 60 s elapsed ([MIN_SPAN_MS]) and 3 distinct samples ([MIN_SAMPLES])
 * - Redrawn at most once every 15 s ([REDRAW_MS]) so the display does not flicker
 * - Returns `null` when `total <= 0` or rate `<= 0`
 */
class PrepareEtaEstimator {

    private data class Sample(val tMs: Long, val done: Long)

    private val samples = ArrayDeque<Sample>()
    private var key: String = ""
    private var shownAtMs: Long = 0L

    var leftMs: Long? = null
        private set

    val leftSeconds: Long?
        get() = leftMs?.let { ((it + 500L) / 1000L).coerceAtLeast(0L) }

    fun reset() {
        samples.clear()
        key = ""
        leftMs = null
        shownAtMs = 0L
    }

    /**
     * Feeds a progress sample for [step] and returns the estimated remaining time in milliseconds,
     * or `null` if not yet known (or if `total <= 0` / rate `<= 0`).
     */
    fun update(
        step: String,
        done: Long,
        total: Long,
        nowMs: Long = System.currentTimeMillis(),
    ): Long? {
        if (total <= 0L) {
            reset()
            return null
        }
        val clampedDone = done.coerceAtLeast(0L)
        if (step != key || (samples.lastOrNull()?.done ?: 0L) > clampedDone) {
            reset()
            key = step
        }
        if (samples.lastOrNull()?.done != clampedDone) {
            samples.addLast(Sample(nowMs, clampedDone))
        }
        while (samples.size > MIN_SAMPLES && nowMs - samples.first().tMs > WINDOW_MS) {
            samples.removeFirst()
        }
        if (leftMs != null && nowMs - shownAtMs < REDRAW_MS) {
            return leftMs
        }
        val first = samples.firstOrNull() ?: return leftMs
        val span = nowMs - first.tMs
        val moved = clampedDone - first.done
        if (span < MIN_SPAN_MS || samples.size < MIN_SAMPLES || moved <= 0L) {
            return leftMs
        }
        val remaining = (total - clampedDone).coerceAtLeast(0L)
        leftMs = (remaining * span) / moved
        shownAtMs = nowMs
        return leftMs
    }

    /**
     * Convenience wrapper returning remaining time in whole seconds, or `null` if unknown.
     */
    fun updateSeconds(
        step: String,
        done: Long,
        total: Long,
        nowMs: Long = System.currentTimeMillis(),
    ): Long? = update(step, done, total, nowMs)?.let { ((it + 500L) / 1000L).coerceAtLeast(0L) }

    companion object {
        const val WINDOW_MS = 180_000L
        const val MIN_SPAN_MS = 60_000L
        const val MIN_SAMPLES = 3
        const val REDRAW_MS = 15_000L
    }
}
