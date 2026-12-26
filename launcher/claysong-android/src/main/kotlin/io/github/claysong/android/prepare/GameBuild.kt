// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import android.content.Context
import io.github.claysong.android.R
import android.os.StatFs
import android.system.Os
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.util.concurrent.atomic.AtomicBoolean
import java.util.zip.ZipInputStream

/**
 * The game library built on the phone from the player's .nup, no PC (the first step of the prepare when no pack is
 * installed). The Rust builder ([NativeBuilderBridge.buildGame]) lifts the game and runs the APK's LLVM
 * (`libllvm_exec.so`, one clang + lld executable picked by its name) against the toolchain the APK carries in
 * `assets/claysong-toolchain.zip` (sysroot, clang headers, the engine's archives, the tree data the lift reads).
 *
 * The phone may only exec from nativeLibraryDir (app data is noexec), so `<filesDir>/toolchain/clang` and `ld.lld` are
 * symlinks to the executable there, made again at every build (the folder moves with an app update). The build is
 * resumable: its work folder keeps the finished objects, `<work>/cancel` stops it between units (pause, cancel, heat),
 * and starting it again goes on where it stopped. The library is linked straight into internal storage
 * (`<filesDir>/game_build_out`), so the install moves it into place instead of copying 0.5 GB. Once it is linked and is
 * an AArch64 ELF, `<work>/linked` is written and the objects, the lift and the exefs go at once (0.7 GB): a pause or a
 * stopped process after that goes straight to the install. The image and the library go into `<dataDir>/pack` through
 * [PackImporter], as a pack imported from a PC does; the toolchain is removed after (unpacked again when needed).
 *
 * "Optimize for this phone" (experimental, [requestOptimize]): `<work>/optimize` asks the builder for the phone's own
 * core and the measured profile (android-seed game.rs `Optimize`, the profile in the toolchain's `pgo/`); the compile
 * takes about twice as long (its units at -O2). It stays with the work folder, so a resumed build goes on as it
 * started. When the optimized build fails (not a pause or a cancel), the normal build runs at once and the pack says so.
 */
object GameBuild {
    const val EXEC_LIB = "libllvm_exec.so"
    const val ASSET = "claysong-toolchain.zip"
    const val VERSION_ASSET = "claysong-toolchain.version"
    const val TOOLCHAIN_DIRNAME = "toolchain"
    const val WORK_DIRNAME = "game_build"
    const val PROGRESS_FILENAME = "game_build_progress.json"

    /** The game build's running time over its earlier starts ("base") and in all ("total"): the builder's clock restarts. */
    const val ELAPSED_FILENAME = "game_build_elapsed.json"
    const val OPTIMIZE_FILENAME = "optimize"
    private const val OPTIMIZE_FAILED_FILENAME = "optimize_failed.txt"
    private const val STAMP = ".version"
    /** In the work folder once the library is linked and checked: the intermediates are gone, the install is what is left. */
    const val LINKED_FILENAME = "linked"
    private const val LIB_FILENAME = "libclaysong.so"
    /** The library's folder in internal storage (the pack's own file system: the install renames it, no copy). */
    const val LIB_OUT_DIRNAME = "game_build_out"

    /**
     * Free storage the whole preparation needs from an empty start: the game build, the seed and the shader prepare.
     * Measured on a test phone: 3.83 GB of /data used at the lowest point,
     * which is the end of the prepare. Less what no longer stays (library copy 0.53, toolchain 0.16, program cache copy
     * 0.20, the seed 0.57 let go before the driver's cache step) that end is ~2.89 GB; plus the same ~0.67 GB margin. A
     * prepare cut short by the memory floor keeps the seed: its end, ~3.47 GB, is still under this. What the build already
     * wrote counts toward it on a resume.
     */
    const val MIN_FREE_BYTES = 3_600_000_000L

