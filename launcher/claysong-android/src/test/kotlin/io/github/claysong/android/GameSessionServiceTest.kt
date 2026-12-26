// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.app.ActivityManager
import android.app.Notification
import android.content.ComponentName
import android.content.Intent
import android.content.res.Configuration
import io.github.claysong.android.game.ClaysongGameActivity
import io.github.claysong.android.game.GameSessionService
import io.github.claysong.android.ui.MainLauncherActivity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAppTask
import java.util.Locale

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GameSessionServiceTest {

    @Test
    fun service_runsInTheGameProcess() {
        // Only a foreground service in :game raises the game's own oom_score_adj.
        val ctx = RuntimeEnvironment.getApplication()
        val pm = ctx.packageManager
        val svc = pm.getServiceInfo(ComponentName(ctx, GameSessionService::class.java), 0)
        val act = pm.getActivityInfo(ComponentName(ctx, ClaysongGameActivity::class.java), 0)
        assertTrue("service process ${svc.processName}", svc.processName.endsWith(":game"))
        assertEquals(act.processName, svc.processName)
    }

    @Test
    fun startCommand_goesForegroundWithAReturnToGameNotification() {
        val ctx = RuntimeEnvironment.getApplication()
        val controller = Robolectric.buildService(GameSessionService::class.java).create().startCommand(0, 1)
        val n: Notification? = shadowOf(controller.get()).lastForegroundNotification
        assertNotNull("startForeground was not called", n)
        assertEquals(GameSessionService.CHANNEL_ID, n!!.channelId)
        assertEquals(ctx.getString(R.string.game_session_title), n.extras.getString(Notification.EXTRA_TITLE))
        val target = shadowOf(n.contentIntent).savedIntent.component
        assertEquals(ClaysongGameActivity::class.java.name, target?.className)
        controller.destroy()
    }

    @Test
    fun notificationCopy_existsInAllSevenLocales() {
        val base = RuntimeEnvironment.getApplication()
        val en = base.getString(R.string.game_session_text)
        for (tag in listOf("es", "fr", "de", "pt", "it", "ja")) {
            val cfg = Configuration(base.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }
            val loc = base.createConfigurationContext(cfg)
            for (id in listOf(R.string.game_session_channel, R.string.game_session_title, R.string.game_session_text)) {
                val s = loc.getString(id)
                assertFalse("blank for $tag", s.isBlank())
                assertFalse("em dash in $tag", s.contains(0x2014.toChar()))
            }
            assertNotEquals("untranslated game_session_text for $tag", en, loc.getString(R.string.game_session_text))
        }
    }

    @Test
    fun game_hasItsOwnTask_soTheLauncherIconDoesNotClearIt() {
        // MainLauncherActivity is singleTask: in a shared task the icon tap cleared the game above it.
        val ctx = RuntimeEnvironment.getApplication()
        val pm = ctx.packageManager
        val game = pm.getActivityInfo(ComponentName(ctx, ClaysongGameActivity::class.java), 0)
        val launcher = pm.getActivityInfo(ComponentName(ctx, MainLauncherActivity::class.java), 0)
        assertNotEquals(launcher.taskAffinity, game.taskAffinity)
    }

    @Test
    fun launcherIcon_findsOnlyARunningGameTask() {
        val ctx = RuntimeEnvironment.getApplication()
        assertTrue(MainLauncherActivity.isLauncherIconIntent(
            Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)))
        assertFalse(MainLauncherActivity.isLauncherIconIntent(Intent(Intent.ACTION_VIEW)))
        fun task(running: Boolean, cls: String) = ShadowAppTask.newInstance().also {
            shadowOf(it).setTaskInfo(ActivityManager.RecentTaskInfo().apply {
                isRunning = running
                baseActivity = ComponentName(ctx, cls)
            })
        }
        val am = ctx.getSystemService(ActivityManager::class.java)
        val launcherTask = task(true, MainLauncherActivity::class.java.name)
        val finishedGame = task(false, ClaysongGameActivity::class.java.name)
        shadowOf(am).setAppTasks(listOf(launcherTask, finishedGame))
        assertNull(MainLauncherActivity.runningGameTask(am))
        val liveGame = task(true, ClaysongGameActivity::class.java.name)
        shadowOf(am).setAppTasks(listOf(launcherTask, finishedGame, liveGame))
        assertSame(liveGame, MainLauncherActivity.runningGameTask(am))
    }
}
