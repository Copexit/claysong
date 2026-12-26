// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.app.Application
import android.content.Context
import android.os.Process
import android.util.Log
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.Dispatchers
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Background work that must never take the app down: an exception in a background check (a file it cannot read, a
 * permission revoked, a full disk) is logged and dropped instead of crashing the UI process (test phone 2026-12-11: an EACCES in
 * the readiness refresh killed the app while the prepare ran). The screen keeps its last state and the next refresh retries.
 */
val SafeIoHandler = CoroutineExceptionHandler { context, error ->
    Log.e("Claysong", "background task failed (${context[kotlinx.coroutines.CoroutineName]?.name ?: "unnamed"}): $error", error)
}

/** Dispatchers.IO with [SafeIoHandler]: use for every fire-and-forget launch. */
val SafeIo = Dispatchers.IO + SafeIoHandler

/**
 * Whether a failure is a full storage (ENOSPC, or EDQUOT on a quota): the player is asked to free space, never told a file
 * is unreadable or that the process died. [text] is an error's text from the builder or the engine (`disk_full` is the
 * builder's own code); [error] walks the causes of a Java exception ("write failed: ENOSPC (No space left on device)").
 */
object DiskFull {
    private val SIGNS = listOf("disk_full", "ENOSPC", "No space left", "os error 28", "EDQUOT", "Disk quota exceeded", "os error 122")

    fun text(text: String?): Boolean = !text.isNullOrBlank() && SIGNS.any { text.contains(it) }

    fun error(error: Throwable?): Boolean =
        generateSequence(error) { it.cause }.take(8).any { text(it.message) || text(it.toString()) }
}

/**
 * Last-resort crash note, for diagnostics only: it never hides a crash. An uncaught exception in any process (UI, :prepare,
 * game) is logged and appended to `<dataDir>/claysong_crash.txt`, then handed to the previous handler, which still ends the
 * process. That file is the existing crash marker: Home shows "The last session ended unexpectedly" on the next launch and the
 * diagnostics bundle includes it (scrubbed).
 */
object CrashNote {
    const val FILENAME = "claysong_crash.txt"
    private const val MAX_NOTE_CHARS = 4000
    private val installed = AtomicBoolean(false)
    @Volatile private var dataDir: File? = null

    fun install(context: Context) {
        dataDir = runCatching { context.getExternalFilesDir(null) }.getOrNull() ?: context.filesDir
        if (!installed.compareAndSet(false, true)) return
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            runCatching { record(dataDir, thread.name, error) }
            previous?.uncaughtException(thread, error)
        }
    }

    internal fun record(dir: File?, threadName: String, error: Throwable) {
        Log.e("Claysong", "uncaught exception in pid ${Process.myPid()} thread $threadName", error)
        dir ?: return
        val note = "${java.time.Instant.now()} pid ${Process.myPid()} thread $threadName\n" +
            error.stackTraceToString().take(MAX_NOTE_CHARS) + "\n"
        File(dir, FILENAME).appendText(note, Charsets.UTF_8)
    }
}

class ClaysongApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        CrashNote.install(this)
    }
}

/**
 * How the last game session ended, from the system's own record (ApplicationExitInfo, Android 11+), told once on Home:
 * the game was closed for memory (lmkd, Samsung's own killer) or stopped on its own (a native crash, the renderer that
 * could not start, which leaves no Java crash note). Seen once the player acts on it or plays again.
 */
object LastGameExit {
    enum class Kind { LOW_MEMORY, STOPPED }

    private const val PREFS = "claysong_last_exit"
    private const val KEY_SEEN_MS = "seen_ms"

    private const val KEY_AUTO_RESTART_MS = "auto_restart_ms"
    const val AUTO_RESTART_WINDOW_MS = 10 * 60 * 1000L
    /** The renderer's device_lost() line (host/hos_report_prefixes.h HOS_REPORT_DEVICE_LOST_PREFIX), in claysong.log */
    internal const val DEVICE_LOST_LINE = "vk: device lost:"

    /** The kind of the game process's latest exit not yet seen, or null. */
    fun pending(context: Context): Kind? = unseen(context)?.let { classify(it.reason, it.status, it.description) }

    private fun unseen(context: Context): android.app.ApplicationExitInfo? {
        val last = runCatching {
            val game = context.packageName + ":game"
            context.getSystemService(android.app.ActivityManager::class.java)
                ?.getHistoricalProcessExitReasons(context.packageName, 0, 16)
                ?.firstOrNull { it.processName == game }
        }.getOrNull() ?: return null
        val seen = runCatching { context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getLong(KEY_SEEN_MS, 0L) }.getOrDefault(0L)
        return if (last.timestamp <= seen) null else last
    }

