// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.BatteryManager
import android.os.Handler
import android.os.Looper
import android.util.AttributeSet
import android.widget.TextView
import io.github.claysong.android.PresetCatalog
import java.io.File
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Real-time Android performance telemetry overlay supporting Off, Compact,
 * and Full display modes (REQ-05). Reads battery temperature via BatteryManager
 * and available RAM from /proc/meminfo without requiring elevated permissions.
 */
class AndroidPerfHudOverlayView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0
) : TextView(context, attrs, defStyleAttr) {

    companion object {
        private const val POLL_INTERVAL_MS = 1000L
        private const val BG_COLOR = 0xAA161210.toInt()
        private const val BORDER_COLOR = 0xFFD46A46.toInt()
        private val MEM_AVAILABLE_REGEX = Regex("""MemAvailable:\s+(\d+)\s+kB""")
    }

    data class TelemetrySnapshot(
        val fps: Float = 0f,
        val refreshHz: Int = 60,
        val batteryTempC: Float? = null,
        val memAvailableMb: Long? = null,
        val screenWidthPx: Int = 0,
        val screenHeightPx: Int = 0
    )

    var hudLevel: PresetCatalog.PerfHudLevel = PresetCatalog.PerfHudLevel.OFF
        private set

    var latestSnapshot: TelemetrySnapshot = TelemetrySnapshot()
        private set

    private var reportedFps: Float = 0f
    private var reportedRefreshHz: Int = 60
    private val mainHandler = Handler(Looper.getMainLooper())
    private var pollExecutor: ExecutorService? = null
    @Volatile
    private var isPolling: Boolean = false

    private val pollRunnable = object : Runnable {
        override fun run() {
            if (!isPolling || hudLevel == PresetCatalog.PerfHudLevel.OFF) return
            val fpsSnapshot = reportedFps
            val refreshSnapshot = reportedRefreshHz
            val dm = resources.displayMetrics
            val widthPx = dm.widthPixels
            val heightPx = dm.heightPixels
            val executor = ensurePollExecutor()
            runCatching {
                executor.execute {
                    if (!isPolling) return@execute
                    val tempC = readBatteryTempC()
                    val memMb = readMemAvailableMb()
                    post {
                        if (!isPolling || hudLevel == PresetCatalog.PerfHudLevel.OFF) return@post
                        updateMetrics(
                            fps = fpsSnapshot,
                            refreshHz = refreshSnapshot,
                            batteryTempC = tempC,
                            memAvailableMb = memMb,
                            screenWidthPx = widthPx,
                            screenHeightPx = heightPx
                        )
                    }
                }
            }
            mainHandler.postDelayed(this, POLL_INTERVAL_MS)
        }
    }

    private fun ensurePollExecutor(): ExecutorService {
        val existing = pollExecutor
        if (existing != null && !existing.isShutdown) return existing
        return Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "ClaysongPerfHudPoller").apply { isDaemon = true }
        }.also { pollExecutor = it }
    }

    init {
        typeface = Typeface.MONOSPACE
        textSize = 11f
        setTextColor(Color.parseColor("#FFF5ECE4"))
        setPadding(16, 10, 16, 10)
        isClickable = false
        isFocusable = false
        background = GradientDrawable().apply {
            setColor(BG_COLOR)
            cornerRadius = 14f
            setStroke(2, BORDER_COLOR)
        }
        visibility = GONE
    }

    fun setHudLevel(level: PresetCatalog.PerfHudLevel) {
        hudLevel = level
        if (level == PresetCatalog.PerfHudLevel.OFF) {
            stopPolling()
            visibility = GONE
            text = ""
        } else {
            visibility = VISIBLE
            text = formatSnapshot(level, latestSnapshot)
        }
    }

    fun updateMetrics(
        fps: Float,
        refreshHz: Int,
        batteryTempC: Float? = latestSnapshot.batteryTempC,
        memAvailableMb: Long? = latestSnapshot.memAvailableMb,
        screenWidthPx: Int = resources.displayMetrics.widthPixels,
        screenHeightPx: Int = resources.displayMetrics.heightPixels
    ) {
        reportedFps = fps
        reportedRefreshHz = refreshHz
        latestSnapshot = TelemetrySnapshot(
            fps = fps,
            refreshHz = refreshHz,
            batteryTempC = batteryTempC,
            memAvailableMb = memAvailableMb,
            screenWidthPx = screenWidthPx,
            screenHeightPx = screenHeightPx
        )
        if (hudLevel != PresetCatalog.PerfHudLevel.OFF) {
            visibility = VISIBLE
            text = formatSnapshot(hudLevel, latestSnapshot)
        }
    }

    fun startPolling(initialFps: Float = reportedFps, refreshHz: Int = reportedRefreshHz) {
        reportedFps = initialFps
        reportedRefreshHz = refreshHz
        if (hudLevel == PresetCatalog.PerfHudLevel.OFF) return
        if (isPolling) return
        isPolling = true
        mainHandler.removeCallbacks(pollRunnable)
        mainHandler.post(pollRunnable)
    }

    fun stopPolling() {
        isPolling = false
        mainHandler.removeCallbacks(pollRunnable)
    }

    fun sampleAndRender() {
        val dm = resources.displayMetrics
        updateMetrics(
            fps = reportedFps,
            refreshHz = reportedRefreshHz,
            batteryTempC = readBatteryTempC(),
            memAvailableMb = readMemAvailableMb(),
            screenWidthPx = dm.widthPixels,
            screenHeightPx = dm.heightPixels
        )
    }

    fun formatSnapshot(
        level: PresetCatalog.PerfHudLevel,
        snapshot: TelemetrySnapshot
    ): String {
        val tempText = snapshot.batteryTempC?.let {
            String.format(Locale.US, "%.1fC", it)
        } ?: "--C"
        val memText = snapshot.memAvailableMb?.let { "${it}MB" } ?: "--MB"
        val fpsText = String.format(Locale.US, "%.0f", snapshot.fps.coerceAtLeast(0f))

        return when (level) {
            PresetCatalog.PerfHudLevel.OFF -> ""
            PresetCatalog.PerfHudLevel.COMPACT ->
                "FPS $fpsText/${snapshot.refreshHz}Hz | $tempText"
            PresetCatalog.PerfHudLevel.FULL -> buildString {
                append("FPS: ").append(fpsText).append(" / ").append(snapshot.refreshHz).append(" Hz\n")
                append("Temp: ").append(tempText).append(" | MemAvail: ").append(memText).append('\n')
                append("Res: ").append(snapshot.screenWidthPx).append('x').append(snapshot.screenHeightPx)
            }
        }
    }

    fun readBatteryTempC(): Float? {
        return try {
            val intent = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
            val tenths = intent?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE)
                ?: return null
            if (tenths == Int.MIN_VALUE) null else tenths / 10.0f
        } catch (_: Exception) {
            null
        }
    }

    fun readMemAvailableMb(meminfoFile: File = File("/proc/meminfo")): Long? {
        return try {
            if (!meminfoFile.exists() || !meminfoFile.canRead()) return null
            val text = meminfoFile.readText(Charsets.UTF_8)
            val match = MEM_AVAILABLE_REGEX.find(text) ?: return null
            val kb = match.groupValues[1].toLongOrNull() ?: return null
            kb / 1024L
        } catch (_: Exception) {
            null
        }
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        stopPolling()
        pollExecutor?.shutdownNow()
        pollExecutor = null
    }
}
