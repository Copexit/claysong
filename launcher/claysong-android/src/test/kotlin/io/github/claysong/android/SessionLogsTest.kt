// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files
import java.util.zip.ZipFile

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SessionLogsTest {
    private val dir: File = Files.createTempDirectory("logs").toFile()
    private val sessions = File(dir, SessionLogs.SESSIONS_DIR).apply { mkdirs() }

    private fun log(f: File, text: String, mtime: Long) = f.apply { writeText(text); setLastModified(mtime) }

    @Test
    fun listsNewestFirstWithHowEachEnded() {
        log(File(sessions, "claysong-a.log"), "[hos main] boot\n[hos vk] vk: device lost: VK_ERROR_DEVICE_LOST\n", 2_000_000L)
        log(File(sessions, "claysong-b.log"), "[hos main] boot\n[hos main] CRASH: exception 0xc0000005\n", 1_000_000L)
        log(File(sessions, "claysong-c.log"), "[hos main] boot\n", 3_000_000L)
        log(File(sessions, "claysong-d.log"), "[hos main] boot\n[hos main] mem: out of memory (RAM and swap)\n", 4_000_000L)
        log(File(sessions, "claysong-e.log"), "[hos main] boot\n", 5_000_000L)
        log(File(dir, SessionLogs.CURRENT), "[hos main] boot\n", 6_000_000L)
        File(sessions, "notes.txt").writeText("not a log")

        // a system kill 30 s after e's last line (lmkd: nothing in the log)
        val list = SessionLogs.list(dir, listOf(5_030_000L to LastGameExit.Kind.LOW_MEMORY))
        assertEquals(listOf(SessionLogs.CURRENT, "claysong-e.log", "claysong-d.log", "claysong-c.log", "claysong-a.log", "claysong-b.log"),
            list.map { it.file.name })
        assertEquals(listOf(null, SessionLogs.End.LOW_MEMORY, SessionLogs.End.LOW_MEMORY, null, SessionLogs.End.DEVICE_LOST,
            SessionLogs.End.CRASH), list.map { it.end })
    }

    @Test
    fun tailLinesDecideTheEnd() {
        assertEquals(SessionLogs.End.CRASH, SessionLogs.endFromTail("[hos vk] vk: FATAL: vkQueueSubmit failed"))
        assertEquals(SessionLogs.End.DEVICE_LOST, SessionLogs.endFromTail("vk: FATAL: x\nvk: device lost: y"))
        assertNull(SessionLogs.endFromTail("[hos main] mem: commit of 0x1000 bytes still refused after 5 s at the commit limit"))
    }

    @Test
    fun exportZipHoldsEverySessionAndTheSetupFiles() {
        log(File(sessions, "claysong-20261201-100000.log"), "old session", 1_000L)
        log(File(sessions, "claysong-20261202-100000.log"), "older session", 2_000L)
        File(dir, SessionLogs.CURRENT).writeText("current")
        File(dir, "env.txt").writeText("RX_VK_CHUNK=120")
        File(dir, "prepare_status.json").writeText("{}")
        File(dir, "cache").mkdirs()
        File(dir, "cache/prepare_status.json").writeText("{\"phase\":\"done\"}")
        File(dir, "cache/prepare_shaders.log").writeText("prepare")
        File(dir, "pack").mkdirs()
        File(dir, "pack/libclaysong.so").writeText("not exported")

        val steps = mutableListOf<Int>()
        val zip = SessionLogs.zip(SessionLogs.exportFiles(dir), File(dir, "out/logs.zip")) { done, _ -> steps += done }
        ZipFile(zip).use { z ->
            assertEquals(
                setOf("sessions/claysong-20261201-100000.log", "sessions/claysong-20261202-100000.log", "claysong.log", "env.txt",
                    "prepare_status.json", "cache/prepare_status.json", "cache/prepare_shaders.log"),
                z.entries().asSequence().map { it.name }.toSet())
            assertEquals("current", z.getInputStream(z.getEntry("claysong.log")).readBytes().toString(Charsets.UTF_8))
        }
        assertEquals((1..7).toList(), steps)
    }
}
