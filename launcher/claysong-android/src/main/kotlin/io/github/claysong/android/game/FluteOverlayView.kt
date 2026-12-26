// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.util.AttributeSet
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import io.github.claysong.android.FluteOverlayController
import io.github.claysong.android.R
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.sin

/**
 * Interactive 5-note terracotta clay-flute touch arc and song shortcut bar
 * backed by FluteOverlayController. Emits virtual pad button masks for REQ-09.
 */
class FluteOverlayView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0
) : LinearLayout(context, attrs, defStyleAttr) {

    companion object {
        private const val COLOR_TERRACOTTA = 0xFFD46A46.toInt()
        private const val COLOR_TERRACOTTA_PRESSED = 0xFFF2A477.toInt()
        private const val COLOR_CLAY_BODY = 0xDD241B18.toInt()
        private const val COLOR_BORDER = 0xFFE6D5C7.toInt()
    }

    var controller: FluteOverlayController = FluteOverlayController()
        set(value) {
            field = value
            visibility = if (value.isOverlayVisible) VISIBLE else GONE
            refreshShortcuts()
            arcView.invalidate()
        }

    var hapticsEnabled: Boolean = true
    var onButtonMaskChanged: ((Int) -> Unit)? = null
    var onSongSequenceTriggered: ((String, List<FluteOverlayController.PlaybackStep>) -> Unit)? = null

    private val mainHandler = Handler(Looper.getMainLooper())
    private val scheduledRunnables = mutableListOf<Runnable>()
    private val shortcutRow: LinearLayout
    private val arcView: FluteArcCanvasView

    init {
        orientation = VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        isHapticFeedbackEnabled = true
        setPadding(dp(12), dp(8), dp(12), dp(8))
        background = GradientDrawable().apply {
            setColor(COLOR_CLAY_BODY)
            cornerRadius = dpF(16)
            setStroke(dp(1).coerceAtLeast(1), COLOR_TERRACOTTA)
        }
        visibility = GONE

        shortcutRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val scroll = HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            addView(shortcutRow)
        }
        addView(
            scroll,
            LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT).apply {
                bottomMargin = dp(6)
            }
        )

        arcView = FluteArcCanvasView(context)
        addView(arcView, LayoutParams(dp(310), dp(96)))

        refreshShortcuts()
    }

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

    private fun dpF(value: Int): Float = value * resources.displayMetrics.density

    fun setFluteVisible(visible: Boolean) {
        controller.setOverlayVisible(visible)
        if (!visible) {
            cancelScheduledPlayback()
            onButtonMaskChanged?.invoke(0)
        }
        visibility = if (visible) VISIBLE else GONE
        arcView.clearTouches()
    }

    fun refreshShortcuts() {
        shortcutRow.removeAllViews()
        for (shortcut in controller.listShortcuts()) {
            val btn = Button(context).apply {
                text = when (shortcut.id) {
                    "dawn_melody" -> context.getString(R.string.song_dawn_melody)
                    "rain_call" -> context.getString(R.string.song_rain_call)
                    "traveler_tune" -> context.getString(R.string.song_traveler_tune)
                    "chrono_chime" -> context.getString(R.string.song_chrono_chime)
                    else -> shortcut.displayName
                }
                isAllCaps = false
                textSize = 12f
                setTextColor(Color.WHITE)
                background = GradientDrawable().apply {
                    setColor(COLOR_TERRACOTTA)
                    cornerRadius = dpF(10)
                }
                minHeight = dp(40)
                setPadding(dp(12), dp(6), dp(12), dp(6))
                setOnClickListener {
                    triggerSongShortcut(shortcut.id)
                }
            }
            shortcutRow.addView(
                btn,
                LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT).apply {
                    marginEnd = dp(8)
                }
            )
        }
    }

    fun pressNote(note: FluteOverlayController.FluteNote): Int {
        if (hapticsEnabled) {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
        }
        val mask = controller.onNoteDown(note)
        onButtonMaskChanged?.invoke(mask)
        arcView.invalidate()
        return mask
    }

    fun releaseNote(note: FluteOverlayController.FluteNote): Int {
        val mask = controller.onNoteUp(note)
        onButtonMaskChanged?.invoke(mask)
        arcView.invalidate()
        return mask
    }

    fun triggerSongShortcut(shortcutId: String): List<FluteOverlayController.PlaybackStep> {
        cancelScheduledPlayback()
        val steps = controller.buildPlaybackSequence(shortcutId)
        if (steps.isEmpty()) return emptyList()
        if (hapticsEnabled) {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
        }

        onSongSequenceTriggered?.invoke(shortcutId, steps)

        var elapsedMs = 0L
        for (step in steps) {
            val r = Runnable {
                onButtonMaskChanged?.invoke(step.buttonsMask)
            }
            scheduledRunnables.add(r)
            if (elapsedMs == 0L) {
                r.run()
            } else {
                mainHandler.postDelayed(r, elapsedMs)
            }
            elapsedMs += step.durationMs
        }
        val finalRelease = Runnable {
            onButtonMaskChanged?.invoke(controller.currentButtonMask())
        }
        scheduledRunnables.add(finalRelease)
        mainHandler.postDelayed(finalRelease, elapsedMs)
        return steps
    }

    fun cancelScheduledPlayback() {
        for (r in scheduledRunnables) {
            mainHandler.removeCallbacks(r)
        }
        scheduledRunnables.clear()
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        cancelScheduledPlayback()
    }

    private inner class FluteArcCanvasView(context: Context) : View(context) {
        private val notes = listOf(
            FluteOverlayController.FluteNote.NOTE_A,
            FluteOverlayController.FluteNote.NOTE_DOWN,
            FluteOverlayController.FluteNote.NOTE_RIGHT,
            FluteOverlayController.FluteNote.NOTE_LEFT,
            FluteOverlayController.FluteNote.NOTE_UP
        )
        private val pointerToNote = mutableMapOf<Int, FluteOverlayController.FluteNote>()

        private val circlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
        }
        private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = dpF(2).coerceAtLeast(2f)
            color = COLOR_BORDER
        }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.WHITE
            textAlign = Paint.Align.CENTER
            typeface = Typeface.DEFAULT_BOLD
            textSize = dpF(14)
        }

        fun clearTouches() {
            pointerToNote.clear()
            invalidate()
        }

        private fun noteCenter(index: Int, w: Float, h: Float): Pair<Float, Float> {
            val angleDeg = 210.0 + index * 30.0 // gentle upward clay-flute arc
            val rad = Math.toRadians(angleDeg)
            val rx = w * 0.40f
            val ry = h * 0.65f
            val cx = w * 0.50f + (rx * cos(rad)).toFloat()
            val cy = h * 0.92f + (ry * sin(rad)).toFloat()
            return cx to cy
        }

        private fun noteRadius(w: Float, h: Float): Float =
            minOf(w / 12f, h * 0.28f).coerceAtLeast(dpF(18))

        private fun hitTestNote(x: Float, y: Float): FluteOverlayController.FluteNote? {
            val w = width.coerceAtLeast(1).toFloat()
            val h = height.coerceAtLeast(1).toFloat()
            val r = noteRadius(w, h) * 1.25f
            for (i in notes.indices) {
                val (cx, cy) = noteCenter(i, w, h)
                if (hypot((x - cx).toDouble(), (y - cy).toDouble()) <= r) {
                    return notes[i]
                }
            }
            return null
        }

        override fun onTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN,
                MotionEvent.ACTION_POINTER_DOWN -> {
                    val idx = event.actionIndex
                    val pid = event.getPointerId(idx)
                    val note = hitTestNote(event.getX(idx), event.getY(idx))
                    if (note != null) {
                        pointerToNote[pid] = note
                        pressNote(note)
                        return true
                    }
                    return false
                }

                MotionEvent.ACTION_UP,
                MotionEvent.ACTION_POINTER_UP -> {
                    val idx = event.actionIndex
                    val pid = event.getPointerId(idx)
                    val note = pointerToNote.remove(pid)
                    if (note != null) {
                        releaseNote(note)
                        return true
                    }
                    return false
                }

                MotionEvent.ACTION_CANCEL -> {
                    val active = pointerToNote.values.toList()
                    pointerToNote.clear()
                    for (note in active) {
                        releaseNote(note)
                    }
                    return true
                }
            }
            return true
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val w = width.toFloat()
            val h = height.toFloat()
            if (w <= 0f || h <= 0f) return

            val r = noteRadius(w, h)
            val activeMask = controller.currentButtonMask()
            textPaint.textSize = (r * 0.62f).coerceIn(dpF(10), dpF(18))

            for (i in notes.indices) {
                val note = notes[i]
                val (cx, cy) = noteCenter(i, w, h)
                val pressed = (activeMask and note.buttonBit) != 0
                circlePaint.color = if (pressed) COLOR_TERRACOTTA_PRESSED else COLOR_TERRACOTTA
                canvas.drawCircle(cx, cy, r, circlePaint)
                canvas.drawCircle(cx, cy, r, borderPaint)
                val ty = cy - (textPaint.descent() + textPaint.ascent()) * 0.5f
                canvas.drawText(note.label, cx, ty, textPaint)
            }
        }
    }
}