    /** The builder's return codes (android-seed game.rs). */
    const val RC_CANCEL = -6
    const val ERROR_CODE_TOOLCHAIN = -101
    const val ERROR_CODE_KILLED = -102
    /** The .nup could not be read (the seed builder's own code for it, RC_INDEX): [PrepareJobService.formatSeedBuildErrorMessage]. */
    const val ERROR_CODE_DUMP = -2

    /** The compile and linking after the lifted units (`c` + `linking`), seconds: added to the compile's ETA. */
    private const val TAIL_SECONDS = 180L

    /** Test hook standing in for the native build (same arguments as [NativeBuilderBridge.nativeBuildGame]). */
    @Volatile
    var testBuildGameProvider: ((nup: String, work: String, out: String, jobs: Int, progress: String, toolchain: String) -> Int)? = null

    /** Asks the next game build for this phone ([on]) or the normal build (`<dataDir>/game_build/optimize`), anew. */
    fun requestOptimize(dataDir: File, on: Boolean) {
        val work = File(dataDir, WORK_DIRNAME).apply { mkdirs() }
        File(work, OPTIMIZE_FAILED_FILENAME).delete()
        val marker = File(work, OPTIMIZE_FILENAME)
        if (on) runCatching { marker.createNewFile() } else marker.delete()
    }

    fun isOptimizeRequested(dataDir: File): Boolean = File(File(dataDir, WORK_DIRNAME), OPTIMIZE_FILENAME).isFile

    /**
     * The installed pack's build, for the result and About: "Optimized for this phone", the fallback's message, or
     * null (a normal build, or a pack from a PC).
     */
    fun optimizationNote(context: Context, dataDir: File): String? {
        val meta = runCatching { JSONObject(File(dataDir, "pack/pack_meta.json").readText(Charsets.UTF_8)) }.getOrNull()
        return when {
            meta == null -> null
            meta.optBoolean("optimized_for_phone") -> context.getString(R.string.build_optimized)
            meta.has("optimize_failed") -> context.getString(R.string.build_optimize_fallback)
            else -> null
        }
    }

    /** Whether this APK can build the game (its LLVM is installed beside the app's libraries). */
    fun isShipped(nativeLibDir: File?): Boolean =
        testBuildGameProvider != null || (nativeLibDir != null && File(nativeLibDir, EXEC_LIB).isFile)

    /** Whether a game library and its image are installed (a pack built here or imported). */
    fun isInstalled(dataDir: File, internalFilesDir: File?): Boolean =
        PackImporter.resolveInstalledGameLib(dataDir, internalFilesDir) != null &&
            File(dataDir, PackImporter.GAME_IMAGE_FILENAME).isFile

    /** Unpacks [input] (a zip) into [dir]; names leaving [dir] are refused. */
    fun unzip(input: InputStream, dir: File) {
        val root = dir.canonicalFile
        ZipInputStream(input.buffered()).use { zip ->
            while (true) {
                val e = zip.nextEntry ?: break
                val f = File(root, e.name).canonicalFile
                require(f.path.startsWith(root.path + File.separator)) { "bad entry ${e.name}" }
                if (e.isDirectory) {
                    f.mkdirs()
                } else {
                    f.parentFile?.mkdirs()
                    f.outputStream().use { zip.copyTo(it, 1 shl 16) }
                }
            }
        }
    }

    /** `<filesDir>/toolchain`: unpacked from the asset when its version changed, then clang and ld.lld linked to [exec]. */
    fun prepareToolchain(context: Context, filesDir: File, exec: File): File {
        val dir = File(filesDir, TOOLCHAIN_DIRNAME)
        val version = context.assets.open(VERSION_ASSET).use { it.readBytes().toString(Charsets.UTF_8).trim() }
        if (runCatching { File(dir, STAMP).readText().trim() }.getOrNull() != version) {
            val tmp = File(filesDir, "$TOOLCHAIN_DIRNAME.tmp").apply { deleteRecursively() }
            context.assets.open(ASSET).use { unzip(it, tmp) }
            File(tmp, STAMP).writeText(version)
            dir.deleteRecursively()
            check(tmp.renameTo(dir)) { "could not place the toolchain" }
        }
        for (name in listOf("clang", "ld.lld")) {
            val linking = File(dir, name)
            linking.delete()
            Os.symlink(exec.absolutePath, linking.absolutePath)
        }
        return dir
    }

