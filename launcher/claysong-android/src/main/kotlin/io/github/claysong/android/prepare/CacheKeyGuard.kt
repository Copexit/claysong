// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.EngineConfigWriter
import java.io.File

/**
 * Rule: a settings change that moves the shader cache key off a prepared cache asks first. The
 * candidate `env.txt` is written beside the real one ([CANDIDATE_ENV_FILENAME], the engine reads the data folder from the
 * file's path) and its key compared with the prepared one.
 */
object CacheKeyGuard {

    const val CANDIDATE_ENV_FILENAME = "env_candidate.txt"

    enum class Decision {
        /** Nothing to ask: nothing prepared yet, the engine gave no key, the key stays, or the new key is prepared too. */
        APPLY,

        /** A one-time preparation is needed; the current cache is kept. */
        CONFIRM,

        /** A one-time preparation is needed and there is no room to keep both caches: the current one is replaced. */
        CONFIRM_REPLACE,
    }

    fun check(
        dataDir: File,
        candidateEnv: String,
        internalFilesDir: File? = null,
        cacheDir: File = File(dataDir, ShaderCacheManager.CACHE_DIRNAME),
        freeBytes: (File) -> Long = { it.usableSpace },
    ): Decision {
        val prepared = ShaderCacheManager.preparedCacheKey(cacheDir) ?: return Decision.APPLY
        // (the query loads the renderer and runs one at a time: a change of settings outside the key skips it)
        val current = File(dataDir, EngineConfigWriter.ENV_FILENAME)
        if (current.isFile && onlyNonKeyChanges(current.readText(Charsets.UTF_8), candidateEnv)) return Decision.APPLY
        val file = File(dataDir, CANDIDATE_ENV_FILENAME)
        val live = try {
            file.writeText(candidateEnv, Charsets.UTF_8)
            EngineApiBridge.queryCacheKey(file.absolutePath, internalFilesDir)
        } finally {
            file.delete()
        }
        if (live == null || live.cacheKey == prepared || ShaderCacheManager.isKeyPrepared(cacheDir, live)) return Decision.APPLY
        return if (ShaderCacheManager.roomForAnotherCache(cacheDir, prepared, freeBytes)) Decision.CONFIRM else Decision.CONFIRM_REPLACE
    }

    /**
     * env.txt names the shader cache key never reads (gpu/vk/cache_key_canon.h reads the RX_VK_* and EDEN_NX2_* switches,
     * the driver and CLAYSONG_SET's kRenderSettings): the game's own options, display, HUD, input. Any other change asks
     * the engine.
     */
    private val NON_KEY_ENV = setOf(
        "RX_VK_PERF_HUD", "RX_VK_SGSR", "RX_VK_SGSR_PRESENT", "RX_VK_UPSCALER", "RX_VK_SHARPNESS",
        "CLAYSONG_FRAME_RATE_VOTE", "CLAYSONG_RUMBLE_MODE", "CLAYSONG_GYRO_ENABLED", "CLAYSONG_GYRO_SENSITIVITY",
        "CLAYSONG_INPUT_MODE",
    )

    /** kRenderSettings: the CLAYSONG_SET entries the key reads. */
    private fun isKeySetEntry(key: String) =
        key.startsWith("system/renderer-settings:") || key == "system/developer:robust_buffers"

    private fun parse(env: String): Map<String, String> = env.lineSequence()
        .mapNotNull { line -> line.indexOf('=').takeIf { it > 0 }?.let { line.substring(0, it).trim() to line.substring(it + 1) } }
        .toMap()

    private fun keySet(value: String?): Map<String, String> = value.orEmpty().split(',')
        .mapNotNull { e -> e.indexOf('=').takeIf { it > 0 }?.let { e.substring(0, it).trim() to e.substring(it + 1).trim() } }
        .filter { isKeySetEntry(it.first) }.toMap()

    internal fun onlyNonKeyChanges(currentEnv: String, candidateEnv: String): Boolean {
        val a = parse(currentEnv)
        val b = parse(candidateEnv)
        return (a.keys + b.keys).all { name ->
            a[name] == b[name] || name.startsWith("HOS_") || name in NON_KEY_ENV ||
                (name == "CLAYSONG_SET" && keySet(a[name]) == keySet(b[name]))
        }
    }
}
