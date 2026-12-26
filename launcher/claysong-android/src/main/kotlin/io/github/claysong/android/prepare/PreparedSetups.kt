// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.text.format.Formatter
import android.widget.Toast
import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import org.json.JSONObject
import java.io.File
import java.io.InputStream

/**
 * Prepared setups: one `programs-<key>.bin` (+ `.idx`) per cache key in `<dataDir>/cache`.
 *
 * Completion is known from `prepare_status.json` (the key being prepared) or from a small `setup-<key>.json`
 * copy of it recorded when a prepare finishes ([recordFinished]), so a finished setup stays known after another
 * key is prepared. Only `programs-<key>.*`, `setup-<key>.json` and a `prepare_status.json` naming the key are
 * ever deleted here: the pipeline state lists (recorded and shipped) and mesa_cache are never touched.
 */
object PreparedSetups {

    enum class State { READY, PARTIAL, STALE }

    data class Setup(
        val key: String,
        val bytes: Long,
        val lastUsedMs: Long,
        val state: State,
        val current: Boolean,
        /** The preset whose would-be env gives this key, or null ("Other settings"). */
        val tier: PresetCatalog.PresetTier?,
    )

    sealed class ImportOutcome {
        data class Imported(val key: String) : ImportOutcome()
        object NotFound : ImportOutcome()
        object BadKey : ImportOutcome()
        object BadDriver : ImportOutcome()
    }

    private val PROGRAMS_BIN = Regex("""programs-([A-Za-z0-9_]+)\.bin""")
    private const val PROBE_ENV_FILENAME = "setups_probe_env.txt"

    fun cacheDir(dataDir: File): File = File(dataDir, ShaderCacheManager.CACHE_DIRNAME)
    private fun binFile(cacheDir: File, key: String) = ShaderCacheManager.programCacheFile(cacheDir, key)
    private fun idxFile(cacheDir: File, key: String) = File(cacheDir, "programs-$key.idx")
    private fun recordFile(cacheDir: File, key: String) = File(cacheDir, "setup-$key.json")

    private fun readJson(file: File): JSONObject? =
        if (file.isFile) runCatching { JSONObject(file.readText(Charsets.UTF_8)) }.getOrNull() else null