    /** The builder's progress file: a step under way, or (`phase` "done") the result. */
    data class Progress(
        val phase: String,
        val step: Int,
        val steps: Int,
        val done: Long,
        val total: Long,
        val seconds: Double,
        val rc: Int? = null,
        val code: String? = null,
        val error: String? = null,
    ) {
        /** The whole game build's percent: exefs, image and lift 0-5, the units 5-90, the generated C 90-95, the linking 95-99. */
        val percent: Int
            get() {
                val f = if (total > 0) done.coerceIn(0, total).toDouble() / total else 0.0
                return when (phase) {
                    "exefs", "image" -> 0
                    "lift" -> (f * 5).toInt()
                    "compile" -> 5 + (f * 85).toInt()
                    "c" -> 90 + (f * 5).toInt()
                    "linking" -> 95 + (f * 4).toInt()
                    "done" -> if (rc == 0) 100 else 0
                    else -> 0
                }
            }
    }

    /**
     * Seconds the game build has run since it first began, its starts before a pause or a stopped app included (the time
     * stopped not): the earlier starts' time plus the builder's own clock. -1 when unknown.
     */
    fun elapsedSeconds(dataDir: File): Double {
        val work = File(dataDir, WORK_DIRNAME)
        val (base, total) = readElapsed(work)
        val now = readProgress(File(work, PROGRESS_FILENAME))?.seconds ?: -1.0
        return if (now >= 0.0) base + now else if (total > 0.0) total else -1.0
    }

    private fun readElapsed(work: File): Pair<Double, Double> = runCatching {
        JSONObject(File(work, ELAPSED_FILENAME).readText()).let { it.optDouble("base", 0.0) to it.optDouble("total", 0.0) }
    }.getOrDefault(0.0 to 0.0)

    private fun writeElapsed(work: File, base: Double, total: Double) {
        runCatching { File(work, ELAPSED_FILENAME).writeText(JSONObject().put("base", base).put("total", total).toString()) }
    }

    fun readProgress(file: File): Progress? = runCatching {
        val j = JSONObject(file.readText(Charsets.UTF_8))
        Progress(
            phase = j.optString("phase"),
            step = j.optInt("step"),
            steps = j.optInt("steps"),
            done = j.optLong("done"),
            total = j.optLong("total"),
            seconds = j.optDouble("seconds", -1.0),
            rc = if (j.has("rc") && !j.isNull("rc")) j.getInt("rc") else null,
            code = j.optString("code").takeIf { it.isNotBlank() && !j.isNull("code") },
            error = j.optString("error").takeIf { it.isNotBlank() && !j.isNull("error") },
        )
    }.getOrNull()

    private fun freeBytes(dir: File, request: PrepareBuilderBackend.BuildRequest): Long =
        request.availableBytesProvider?.invoke(dir)
            ?: runCatching { StatFs(dir.absolutePath).availableBytes }.getOrDefault(Long.MAX_VALUE)

    /** Bytes of the files under [dir] (0 when it is not there). */
    internal fun bytesIn(dir: File?): Long =
        dir?.walkTopDown()?.filter { it.isFile }?.sumOf { it.length() } ?: 0L

    /** What is still missing for the whole preparation: [MIN_FREE_BYTES] less what this build already wrote, less the free. */
    private fun missingBytes(work: File, request: PrepareBuilderBackend.BuildRequest): Long =
        MIN_FREE_BYTES - bytesIn(work) - bytesIn(libOutDir(request)) - freeBytes(work, request)

    private fun libOutDir(request: PrepareBuilderBackend.BuildRequest): File? =
        request.internalFilesDir?.let { File(it, LIB_OUT_DIRNAME) }

