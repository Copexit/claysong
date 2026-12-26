// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Context
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Every game session's log (Settings > Advanced > Logs): the current `claysong.log` and the previous sessions kept by
 * ClaysongGameActivity in `logs/sessions/`, newest first, each with how it ended when that is known.
 */
object SessionLogs {
    enum class End { CRASH, DEVICE_LOST, LOW_MEMORY }

    data class Session(val file: File, val timeMs: Long, val bytes: Long, val end: End?)

    const val CURRENT = "claysong.log"
    const val SESSIONS_DIR = "logs/sessions"

    /** The engine's crash report (host/mkw_glue.c) and fatal renderer error (HOS_REPORT_FATAL_PREFIX) */
    private val CRASH_LINES = listOf("CRASH: ", "vk: FATAL:")
    /** The engine's own out-of-memory line (host/mkw_glue.c); a kill by the system leaves none, see [systemEnds] */
    private const val OOM_LINE = "mem: out of memory"
    /** A system exit this long after a log's last write is that session's end */
    private const val EXIT_MATCH_MS = 10 * 60 * 1000L

    fun list(dataDir: File, systemEnds: List<Pair<Long, LastGameExit.Kind>> = emptyList()): List<Session> {
        val files = (File(dataDir, SESSIONS_DIR).listFiles { f -> f.isFile && f.name.endsWith(".log") }.orEmpty().toList() +
            File(dataDir, CURRENT)).filter { it.isFile }
        return files.map { f ->
            val t = f.lastModified()
            val system = systemEnds.firstOrNull { (at, _) -> at - t in -10_000L..EXIT_MATCH_MS }?.second
            Session(f, t, f.length(), endFromTail(LastGameExit.logTail(f)) ?: when (system) {
                LastGameExit.Kind.LOW_MEMORY -> End.LOW_MEMORY
                LastGameExit.Kind.STOPPED -> End.CRASH
                null -> null
            })
        }.sortedByDescending { it.timeMs }
    }

    fun endFromTail(tail: String): End? = when {
        tail.contains(LastGameExit.DEVICE_LOST_LINE) -> End.DEVICE_LOST
        CRASH_LINES.any { tail.contains(it) } -> End.CRASH
        tail.contains(OOM_LINE) -> End.LOW_MEMORY
        else -> null
    }

    /** The game process's exits the system recorded (time, kind), for kills that leave no line in the log. */
    fun systemEnds(context: Context): List<Pair<Long, LastGameExit.Kind>> = runCatching {
        val game = context.packageName + ":game"
        context.getSystemService(android.app.ActivityManager::class.java)
            .getHistoricalProcessExitReasons(context.packageName, 0, 0)
            .filter { it.processName == game }
            .mapNotNull { e -> LastGameExit.classify(e.reason, e.status, e.description)?.let { e.timestamp to it } }
    }.getOrDefault(emptyList())

    /** What "Export all" packs: every session log, then the files that tell how the game and the prepare were set up. */
    fun exportFiles(dataDir: File): List<Pair<String, File>> {
        val cache = File(dataDir, "cache")
        val sessions = list(dataDir).filter { it.file.name != CURRENT }.map { "sessions/${it.file.name}" to it.file }
        val top = listOf(CURRENT, EngineConfigWriter.ENV_FILENAME, CrashNote.FILENAME, "prepare_status.json",
            "prepare_job_state.json", "build_seed_progress.json").map { it to File(dataDir, it) }
        val cached = listOf("prepare_status.json", "prepare_thermal.txt").map { "cache/$it" to File(cache, it) }
        val otherLogs = listOf(dataDir, cache).flatMap { dir ->
            dir.listFiles { f -> f.isFile && f.name.endsWith(".log") && f.name != CURRENT }.orEmpty()
                .map { (if (dir == cache) "cache/" else "") + it.name to it }
        }
        return (sessions + top + cached + otherLogs).filter { it.second.isFile }
    }

    /** Zips [files] into [out]; [progress] gets (done, total) after each file. */
    fun zip(files: List<Pair<String, File>>, out: File, progress: (Int, Int) -> Unit = { _, _ -> }): File {
        out.parentFile?.mkdirs()
        ZipOutputStream(out.outputStream().buffered()).use { zip ->
            files.forEachIndexed { i, (name, f) ->
                runCatching { f.inputStream().use { input -> zip.putNextEntry(ZipEntry(name)); input.copyTo(zip); zip.closeEntry() } }
                progress(i + 1, files.size)
            }
        }
        return out
    }
}
