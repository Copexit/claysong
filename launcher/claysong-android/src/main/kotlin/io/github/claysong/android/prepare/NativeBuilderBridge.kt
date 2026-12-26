// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import android.util.Log
import java.io.File

/**
 * JNI bridge for the on-device Rust builder (`libclaysong_builder.so`): the shader seed (Stage A) and the game library
 * (Stage B, [buildGame]).
 *
 * Opens the player's `.nup`, builds the romfs index, runs `census()`, and writes
 * `<outDir>/claysong_shaders.bin` while reporting live JSON progress to `progressPath`.
 */
object NativeBuilderBridge {

    private const val RAM_12_GIB_BYTES: Long = 12L * 1024L * 1024L * 1024L

    @Volatile
    var isNativeLoaded: Boolean = false
        private set

    @Volatile
    private var loadAttempted: Boolean = false

    /**
     * Optional test hook for JVM / Robolectric unit tests to simulate `nativeBuildSeed`
     * without loading ARM64 `libclaysong_builder.so`. Reset to `null` in `@After`.
     */
    @Volatile
    var testBuildSeedProvider: ((nupPath: String, outDir: String, jobs: Int, progressPath: String) -> Int)? = null

    val isAvailable: Boolean
        get() = testBuildSeedProvider != null || tryLoadNativeLibrary()

    fun tryLoadNativeLibrary(): Boolean {
        if (isNativeLoaded) return true
        if (loadAttempted) return false
        synchronized(this) {
            if (isNativeLoaded) return true
            if (loadAttempted) return false
            loadAttempted = true
            return try {
                System.loadLibrary("claysong_builder")
                isNativeLoaded = true
                true
            } catch (e: UnsatisfiedLinkError) {
                Log.e("Claysong", "libclaysong_builder.so could not be loaded: $e", e)
                isNativeLoaded = false
                false
            }
        }
    }

    /**
     * RAM-aware worker count for on-device seed building:
     * returns `1` on `<= 12 GiB` devices (e.g. test phone) and `2` above `12 GiB`.
     */
    fun recommendedSeedBuildJobs(totalRamBytes: Long): Int =
        if (totalRamBytes <= RAM_12_GIB_BYTES) 1 else 2

    /**
     * Builds the romfs index and `claysong_shaders.bin` into [outDir] from [nupPath].
     * Returns `0` on success, or a non-zero error code (`-1` fail-closed if `libclaysong_builder.so`
     * is not present/loaded).
     */
    fun buildSeed(nupPath: String, outDir: String, jobs: Int, progressPath: File): Int {
        testBuildSeedProvider?.let { provider ->
            return provider(nupPath, outDir, jobs, progressPath.absolutePath)
        }
        if (!tryLoadNativeLibrary()) {
            return -1
        }
        return try {
            nativeBuildSeed(nupPath, outDir, jobs, progressPath.absolutePath)
        } catch (_: UnsatisfiedLinkError) {
            -1
        }
    }

    @JvmStatic
    external fun nativeBuildSeed(nupPath: String, outDir: String, jobs: Int, progressPath: String): Int

    /**
     * Builds the game library `<outDir>/libclaysong.so` from [nupPath] ([GameBuild]); `<workDir>` keeps what is made so a
     * stopped build goes on where it stopped. Blocking, tens of minutes. Returns `0` when made, `-6` when stopped by
     * `<workDir>/cancel`, another negative code on failure (`-1`: `libclaysong_builder.so` absent or too old).
     */
    fun buildGame(nupPath: String, workDir: String, outDir: String, jobs: Int, progressPath: String, toolchainDir: String): Int {
        if (!tryLoadNativeLibrary()) return -1
        return try {
            nativeBuildGame(nupPath, workDir, outDir, jobs, progressPath, toolchainDir)
        } catch (_: UnsatisfiedLinkError) {
            -1
        }
    }

    @JvmStatic
    external fun nativeBuildGame(
        nupPath: String,
        workDir: String,
        outDir: String,
        jobs: Int,
        progressPath: String,
        toolchainDir: String,
    ): Int
}