    private fun lowStorage(dir: File, request: PrepareBuilderBackend.BuildRequest) =
        PrepareBuilderBackend.BuildResult.Failed(
            reason = "Not enough free storage to build and prepare the game (need ${MIN_FREE_BYTES / 1_000_000L} MB free).",
            errorCode = NativePrepareBuilderBackend.ERROR_CODE_LOW_STORAGE,
            missingBytes = missingBytes(dir, request).coerceAtLeast(1L),
        )

    /**
     * Builds the game library and installs it as a pack. Null when it is installed (the prepare goes on with the seed),
     * else why it stopped: paused (user or heat, it goes on from there), cancelled or failed.
     */
    fun run(request: PrepareBuilderBackend.BuildRequest): PrepareBuilderBackend.BuildResult? {
        val dataDir = request.dataDir
        val work = File(dataDir, WORK_DIRNAME).apply { mkdirs() }
        // (refused before any work, with what is missing: never a full storage half way through the prepare)
        if (missingBytes(work, request) > 0L) return lowStorage(work, request)
        val out = File(work, "out").apply { mkdirs() }
        val libOut = (libOutDir(request) ?: out).apply { mkdirs() }
        val linked = File(work, LINKED_FILENAME)
        if (!linked.isFile) build(request, work, out, libOut)?.let { return it }
        // (a process stopped between the install's move and its commit: the library back where the install takes it)
        val lib = File(libOut, LIB_FILENAME)
        if (!lib.isFile) request.internalFilesDir?.let { File(it, "pack/$LIB_FILENAME.tmp").renameTo(lib) }
        // (a full storage while the pack is written is said as such, never as a died process)
        val installed = try {
            install(work, out, lib, dataDir, request.internalFilesDir, request.nativeLibDir, linked.readText().trim().ifEmpty { null })
        } catch (e: java.io.IOException) {
            if (io.github.claysong.android.DiskFull.error(e)) return lowStorage(work, request) else throw e
        }
        val full = installed is PrepareBuilderBackend.BuildResult.Failed && io.github.claysong.android.DiskFull.text(installed.reason)
        if (full) return lowStorage(work, request)
        if (installed == null) {
            if (libOut != out) libOut.deleteRecursively()
            // (0.16 GB the game no longer needs: unpacked again from the APK by the next build that does)
            request.context?.let { File(it.filesDir, TOOLCHAIN_DIRNAME).deleteRecursively() }
        }
        return installed
    }

