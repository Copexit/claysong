// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import io.github.claysong.android.R

/**
 * Keeps the :game process alive while the game is in the background (a call, a message).
 *
 * Without it, leaving the app drops :game to oom_score_adj 700 (previous app) and lmkd reclaims it within
 * seconds, because the game itself holds most of the RAM and swap (seen in a play-test:
 * "Reclaim 'io.github.claysong.android.debug:game' ... oom_score_adj 700 ... min2x watermark is breached",
 * 1.6 s after the home gesture). A foreground service lifts the process to perceptible (adj 200), below
 * the home screen and every cached app in lmkd's kill order. It runs in the game's own process (manifest
 * android:process=":game"); a service in the launcher process would not protect the game.
 *
 * Started by [ClaysongGameActivity.onStart] while the game is visible (a background start is not allowed),
 * stopped by its onDestroy and by removing the task from Recents (stopWithTask).
 */
class GameSessionService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
        runCatching { ServiceCompat.startForeground(this, NOTIFICATION_ID, buildNotification(this), type) }
            .onFailure { Log.w(TAG, "startForeground refused; the game can be reclaimed in the background", it) }
        // Not sticky: if the process dies the game session is gone; a restarted service would only show a
        // notification for nothing.
        return START_NOT_STICKY
    }

    companion object {
        private const val TAG = "GameSessionService"
        const val CHANNEL_ID = "claysong_game_session"
        const val NOTIFICATION_ID = 4210

        fun start(context: Context) {
            runCatching { ContextCompat.startForegroundService(context, Intent(context, GameSessionService::class.java)) }
                .onFailure { Log.w(TAG, "could not start the game session service", it) }
        }

        fun stop(context: Context) {
            runCatching { context.stopService(Intent(context, GameSessionService::class.java)) }
        }

        fun buildNotification(context: Context): Notification {
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            if (nm != null && nm.getNotificationChannel(CHANNEL_ID) == null) {
                nm.createNotificationChannel(
                    NotificationChannel(
                        CHANNEL_ID,
                        context.getString(R.string.game_session_channel),
                        NotificationManager.IMPORTANCE_LOW,
                    )
                )
            }
            // Back to the running game: singleTop reuses the existing activity on top of the app's task.
            val back = Intent(context, ClaysongGameActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            val contentIntent = PendingIntent.getActivity(
                context, 0, back, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            return NotificationCompat.Builder(context, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_cs_gamepad)
                .setContentTitle(context.getString(R.string.game_session_title))
                .setContentText(context.getString(R.string.game_session_text))
                .setOngoing(true)
                .setSilent(true)
                .setCategory(NotificationCompat.CATEGORY_SERVICE)
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
                .setContentIntent(contentIntent)
                .build()
        }
    }
}
