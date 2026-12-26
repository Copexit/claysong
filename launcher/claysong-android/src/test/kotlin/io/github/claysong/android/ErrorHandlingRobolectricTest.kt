// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.ComponentName
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.os.Looper
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.ui.GameStatus
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.android.ui.UpdateState
import io.github.claysong.launchercore.PrepareCoordinator
import io.github.claysong.updater.DeviceNetworkPowerState
import io.github.claysong.updater.MirrorResolver
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.io.File

/** The app never dies on an error: each top risk ends in a specific state, not an exception. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ErrorHandlingRobolectricTest {

    private val ctx: Context get() = RuntimeEnvironment.getApplication()

    private fun tempDir(name: String) = File(ctx.cacheDir, "${name}_${System.nanoTime()}").apply { mkdirs() }

    @Test
    fun corruptPrepareStatusAndJobState_readAsAbsent_neverThrow() {
        val dataDir = tempDir("corrupt_status")
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText("{\"schema\":1,\"phase\":\"do")
        File(dataDir, "prepare_job_state.json").writeText("\u0000\u0001not json")

        assertNull(ShaderCacheManager.readPrepareStatus(cacheDir))
        assertNull(PrepareJobService.readPersistedState(dataDir))
        assertNull(PrepareJobService.reconcileLivenessAndState(ctx, dataDir, isPidAliveOverride = { false }))
        val check = ShaderCacheManager.checkPrePlayReady(dataDir, internalFilesDir = tempDir("corrupt_internal"), cacheDir = cacheDir)
        assertFalse(check.ready)
        dataDir.deleteRecursively()
    }

    @Test
    fun unreadableGameLibrary_isNotInstalled_neverThrows() {
        val dataDir = tempDir("unreadable_lib")
        val internal = tempDir("unreadable_internal")
        val lib = File(File(internal, "pack").apply { mkdirs() }, "libclaysong.so")
        lib.writeBytes(ByteArray(64) { 0x7F })
        assertTrue(lib.setReadable(false, false))

        assertFalse(PackImporter.isValidAarch64Elf(lib))
        assertFalse(GameStatus.hasInstalledGameLibrary(dataDir, isLocalDevBundled = false, internalFilesDir = internal))
        lib.setReadable(true, true)
        internal.deleteRecursively()
        dataDir.deleteRecursively()
    }

    @Test
    fun missingPrepareProcess_runningStateWithCorruptStatus_isNeverLeftRunning() {
        val dataDir = tempDir("dead_prepare")
        val cacheDir = File(dataDir, ShaderCacheManager.CACHE_DIRNAME).apply { mkdirs() }
        File(cacheDir, ShaderCacheManager.PREPARE_STATUS_FILENAME).writeText("garbage")
        val nowMs = 1_750_000_000_000L
        PrepareJobService.writePersistedState(
            dataDir,
            PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                phase = PrepareCoordinator.State.PRECOMPILING.name,
                updatedAtMs = nowMs,
                lastProgressUpdatedMs = nowMs,
                pid = 999_999,
            ),
        )
        val reconciled = PrepareJobService.reconcileLivenessAndState(
            ctx, dataDir, nowMs = nowMs + 2_000L, isPidAliveOverride = { false }, killPidOverride = {},
        )
        assertNotNull(reconciled)
        assertNotEquals(PrepareJobService.JobStatus.RUNNING, reconciled!!.status)
        dataDir.deleteRecursively()
    }

    @Test
    fun refusedForegroundStart_isReturnedNotThrown() {
        val refusing = object : ContextWrapper(ctx) {
            override fun startForegroundService(service: Intent): ComponentName =
                throw IllegalStateException("startForegroundService() not allowed")
        }
        val error = PrepareJobService.startShaderPrecompile(refusing, dataDir = tempDir("fgs"))
        assertTrue(error is IllegalStateException)
        assertNotNull(PrepareJobService.resume(refusing))
    }

    @Test
    fun storagePermissionIntentWithoutActivity_showsNotice_noCrash() {
        shadowOf(RuntimeEnvironment.getApplication()).checkActivities(true)
        val activity = Robolectric.buildActivity(MainLauncherActivity::class.java).setup().get()
        MainLauncherActivity::class.java.getDeclaredMethod("launchManageAllFilesAccessSettings")
            .apply { isAccessible = true }
            .invoke(activity)
        val notice = MainLauncherActivity::class.java.getDeclaredField("notice").apply { isAccessible = true }.get(activity)
        assertNotNull(notice)
        assertTrue(notice.toString().contains(activity.getString(R.string.err_picker)))
    }

    @Test
    fun failedUpdateCheck_endsOffline() {
        val activity = Robolectric.buildActivity(MainLauncherActivity::class.java).setup().get()
        val offlineResolver = MirrorResolver(
            initialMirrors = emptyList(),
            policyProvider = { DeviceNetworkPowerState(isConnected = false, isWifi = false, isMetered = false, batteryPct = 80, isCharging = false) },
        )
        MainLauncherActivity::class.java.getDeclaredField("mirrorResolver").apply { isAccessible = true }.set(activity, offlineResolver)
        MainLauncherActivity::class.java.getDeclaredMethod("checkForClaysongUpdates").apply { isAccessible = true }.invoke(activity)
        val stateField = MainLauncherActivity::class.java.getDeclaredField("updateState").apply { isAccessible = true }
        val deadline = System.currentTimeMillis() + 10_000L
        while (stateField.get(activity) !is UpdateState.Offline && System.currentTimeMillis() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(20)
        }
        assertTrue("updateState=${stateField.get(activity)}", stateField.get(activity) is UpdateState.Offline)
    }

    @Test
    fun crashNote_appendsToTheCrashMarker() {
        val dir = tempDir("crash_note")
        CrashNote.record(dir, "main", IllegalStateException("boom"))
        val note = File(dir, CrashNote.FILENAME)
        assertTrue(note.readText().contains("IllegalStateException: boom"))
        assertEquals(note, EngineApiBridge.crashMarkerFile(dir))
        dir.deleteRecursively()
    }
}