    /**
     * The builder's run up to the linked library, then [LINKED_FILENAME] and the intermediates removed. Null when linked,
     * else why it stopped.
     */
    private fun build(
        request: PrepareBuilderBackend.BuildRequest,
        work: File,
        out: File,
        libOut: File,
    ): PrepareBuilderBackend.BuildResult? {
        val dataDir = request.dataDir
        val provider = testBuildGameProvider
        val toolchain = if (provider != null) {
            File(work, "toolchain-test").apply { mkdirs() }
        } else {
            val ctx = request.context
            val exec = request.nativeLibDir?.let { File(it, EXEC_LIB) }
            if (ctx == null || exec == null || !exec.isFile) {
                return PrepareBuilderBackend.BuildResult.Failed("The game build's compiler is not in this app.", ERROR_CODE_TOOLCHAIN)
            }
            try {
                prepareToolchain(ctx, ctx.filesDir, exec)
            } catch (t: Throwable) {
                if (missingBytes(work, request) > 0L) return lowStorage(work, request)
                return PrepareBuilderBackend.BuildResult.Failed("The game build's tools could not be unpacked: $t", ERROR_CODE_TOOLCHAIN)
            }
        }

        // (this start's clock begins at 0: what the earlier starts ran is kept beside it)
        val elapsedBase = readElapsed(work).second
        writeElapsed(work, elapsedBase, elapsedBase)
        val progressFile = File(work, PROGRESS_FILENAME).apply { delete() }
        val cancelFile = File(work, "cancel")
        val eta = PrepareEtaEstimator()
        val heat = AtomicBoolean(false)
        val stop = AtomicBoolean(false)
        val poller = Thread({
            var last: Progress? = null
            while (!stop.get()) {
                // (pause, cancel and heat all stop the build between units; starting it again goes on from there)
                if (!cancelFile.exists()) {
                    heat.set(PrepareJobService.evaluateThermalStatus(request.thermalStatusProvider()) ==
                        PrepareJobService.ThermalPolicyAction.PAUSE_FOR_HEAT)
                    if (heat.get() || request.isPaused() || PrepareJobService.isCancelFlagSet(dataDir)) {
                        runCatching { cancelFile.createNewFile() }
                    }
                }
                val p = readProgress(progressFile)
                if (p != null && p != last && p.phase != "done" && !cancelFile.exists()) {
                    last = p
                    val ran = if (p.seconds >= 0.0) elapsedBase + p.seconds else -1.0
                    if (ran >= 0.0) writeElapsed(work, elapsedBase, ran)
                    // (a start after a pause or a stopped app: the rate so far until this start has its own minute)
                    val sofar = if (elapsedBase > 0.0 && ran > 0.0 && p.done > 0 && p.total > p.done) {
                        ((p.total - p.done) * ran / p.done).toLong() + TAIL_SECONDS
                    } else {
                        -1L
                    }
                    val etaSeconds = if (p.phase == "compile") {
                        eta.updateSeconds(p.phase, p.done, p.total)?.plus(TAIL_SECONDS) ?: sofar
                    } else {
                        -1L
                    }
                    request.onGameProgress?.invoke(p, etaSeconds)
                }
                try {
                    Thread.sleep(request.progressPollIntervalMs.coerceAtLeast(10L))
                } catch (_: InterruptedException) {
                    break
                }
            }
        }, "claysong-game-build-poller").apply {
            isDaemon = true
            start()
        }

        val nup = request.dumpPath
        val jobs = request.jobs.coerceIn(1, 6)
        val rc = try {
            if (provider != null) {
                provider(nup, work.absolutePath, libOut.absolutePath, jobs, progressFile.absolutePath, toolchain.absolutePath)
            } else {
                NativeBuilderBridge.buildGame(nup, work.absolutePath, libOut.absolutePath, jobs, progressFile.absolutePath, toolchain.absolutePath)
            }
        } finally {
            stop.set(true)
            poller.interrupt()
            runCatching { poller.join(2_000L) }
        }
        val result = readProgress(progressFile)
        if (rc != 0 && rc != RC_CANCEL && request.optimizeForPhone) {
            // (the optimized build failed: the normal one at once, the reason kept for the pack)
            File(work, OPTIMIZE_FILENAME).delete()
            File(work, OPTIMIZE_FAILED_FILENAME).writeText("rc=$rc ${result?.code.orEmpty()} ${result?.error.orEmpty()}".trim())
            return build(request.copy(optimizeForPhone = false), work, out, libOut)
        }
        if (rc == RC_CANCEL) {
            return when {
                PrepareJobService.isCancelFlagSet(dataDir) -> PrepareBuilderBackend.BuildResult.Failed("Cancelled")
                heat.get() -> PrepareBuilderBackend.BuildResult.Paused("Paused for device heat while building the game", thermal = true)
                request.isPaused() -> PrepareBuilderBackend.BuildResult.Paused("Paused while building the game", thermal = false)
                // (Resume came while the pause was still letting the running units finish: the stop is stale, go on;
                // the builder drops <work>/cancel at its start and keeps the finished objects)
                else -> build(request, work, out, libOut)
            }
        }
        if (rc != 0) {
            val error = result?.error.orEmpty()
            return when {
                io.github.claysong.android.DiskFull.text(error) || result?.code == "disk_full" -> lowStorage(work, request)
                // (the .nup moved, deleted, on a card taken out, or damaged: Home asks for it again)
                result?.code == "dump_unreadable" ->
                    PrepareBuilderBackend.BuildResult.Failed("Game build failed: $error", ERROR_CODE_DUMP)
                result?.code == "no_toolchain" ->
                    PrepareBuilderBackend.BuildResult.Failed("Game build failed: $error", ERROR_CODE_TOOLCHAIN)
                // (a compiler the system stopped for memory, even alone)
                error.contains("signal: 9") || error.contains("SIGKILL") ->
                    PrepareBuilderBackend.BuildResult.Failed("Game build stopped by the system: $error", ERROR_CODE_KILLED)
                else -> PrepareBuilderBackend.BuildResult.Failed(
                    "Game build failed (rc=$rc${result?.code?.let { ", code=$it" } ?: ""})${if (error.isNotBlank()) ": $error" else ""}",
                    rc,
                )
            }
        }
        // (linked: checked, the image staged beside the pack's files, the mark written, then the intermediates freed)
        val lib = File(libOut, LIB_FILENAME)
        val image = File(work, "image/image.bin")
        val staged = File(out, PackImporter.GAME_IMAGE_FILENAME)   // (already there after a stop between this and the mark)
        if (!lib.isFile || !PackImporter.isValidAarch64Elf(lib) || !(image.isFile || staged.isFile)) {
            return PrepareBuilderBackend.BuildResult.Failed("The game build ended without its library or image.")
        }
        if (image.isFile && !image.renameTo(staged)) {
            return PrepareBuilderBackend.BuildResult.Failed("Could not stage the game image.")
        }
        File(work, LINKED_FILENAME).writeText(optimizedFor(progressFile).orEmpty())
        val keep = setOf(out.name, LINKED_FILENAME, OPTIMIZE_FILENAME, OPTIMIZE_FAILED_FILENAME, PROGRESS_FILENAME, "toolchain-test")
        work.listFiles().orEmpty().filter { it.name !in keep }.forEach { it.deleteRecursively() }
        return null
    }

