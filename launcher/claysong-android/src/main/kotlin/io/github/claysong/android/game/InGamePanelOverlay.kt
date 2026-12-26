// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.util.AttributeSet
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.launchercore.GamepadManager

/**
 * Slide-over in-game overlay panel triggered by gamepad Home/Guide button,
 * L3+R3 combo, or the on-screen touch Home button (REQ-10).
 *
 * Provides live toggles for Perf HUD level, Eden Touch Layout Edit Mode,
 * 5-Note Clay Flute overlay, Gyro Aiming, Rumble Mode, transactional Save
 * Backup, Resume, and Quit to Launcher.
 */
class InGamePanelOverlay @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0
) : FrameLayout(context, attrs, defStyleAttr) {

    companion object {
        private const val COLOR_SCRIM = 0x99000000.toInt()
        private const val COLOR_PANEL_BG = 0xF21D1715.toInt()
        private const val COLOR_TERRACOTTA = 0xFFD46A46.toInt()
        private const val COLOR_TERRACOTTA_FOCUSED = 0xFFE88462.toInt()
        private const val COLOR_BUTTON_IDLE = 0xFF2E2522.toInt()
        private const val COLOR_BUTTON_FOCUSED = 0xFF433631.toInt()
        private const val COLOR_FOCUS_RING = 0xFFFFE5B4.toInt()
        private const val COLOR_TEXT_PRIMARY = 0xFFF7EFE8.toInt()
        private const val COLOR_TEXT_SUB = 0xFFCDBCB0.toInt()
    }

    data class PanelState(
        val perfHudLevel: PresetCatalog.PerfHudLevel = PresetCatalog.PerfHudLevel.OFF,
        val isTouchEditMode: Boolean = false,
        val isFluteVisible: Boolean = false,
        val isGyroEnabled: Boolean = true,
        val rumbleMode: GamepadManager.RumbleMode = GamepadManager.RumbleMode.BOTH,
        val statusMessage: String = ""
    )

    interface Callbacks {
        fun onCyclePerfHud(): PresetCatalog.PerfHudLevel = PresetCatalog.PerfHudLevel.OFF
        fun onToggleTouchEditMode(): Boolean = false
        fun onResetTouchLayout() {}
        fun onToggleFluteOverlay(): Boolean = false
        fun onToggleGyro(): Boolean = true
        fun onCycleRumbleMode(): GamepadManager.RumbleMode = GamepadManager.RumbleMode.BOTH
        fun onTriggerSaveBackup(): String = "Backup saved."
        fun onResumeGame() {}
        fun onQuitToLauncher() {}
    }

    var callbacks: Callbacks? = null

    private var state: PanelState = PanelState()
    private val statusLabel: TextView
    private val perfHudButton: Button
    private val touchEditButton: Button
    private val resetTouchButton: Button
    private val fluteButton: Button
    private val gyroButton: Button
    private val rumbleButton: Button
    private val backupButton: Button
    private val resumeButton: Button
    private val quitButton: Button

    init {
        visibility = GONE
        isClickable = true
        isFocusable = true

        val scrim = View(context).apply {
            setBackgroundColor(COLOR_SCRIM)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            setOnClickListener { resumeGame() }
        }
        addView(scrim, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))

        val panelCard = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(16), dp(16), dp(16))
            background = GradientDrawable().apply {
                setColor(COLOR_PANEL_BG)
                cornerRadius = dpF(12)
                setStroke(dp(1).coerceAtLeast(1), COLOR_TERRACOTTA)
            }
        }

        val titleView = TextView(context).apply {
            text = context.getString(R.string.panel_title)
            textSize = 24f
            typeface = Typeface.create(Typeface.create("serif", Typeface.NORMAL), 700, false)
            setTextColor(COLOR_TEXT_PRIMARY)
            setPadding(0, 0, 0, dp(4))
        }
        panelCard.addView(titleView)

        statusLabel = TextView(context).apply {
            text = ""
            textSize = 12f
            setTextColor(COLOR_TEXT_SUB)
            setPadding(0, 0, 0, dp(8))
        }
        panelCard.addView(statusLabel)

        perfHudButton = createActionButton("") { cyclePerfHud() }
        touchEditButton = createActionButton("") { toggleTouchEditMode() }
        resetTouchButton = createActionButton(context.getString(R.string.panel_touch_reset)) {
            callbacks?.onResetTouchLayout()
            updateState(state.copy(statusMessage = context.getString(R.string.panel_touch_reset_done)))
        }
        fluteButton = createActionButton("") { toggleFlute() }
        gyroButton = createActionButton("") { toggleGyro() }
        rumbleButton = createActionButton("") { cycleRumbleMode() }
        backupButton = createActionButton(context.getString(R.string.panel_quick_backup)) { triggerSaveBackup() }
        resumeButton = createActionButton(context.getString(R.string.panel_resume), accent = true) { resumeGame() }
        quitButton = createActionButton(context.getString(R.string.panel_quit)) { quitToLauncher() }

        val buttons = listOf(
            resumeButton,
            perfHudButton,
            touchEditButton,
            resetTouchButton,
            fluteButton,
            gyroButton,
            rumbleButton,
            backupButton,
            quitButton
        )
        for (btn in buttons) {
            panelCard.addView(
                btn,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply {
                    bottomMargin = dp(8)
                }
            )
        }

        val scroll = ScrollView(context).apply {
            addView(panelCard)
        }
        addView(
            scroll,
            LayoutParams(
                dp(300).coerceAtLeast(dp(260)),
                LayoutParams.MATCH_PARENT,
                Gravity.END
            ).apply {
                setMargins(dp(12), dp(12), dp(12), dp(12))
            }
        )

        renderState()
    }

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

    private fun dpF(value: Int): Float = value * resources.displayMetrics.density

    private fun createActionButton(label: String, accent: Boolean = false, onClick: () -> Unit): Button {
        val focusedBg = GradientDrawable().apply {
            setColor(if (accent) COLOR_TERRACOTTA_FOCUSED else COLOR_BUTTON_FOCUSED)
            cornerRadius = dpF(10)
            setStroke(dp(3).coerceAtLeast(2), COLOR_FOCUS_RING)
        }
        val normalBg = GradientDrawable().apply {
            setColor(if (accent) COLOR_TERRACOTTA else COLOR_BUTTON_IDLE)
            cornerRadius = dpF(10)
            setStroke(dp(1).coerceAtLeast(1), if (accent) COLOR_TERRACOTTA else 0x55E6D5C7)
        }
        val stateBg = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_focused), focusedBg)
            addState(intArrayOf(), normalBg)
        }
        return Button(context).apply {
            text = label
            isAllCaps = false
            textSize = 15f
            gravity = Gravity.CENTER_VERTICAL or Gravity.START
            setTextColor(Color.WHITE)
            isFocusable = true
            isFocusableInTouchMode = false
            minHeight = dp(48)
            background = stateBg
            setPadding(dp(14), dp(10), dp(14), dp(10))
            setOnClickListener { onClick() }
        }
    }

    fun isPanelOpen(): Boolean = visibility == VISIBLE

    fun currentState(): PanelState = state

    fun showPanel(initialState: PanelState? = null) {
        if (initialState != null) {
            state = initialState
        }
        renderState()
        visibility = VISIBLE
        resumeButton.requestFocus()
        resumeButton.post { resumeButton.requestFocus() }
    }

    fun hidePanel() {
        visibility = GONE
    }

    fun updateState(newState: PanelState) {
        state = newState
        renderState()
    }

    fun cyclePerfHud(): PresetCatalog.PerfHudLevel {
        val next = callbacks?.onCyclePerfHud() ?: when (state.perfHudLevel) {
            PresetCatalog.PerfHudLevel.OFF -> PresetCatalog.PerfHudLevel.COMPACT
            PresetCatalog.PerfHudLevel.COMPACT -> PresetCatalog.PerfHudLevel.FULL
            PresetCatalog.PerfHudLevel.FULL -> PresetCatalog.PerfHudLevel.OFF
        }
        updateState(state.copy(perfHudLevel = next))
        return next
    }

    fun toggleTouchEditMode(): Boolean {
        val enabled = callbacks?.onToggleTouchEditMode() ?: !state.isTouchEditMode
        updateState(state.copy(isTouchEditMode = enabled))
        return enabled
    }

    fun toggleFlute(): Boolean {
        val visible = callbacks?.onToggleFluteOverlay() ?: !state.isFluteVisible
        updateState(state.copy(isFluteVisible = visible))
        return visible
    }

    fun toggleGyro(): Boolean {
        val enabled = callbacks?.onToggleGyro() ?: !state.isGyroEnabled
        updateState(state.copy(isGyroEnabled = enabled))
        return enabled
    }

    fun cycleRumbleMode(): GamepadManager.RumbleMode {
        val next = callbacks?.onCycleRumbleMode() ?: when (state.rumbleMode) {
            GamepadManager.RumbleMode.OFF -> GamepadManager.RumbleMode.PAD
            GamepadManager.RumbleMode.PAD -> GamepadManager.RumbleMode.PHONE
            GamepadManager.RumbleMode.PHONE -> GamepadManager.RumbleMode.BOTH
            GamepadManager.RumbleMode.BOTH -> GamepadManager.RumbleMode.OFF
        }
        updateState(state.copy(rumbleMode = next))
        return next
    }

    fun triggerSaveBackup(): String {
        val msg = callbacks?.onTriggerSaveBackup() ?: context.getString(R.string.panel_backup_done)
        updateState(state.copy(statusMessage = msg))
        return msg
    }

    fun resumeGame() {
        hidePanel()
        callbacks?.onResumeGame()
    }

    fun quitToLauncher() {
        hidePanel()
        callbacks?.onQuitToLauncher()
    }

    private fun renderState() {
        val ctx = context
        fun onOff(on: Boolean) = ctx.getString(if (on) R.string.state_on else R.string.state_off)
        perfHudButton.text = ctx.getString(R.string.panel_perf_hud, ctx.getString(when (state.perfHudLevel) {
            PresetCatalog.PerfHudLevel.OFF -> R.string.perf_hud_off
            PresetCatalog.PerfHudLevel.COMPACT -> R.string.perf_hud_compact
            PresetCatalog.PerfHudLevel.FULL -> R.string.perf_hud_full
        }))
        touchEditButton.text = ctx.getString(if (state.isTouchEditMode) R.string.panel_touch_edit_on else R.string.panel_touch_edit)
        fluteButton.text = ctx.getString(R.string.panel_notes, onOff(state.isFluteVisible))
        gyroButton.text = ctx.getString(R.string.panel_gyro, onOff(state.isGyroEnabled))
        rumbleButton.text = ctx.getString(R.string.panel_rumble, ctx.getString(when (state.rumbleMode) {
            GamepadManager.RumbleMode.OFF -> R.string.rumble_off
            GamepadManager.RumbleMode.PAD -> R.string.rumble_pad
            GamepadManager.RumbleMode.PHONE -> R.string.rumble_phone
            GamepadManager.RumbleMode.BOTH -> R.string.rumble_both
        }))
        statusLabel.text = state.statusMessage
        statusLabel.visibility = if (state.statusMessage.isBlank()) GONE else VISIBLE
    }
}
