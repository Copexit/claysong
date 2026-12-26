// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import io.github.claysong.android.R
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.util.Log
import android.widget.Toast
import androidx.core.app.NotificationCompat

/**
 * Receives explicit PackageInstaller session callbacks for in-app updates
 * and optional Recompia companion installs, forwarding user-confirmation
 * prompts and surfacing completion or failure status.
 */
class InstallStatusReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        if (intent == null) return
        val status = intent.getIntExtra(
            PackageInstaller.EXTRA_STATUS,
            PackageInstaller.STATUS_FAILURE
        )
        val statusMessage = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
        val targetPackage = intent.getStringExtra(PackageInstaller.EXTRA_PACKAGE_NAME)
        val sessionId = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, 0)

        when (status) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirmIntent = extractConfirmIntent(intent)
                if (confirmIntent == null) {
                    Log.w(TAG, "PackageInstaller requested user action without confirmation intent")
                    return
                }
                confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                runCatching {
                    context.startActivity(confirmIntent)
                }.onFailure { exc ->
                    Log.w(TAG, "Direct installer confirmation blocked; falling back to notification", exc)
                    postInstallConfirmNotification(context, confirmIntent, sessionId, targetPackage)
                }
            }

            PackageInstaller.STATUS_SUCCESS -> {
                val label = if (!targetPackage.isNullOrBlank()) targetPackage else context.getString(R.string.app_name)
                Log.i(TAG, "PackageInstaller succeeded for $label")
                showToast(context, context.getString(R.string.install_done, label))
            }

            PackageInstaller.STATUS_FAILURE_ABORTED -> {
                Log.i(TAG, "PackageInstaller cancelled by user")
                showToast(context, context.getString(R.string.install_cancelled))
            }

            else -> {
                val detail = statusMessage?.takeIf { it.isNotBlank() } ?: "status $status"
                Log.w(TAG, "PackageInstaller failed ($status): $detail")
                showToast(context, context.getString(R.string.install_failed, detail))
            }
        }
    }

    private fun extractConfirmIntent(intent: Intent): Intent? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_INTENT)
        }
    }

    private fun postInstallConfirmNotification(
        context: Context,
        confirmIntent: Intent,
        sessionId: Int,
        targetPackage: String?
    ) {
        val appCtx = context.applicationContext ?: context
        val posted = runCatching {
            val nm = appCtx.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                ?: return@runCatching false
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val channel = NotificationChannel(
                    INSTALL_CHANNEL_ID,
                    appCtx.getString(R.string.install_channel),
                    NotificationManager.IMPORTANCE_HIGH
                ).apply {
                    description = appCtx.getString(R.string.install_channel_desc)
                }
                nm.createNotificationChannel(channel)
            }
            val pendingIntent = PendingIntent.getActivity(
                appCtx,
                sessionId,
                confirmIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            val label = targetPackage?.takeIf { it.isNotBlank() } ?: appCtx.getString(R.string.app_name)
            val notification = NotificationCompat.Builder(appCtx, INSTALL_CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle(appCtx.getString(R.string.install_confirm_title))
                .setContentText(appCtx.getString(R.string.install_confirm_text, label))
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setCategory(NotificationCompat.CATEGORY_STATUS)
                .setAutoCancel(true)
                .setContentIntent(pendingIntent)
                .build()
            nm.notify(NOTIFICATION_ID_BASE + (sessionId and 0x0FFF), notification)
            true
        }.getOrDefault(false)

        if (posted) {
            showToast(appCtx, appCtx.getString(R.string.install_tap_notification))
        } else {
            showToast(appCtx, appCtx.getString(R.string.install_prompt_failed))
        }
    }

    private fun showToast(context: Context, message: String) {
        runCatching {
            Toast.makeText(context.applicationContext ?: context, message, Toast.LENGTH_LONG).show()
        }
    }

    companion object {
        private const val TAG = "InstallStatusReceiver"
        private const val INSTALL_CHANNEL_ID = "claysong_install_confirm"
        private const val NOTIFICATION_ID_BASE = 4100
    }
}