    /** The builder's `-mcpu` when the build was optimized for this phone ("generic": the profile only), else null. */
    private fun optimizedFor(progressFile: File): String? = runCatching {
        JSONObject(progressFile.readText(Charsets.UTF_8)).let { if (it.isNull("optimized_for")) null else it.optString("optimized_for") }
    }.getOrNull()?.takeIf { it.isNotBlank() }

    /** The library and the image made, as a pack ([PackImporter.importFromDirectory]); the work folder freed after. */
    private fun install(
        work: File,
        out: File,
        lib: File,
        dataDir: File,
        internalFilesDir: File?,
        nativeLibDir: File?,
        optimizedFor: String?,
    ): PrepareBuilderBackend.BuildResult? {
        if (!lib.isFile || !File(out, PackImporter.GAME_IMAGE_FILENAME).isFile) {
            work.deleteRecursively()   // (nothing to install from: the next start builds again)
            return PrepareBuilderBackend.BuildResult.Failed("The game build ended without its library or image.")
        }
        val meta = JSONObject().apply {
            put("pack_format_version", PackImporter.EXPECTED_PACK_FORMAT_VERSION)
            put("engine_abi_version", "0.1.0")
            put("title_id", PackImporter.EXPECTED_TITLE_ID)
            put("update_version", 131072)
            put("lib_sha256", PackImporter.sha256File(lib))
            put("built_on", "phone")
            put("optimized_for_phone", optimizedFor != null)
            optimizedFor?.let { put("optimized_for", it) }
            runCatching { File(work, OPTIMIZE_FAILED_FILENAME).readText() }.getOrNull()?.let { put("optimize_failed", it) }
        }
        File(out, "pack_meta.json").writeText(meta.toString(2), Charsets.UTF_8)
        return when (val imported = PackImporter.importFromDirectory(out, dataDir, internalFilesDir, builtLib = lib)) {
            is PackImporter.ImportResult.Success -> {
                // (as the import from a PC: the drivers beside the library)
                if (internalFilesDir != null && nativeLibDir != null) {
                    runCatching { PackImporter.ensureTurnipDriverSymlinks(internalFilesDir, nativeLibDir) }
                }
                work.deleteRecursively()
                null
            }
            is PackImporter.ImportResult.Failed -> PrepareBuilderBackend.BuildResult.Failed("Installing the built game failed: ${imported.reason}")
        }
    }
}