    /**
     * The GPU driver reset under the game (the renderer's device_lost(): its line in claysong.log, then exit status 3) and
     * no automatic restart in the last 10 minutes: true once, the restart recorded. A second loss in the window: false,
     * Home tells it as any other stop.
     */
    fun takeAutoRestart(context: Context, dataDir: File, nowMs: Long = System.currentTimeMillis()): Boolean {
        val last = unseen(context) ?: return false
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val lostLine = last.reason == android.app.ApplicationExitInfo.REASON_EXIT_SELF && last.status == 3 &&
            logTailHas(File(dataDir, "claysong.log"), DEVICE_LOST_LINE)
        if (!shouldAutoRestart(last.reason, last.status, lostLine, nowMs, prefs.getLong(KEY_AUTO_RESTART_MS, 0L))) return false
        prefs.edit().putLong(KEY_AUTO_RESTART_MS, nowMs).commit()
        return true
    }

    internal fun shouldAutoRestart(reason: Int, status: Int, deviceLostLine: Boolean, nowMs: Long, lastAutoRestartMs: Long): Boolean =
        reason == android.app.ApplicationExitInfo.REASON_EXIT_SELF && status == 3 && deviceLostLine &&
            nowMs - lastAutoRestartMs !in 0 until AUTO_RESTART_WINDOW_MS

    /** The log's last 256 KiB (the report device_lost() writes is at its end) holds [line] */
    internal fun logTailHas(log: File, line: String): Boolean = logTail(log).contains(line)

    /** The log's last 256 KiB as text, empty when it cannot be read. */
    internal fun logTail(log: File): String = runCatching {
        java.io.RandomAccessFile(log, "r").use { f ->
            val n = minOf(f.length(), 256L * 1024).toInt()
            f.seek(f.length() - n)
            ByteArray(n).also { f.readFully(it) }.toString(Charsets.UTF_8)
        }
    }.getOrDefault("")

    fun markSeen(context: Context) {
        runCatching {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putLong(KEY_SEEN_MS, System.currentTimeMillis()).apply()
        }
    }

    internal fun classify(reason: Int, status: Int, description: String?): Kind? {
        val d = description.orEmpty().lowercase()
        return when {
            reason == android.app.ApplicationExitInfo.REASON_LOW_MEMORY -> Kind.LOW_MEMORY
            // (Samsung's Heimdall and some kernels: another reason, the killer named in the description, or a bare SIGKILL)
            listOf("heimdall", "lmk", "low memory", "lowmem", "oom").any { d.contains(it) } -> Kind.LOW_MEMORY
            reason == android.app.ApplicationExitInfo.REASON_SIGNALED && status == 9 -> Kind.LOW_MEMORY
            reason == android.app.ApplicationExitInfo.REASON_CRASH_NATIVE ||
                reason == android.app.ApplicationExitInfo.REASON_CRASH ||
                reason == android.app.ApplicationExitInfo.REASON_ANR ||
                reason == android.app.ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> Kind.STOPPED
            reason == android.app.ApplicationExitInfo.REASON_EXIT_SELF && status != 0 -> Kind.STOPPED
            else -> null
        }
    }
}

/**
 * The game library the launcher shim could not take (`<filesDir>/claysong_launch_error.txt`, written by
 * cpp-shim/claysong_game_shim.c): a pack of another engine version, a damaged or missing file. Without it the game screen
 * closed at once and Home still said Ready. [rebuild] removes the library so Home offers the build again.
 */
object GameLaunchError {
    const val FILENAME = "claysong_launch_error.txt"

    /** Why the last start failed, unless a library was installed since (a new build or import: the note is stale). */
    fun read(internalFilesDir: File): String? = runCatching {
        val note = File(internalFilesDir, FILENAME)
        val lib = File(internalFilesDir, "pack/libclaysong.so")
        if (!note.isFile || lib.lastModified() > note.lastModified()) null else note.readText().trim().ifBlank { "?" }
    }.getOrNull()

    /** The installed library (internal copy and the pack's), and the note: the next status is "build the game". */
    fun rebuild(dataDir: File, internalFilesDir: File) {
        for (f in listOf(
            File(internalFilesDir, "pack/libclaysong.so"),
            File(dataDir, "pack/libclaysong.so"),
            File(dataDir, "pack/libclaysong_lifted.so"),
        )) runCatching { f.delete() }
        runCatching { File(internalFilesDir, FILENAME).delete() }
    }
}