    /** The freshest completion record for [key]: prepare_status.json if it names the key, else setup-<key>.json. */
    private fun recordFor(cacheDir: File, key: String): JSONObject? =
        readJson(File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME))
            ?.takeIf { it.optString("cache_key").trim() == key }
            ?: readJson(recordFile(cacheDir, key))

    private fun isStale(rec: JSONObject, live: EngineApiBridge.LiveCacheKey?): Boolean {
        if (live == null) return false
        val driver = rec.optString("driver_build_id").trim()
        val engine = rec.optString("engine_build_id").trim()
        return (driver.isNotEmpty() && driver != live.driverBuildId) ||
            (engine.isNotEmpty() && live.engineBuildId.isNotEmpty() && engine != live.engineBuildId)
    }

    private fun isDone(rec: JSONObject): Boolean =
        rec.optString("phase").trim() == "done" && rec.optInt("rc", -1) == 0 &&
            rec.optInt("failed_count", 1) == 0 && rec.optInt("cut_short", 0) == 0 && rec.optInt("programs_count", 0) > 0

    /** Every program cache in [cacheDir], newest first. [presetKeys] maps cache key -> preset. */
    fun scan(
        cacheDir: File,
        live: EngineApiBridge.LiveCacheKey?,
        presetKeys: Map<String, PresetCatalog.PresetTier> = emptyMap(),
    ): List<Setup> {
        val keys = cacheDir.listFiles()?.mapNotNull { PROGRAMS_BIN.matchEntire(it.name)?.groupValues?.get(1) }.orEmpty()
        return keys.map { key ->
            val bin = binFile(cacheDir, key)
            val idx = idxFile(cacheDir, key)
            val rec = recordFor(cacheDir, key)
            val state = when {
                rec != null && isStale(rec, live) -> State.STALE
                rec != null && isDone(rec) -> State.READY
                else -> State.PARTIAL
            }
            Setup(
                key = key,
                bytes = bin.length() + idx.length(),
                lastUsedMs = maxOf(bin.lastModified(), idx.lastModified()),
                state = state,
                current = live?.cacheKey == key,
                tier = presetKeys[key],
            )
        }.sortedByDescending { it.lastUsedMs }
    }

    /** Deletes one setup; returns the bytes freed. A prepare_status.json naming the key goes with it. */
    fun delete(cacheDir: File, key: String): Long {
        if (!key.matches(Regex("[A-Za-z0-9_]+"))) return 0L
        var freed = 0L
        for (f in listOf(binFile(cacheDir, key), idxFile(cacheDir, key))) {
            val len = f.length()
            if (f.isFile && f.delete()) freed += len
        }
        recordFile(cacheDir, key).delete()
        val status = File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)
        if (readJson(status)?.optString("cache_key")?.trim() == key) status.delete()
        return freed
    }

    /** What "Clean up" removes: every Stale or Partial setup except the Current one. */
    fun cleanupCandidates(setups: List<Setup>): List<Setup> = setups.filter { !it.current && it.state != State.READY }

    /** Removes [cleanupCandidates]; returns the bytes freed. */
    fun cleanup(cacheDir: File, setups: List<Setup>): Long = cleanupCandidates(setups).sumOf { delete(cacheDir, it.key) }

    /**
     * The completion record that makes [live]'s key playable without a prepare: finished, made by the live driver and
     * engine build, its program file present. Null when there is none.
     */
    fun finishedRecordFile(cacheDir: File, live: EngineApiBridge.LiveCacheKey): File? {
        if (binFile(cacheDir, live.cacheKey).length() <= 0L) return null
        val file = recordFile(cacheDir, live.cacheKey)
        val rec = readJson(file) ?: return null
        val driver = rec.optString("driver_build_id").trim()
        return file.takeIf {
            rec.optString("cache_key").trim() == live.cacheKey && isDone(rec) && !isStale(rec, live) && driver == live.driverBuildId
        }
    }

    /** Least recently used setup that may be removed for space, never the Current one. */
    fun lruCandidate(setups: List<Setup>): Setup? = setups.filter { !it.current }.minByOrNull { it.lastUsedMs }

    /**
     * Records the finished prepare named by prepare_status.json as `setup-<key>.json` (with the engine build id),
     * so the setup stays known as Ready when another key is prepared later. Called after a successful prepare.
     */
    fun recordFinished(cacheDir: File) {
        runCatching {
            val status = readJson(File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME)) ?: return
            val key = status.optString("cache_key").trim()
            if (key.isEmpty() || !isDone(status)) return
            val envFile = File(cacheDir.parentFile, EngineConfigWriter.ENV_FILENAME)
            EngineApiBridge.queryCacheKey(envFile.absolutePath)?.takeIf { it.cacheKey == key }?.let {
                status.put("engine_build_id", it.engineBuildId)
            }
            recordFile(cacheDir, key).writeText(status.toString(), Charsets.UTF_8)
        }
    }

    data class HousekeepResult(val staleFreed: Long, val lruRemoved: List<Setup>)

    /**
     * Deletes Stale setups, then the least recently used ones while free space is under [minFreeBytes]; only when the
     * live key is known and its own setup is prepared and Ready, otherwise deletes nothing.
     */
    fun housekeep(
        cacheDir: File,
        live: EngineApiBridge.LiveCacheKey?,
        presetKeys: Map<String, PresetCatalog.PresetTier>,
        freeBytes: () -> Long,
        minFreeBytes: Long = PrepareJobService.MIN_SHADER_PREPARE_FREE_BYTES,
    ): HousekeepResult {
        recordFinished(cacheDir)
        // Without the engine's live key nothing can be judged Stale or Current: leave everything alone.
        // Nor when the live key is not itself prepared and Ready: a live key that changed only because the configured
        // driver failed to load (the query then probes the stock driver) would make the user's only prepared setup look
        // Stale (incident 2026-12-13, a 214 MB setup deleted at app start). Stale setups stay until the user removes
        // them from the Prepared setups screen; with the Current one Ready, nothing deleted below is the last Ready one.
        if (live == null || !ShaderCacheManager.isKeyPrepared(cacheDir, live)) return HousekeepResult(0L, emptyList())
        val staleFreed = scan(cacheDir, live, presetKeys)
            .filter { it.state == State.STALE && !it.current }
            .sumOf { delete(cacheDir, it.key) }
        val removed = mutableListOf<Setup>()
        while (freeBytes() < minFreeBytes) {
            val victim = lruCandidate(scan(cacheDir, live, presetKeys)) ?: break
            delete(cacheDir, victim.key)
            removed += victim
        }
        // setup-<key>.json left behind by pruneOldProgramCaches
        cacheDir.listFiles()?.forEach { f ->
            val key = Regex("""setup-([A-Za-z0-9_]+)\.json""").matchEntire(f.name)?.groupValues?.get(1)
            if (key != null && !binFile(cacheDir, key).isFile) f.delete()
        }
        return HousekeepResult(staleFreed, removed)
    }

    /**
     * Imports `programs-<key>.bin` + `.idx` (+ optional prepare_status.json) from a PC folder. [files] maps file
     * name -> opener. The key must be the live key or one preset's key; a status file must name the live driver.
     */
    fun import(
        files: Map<String, () -> InputStream>,
        cacheDir: File,
        live: EngineApiBridge.LiveCacheKey?,
        presetKeys: Map<String, PresetCatalog.PresetTier>,
    ): ImportOutcome {
        val key = files.keys.firstNotNullOfOrNull { PROGRAMS_BIN.matchEntire(it)?.groupValues?.get(1) }
            ?.takeIf { "programs-$it.idx" in files } ?: return ImportOutcome.NotFound
        val status = files[ShaderCacheManager.PREPARE_STATUS_FILENAME]?.let { open ->
            runCatching { JSONObject(open().use { it.readBytes().toString(Charsets.UTF_8) }) }.getOrNull()
        }?.takeIf { it.optString("cache_key").trim() == key }
        if (live == null) return ImportOutcome.BadKey
        val driver = status?.optString("driver_build_id")?.trim().orEmpty()
        if (driver.isNotEmpty() && driver != live.driverBuildId) return ImportOutcome.BadDriver
        if (key != live.cacheKey && key !in presetKeys) return ImportOutcome.BadKey

        cacheDir.mkdirs()
        for (name in listOf("programs-$key.bin", "programs-$key.idx")) {
            val tmp = File(cacheDir, "$name.import")
            files.getValue(name)().use { input -> tmp.outputStream().use { input.copyTo(it, 65536) } }
            if (!tmp.renameTo(File(cacheDir, name))) {
                tmp.delete()
                error("could not install $name")
            }
        }
        if (status != null) {
            recordFile(cacheDir, key).writeText(status.toString(), Charsets.UTF_8)
            // The Current setup becomes playable right away (the readiness gate reads prepare_status.json).
            if (key == live.cacheKey && isDone(status)) {
                File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText(status.toString(), Charsets.UTF_8)
            }
        }
        return ImportOutcome.Imported(key)
    }

    // --- Android glue ---

    fun liveKey(dataDir: File, internalFilesDir: File): EngineApiBridge.LiveCacheKey? =
        EngineApiBridge.queryCacheKey(File(dataDir, EngineConfigWriter.ENV_FILENAME).absolutePath, internalFilesDir)

    /**
     * Cache key of each preset at its catalog values, computed by the engine from the env the app would write for it
     * (paths and driver taken from the live env.txt).
     */
    fun presetKeys(dataDir: File, internalFilesDir: File): Map<String, PresetCatalog.PresetTier> {
        val liveEnv = runCatching {
            EngineConfigWriter.parseEnvTxt(File(dataDir, EngineConfigWriter.ENV_FILENAME).readText(Charsets.UTF_8))
        }.getOrDefault(emptyMap())
        val probe = File(dataDir, PROBE_ENV_FILENAME)
        val out = LinkedHashMap<String, PresetCatalog.PresetTier>()
        try {
            for (tier in PresetCatalog.PresetTier.entries) {
                // ponytail: catalog values on the default device class; a customised preset shows as its tier only
                // when it is the Current one. Add the user's per-tier overrides here if presets start keeping them.
                var preset = PresetCatalog.presetFor(PresetCatalog.DeviceClass.SD_8_ELITE, tier)
                liveEnv["CLAYSONG_DRIVER"]?.takeIf { it.isNotBlank() }?.let { preset = preset.copy(driverFilename = it) }
                val content = EngineConfigWriter.serialize(
                    preset = preset,
                    nupPath = liveEnv["HOS_NUP_PATH"],
                    cacheDir = cacheDir(dataDir),
                    dataDirOverride = liveEnv["CLAYSONG_DATA_DIR"],
                    imagePathOverride = liveEnv["CLAYSONG_IMAGE_PATH"],
                    shaderCacheDir = liveEnv["CLAYSONG_SHADER_CACHE"]?.let(::File),
                )
                probe.writeText(content, Charsets.UTF_8)
                EngineApiBridge.queryCacheKey(probe.absolutePath, internalFilesDir)?.let { out.putIfAbsent(it.cacheKey, tier) }
            }
        } catch (e: Exception) {
            android.util.Log.w("Claysong", "preset cache keys not computed: $e")
        } finally {
            probe.delete()
        }
        return out
    }

    /** Display name of a preset (`preset_<stringKey>_name`), or "Other settings". */
    fun label(context: Context, tier: PresetCatalog.PresetTier?): String {
        if (tier == null) return context.getString(R.string.setups_other)
        val id = context.resources.getIdentifier("preset_${tier.stringKey}_name", "string", context.packageName)
        return if (id != 0) context.getString(id) else tier.name
    }

    /**
     * App-start housekeeping on a background thread: when the Current setup is Ready, removes Stale setups and, when
     * free space is under the app's minimum, the least recently used non-current ones; posts a short notice for what
     * was removed.
     */
    fun housekeepAsync(context: Context, dataDir: File) {
        val app = context.applicationContext
        Thread({
            runCatching {
                val res = housekeep(
                    cacheDir = cacheDir(dataDir),
                    live = liveKey(dataDir, app.filesDir),
                    presetKeys = presetKeys(dataDir, app.filesDir),
                    freeBytes = { dataDir.usableSpace },
                )
                val notes = mutableListOf<String>()
                if (res.staleFreed > 0L) {
                    notes += app.getString(R.string.setups_auto_cleaned, Formatter.formatShortFileSize(app, res.staleFreed))
                }
                res.lruRemoved.forEach { notes += app.getString(R.string.setups_lru_removed, label(app, it.tier)) }
                if (notes.isNotEmpty()) {
                    Handler(Looper.getMainLooper()).post { Toast.makeText(app, notes.joinToString("\n"), Toast.LENGTH_LONG).show() }
                }
            }.onFailure { android.util.Log.w("Claysong", "setup housekeeping failed: $it") }
        }, "claysong-setups").start()
    }
}
