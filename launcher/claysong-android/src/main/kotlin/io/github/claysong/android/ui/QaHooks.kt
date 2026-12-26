// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.app.Activity
import android.app.UiModeManager
import android.content.Intent
import android.content.pm.ActivityInfo
import android.view.WindowManager
import io.github.claysong.android.BuildConfig

/**
 * Debug-build-only hooks for on-device screenshot QA without touching phone settings:
 * `--ez qa true` shows the app over the keyguard and keeps the screen on while it is in front,
 * `--es qa_orientation portrait|landscape` pins this app's orientation,
 * `--es qa_night light|dark|system` sets this app's own night mode (UiModeManager, app-scoped).
 * Release builds ignore every extra.
 */
object QaHooks {
    @Volatile
    private var active = false
    @Volatile
    private var orientation: String? = null

    fun capture(intent: Intent?) {
        if (!BuildConfig.DEBUG || intent == null) return
        if (intent.getBooleanExtra("qa", false)) active = true
        intent.getStringExtra("qa_orientation")?.let { orientation = it }
    }

    fun apply(activity: Activity) {
        if (!BuildConfig.DEBUG) return
        capture(activity.intent)
        if (!active) return
        activity.setShowWhenLocked(true)
        activity.setTurnScreenOn(true)
        activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        if (activity is MainLauncherActivity) when (orientation) {
            "portrait" -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            "landscape" -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            "free" -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
        val night = activity.intent?.getStringExtra("qa_night") ?: return
        val mode = when (night) {
            "light" -> UiModeManager.MODE_NIGHT_NO
            "dark" -> UiModeManager.MODE_NIGHT_YES
            else -> UiModeManager.MODE_NIGHT_AUTO
        }
        runCatching { activity.getSystemService(UiModeManager::class.java)?.setApplicationNightMode(mode) }
    }
}
