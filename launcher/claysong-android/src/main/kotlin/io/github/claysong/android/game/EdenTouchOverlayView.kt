// SPDX-License-Identifier: GPL-3.0-or-later
// Touch overlay vector assets and default geometry adapted from Eden Emulator Project / yuzu Emulator Project.
package io.github.claysong.android.game

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.drawable.Drawable
import android.util.AttributeSet
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import androidx.annotation.DrawableRes
import androidx.core.content.ContextCompat
import io.github.claysong.android.R
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.launchercore.TouchControllerModel
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Eden-style multi-touch on-screen gamepad overlay for Claysong.
 *
 * Renders authentic Eden/yuzu vector drawables for the 8-way D-pad, Left/Right
 * analog sticks, A/B/X/Y, L/R/ZL/ZR, L3/R3, +/-, Home/Menu, and the 5-note
 * clay flute toggle. Supports live drag-and-drop layout editing with
 * snap-to-grid, per-screen (Cover / Inner / Candybar) layout persistence, and
 * automatic hiding when a physical USB or Bluetooth controller is active.
 */
class EdenTouchOverlayView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0
) : View(context, attrs, defStyleAttr) {

    companion object {
        private const val COLOR_TERRACOTTA = 0xFFD46A46.toInt()
        private const val COLOR_TERRACOTTA_LIGHT = 0xFFF2A477.toInt()
        private const val COLOR_SURFACE_DARK = 0xFF1E1917.toInt()
        private const val COLOR_BORDER_IDLE = 0xFFE6D5C7.toInt()
        private const val COLOR_GRID = 0x33FFFFFF
        private const val JOYSTICK_KNOB_RATIO = 0.56f
    }

    private val settingsStore: ClaysongSettingsStore = ClaysongSettingsStore(context)
    val layoutStore: TouchControllerModel.LayoutStore = TouchControllerModel.LayoutStore()
    private val processor: TouchControllerModel.TouchGamepadProcessor =
        TouchControllerModel.TouchGamepadProcessor()

    private val drawableCache = mutableMapOf<Int, Drawable?>()
    private val tempRectF = RectF()

    private var lastPadState: TouchControllerModel.VirtualPadState =
        TouchControllerModel.VirtualPadState()
    private var lastPanelPressed: Boolean = false
    private var lastFlutePressed: Boolean = false

    private var draggedControlId: TouchControllerModel.ControlId? = null
    private var dragPointerId: Int = MotionEvent.INVALID_POINTER_ID

    var isEditMode: Boolean = false
        private set

    var isPhysicalPadActive: Boolean = false
        private set

    var hapticsEnabled: Boolean = true

    var onPadStateChanged: ((TouchControllerModel.VirtualPadState) -> Unit)? = null
    var onPanelButtonPressed: (() -> Unit)? = null
    var onFluteTogglePressed: (() -> Unit)? = null
    var onLayoutEdited: ((TouchControllerModel.TouchLayout) -> Unit)? = null

    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 3f
    }
    private val editStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 3.5f
        color = COLOR_TERRACOTTA_LIGHT
        pathEffect = DashPathEffect(floatArrayOf(10f, 8f), 0f)
    }
    private val activeDragStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 5f
        color = COLOR_TERRACOTTA_LIGHT
    }
    private val gridPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f
        color = COLOR_GRID
    }

    init {
        isFocusable = false
        isClickable = true
        isHapticFeedbackEnabled = true
        hapticsEnabled = settingsStore.touchHapticsEnabled
        loadPersistedLayouts()
    }

    /** Settings > Controls > Song notes button: off hides the flute button in play (the layout editor still shows it). */
    private val fluteButtonEnabled: Boolean = settingsStore.fluteOverlayEnabled

    /** The layout as played: the saved one, with the flute button hidden while its setting is off. */
    /** A controller hides the touch controls; the menu button stays so the menu is always reachable. */
    private fun isMenuButtonOnly(): Boolean = !isEditMode && !layoutStore.shouldShowOverlay(isPhysicalPadActive)

    private fun shownLayout(): TouchControllerModel.TouchLayout {
        val layout = layoutStore.currentLayout()
        if (isMenuButtonOnly()) return TouchControllerModel.menuButtonOnly(layout)
        if (isEditMode || fluteButtonEnabled) return layout
        val flute = layout.controls[TouchControllerModel.ControlId.FLUTE_TOGGLE] ?: return layout
        return layout.copy(controls = layout.controls + (TouchControllerModel.ControlId.FLUTE_TOGGLE to flute.copy(visible = false)))
    }

    fun setTouchHapticsEnabled(enabled: Boolean) {
        hapticsEnabled = enabled
    }

    fun currentPadState(): TouchControllerModel.VirtualPadState = lastPadState

    fun activeProfile(): TouchControllerModel.ScreenProfile = layoutStore.activeProfile

    fun setInputMode(mode: TouchControllerModel.InputMode) {
        layoutStore.inputMode = mode
        updateOverlayVisibility()
    }

    fun setAutoHideOnPhysicalPad(autoHide: Boolean) {
        layoutStore.autoHideWhenPhysicalPadActive = autoHide
        updateOverlayVisibility()
    }

    fun setPhysicalPadActive(active: Boolean) {
        if (isPhysicalPadActive == active) return
        isPhysicalPadActive = active
        if (active) {
            clearActiveTouches()
        }
        updateOverlayVisibility()
    }

    fun setScreenProfile(profile: TouchControllerModel.ScreenProfile) {
        if (layoutStore.activeProfile == profile) return
        clearActiveTouches()
        layoutStore.activeProfile = profile
        invalidate()
    }

    fun setEditMode(enabled: Boolean) {
        if (isEditMode == enabled) return
        isEditMode = enabled
        draggedControlId = null
        dragPointerId = MotionEvent.INVALID_POINTER_ID
        clearActiveTouches()
        if (enabled) {
            visibility = VISIBLE
        } else {
            persistLayout(layoutStore.activeProfile)
            updateOverlayVisibility()
        }
        invalidate()
    }

    fun resetCurrentProfileLayout() {
        val reset = layoutStore.resetCurrentProfile(width, height, resources.displayMetrics.density)
        persistLayout(layoutStore.activeProfile)
        onLayoutEdited?.invoke(reset)
        invalidate()
    }

    fun clearActiveTouches() {
        lastPadState = processor.clear()
        lastPanelPressed = false
        lastFlutePressed = false
        onPadStateChanged?.invoke(lastPadState)
        invalidate()
    }

    fun updateOverlayVisibility() {
        if (isEditMode) {
            visibility = VISIBLE
            return
        }
        visibility = VISIBLE
        invalidate()
    }

    fun persistLayout(profile: TouchControllerModel.ScreenProfile = layoutStore.activeProfile) {
        settingsStore.saveTouchLayout(layoutStore.layoutFor(profile))
    }

    fun loadPersistedLayouts() {
        val savedActive = layoutStore.activeProfile
        for (profile in TouchControllerModel.ScreenProfile.entries) {
            layoutStore.activeProfile = profile
            val current = layoutStore.layoutFor(profile)
            val persisted = settingsStore.loadTouchLayout(profile)
            for ((id, placement) in persisted.controls) {
                val existing = current.controls[id]
                if (existing == null || placement.normX != existing.normX || placement.normY != existing.normY) {
                    layoutStore.moveControl(id, placement.normX, placement.normY)
                }
                layoutStore.setControlStyle(id, placement.scale, placement.opacity, placement.visible)
            }
        }
        layoutStore.activeProfile = savedActive
        invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (visibility != VISIBLE) return false
        val w = width.coerceAtLeast(1).toFloat()
        val h = height.coerceAtLeast(1).toFloat()
        val density = resources.displayMetrics.density

        if (isEditMode) {
            return handleEditTouch(event, w, h, density)
        }

        val layout = shownLayout()
        val actionMasked = event.actionMasked
        val actionIndex = event.actionIndex

        when (actionMasked) {
            MotionEvent.ACTION_DOWN,
            MotionEvent.ACTION_POINTER_DOWN -> {
                val pid = event.getPointerId(actionIndex)
                val px = event.getX(actionIndex).coerceIn(0f, w)
                val py = event.getY(actionIndex).coerceIn(0f, h)
                val hitControl = hitTestControl(px, py, w, h, density, layout) != null
                // Menu button only: a touch elsewhere goes to the game, as when the overlay was hidden.
                if (!hitControl && actionMasked == MotionEvent.ACTION_DOWN && isMenuButtonOnly()) return false
                if (hitControl && hapticsEnabled) {
                    performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                }
                dispatchPadState(
                    processor.onPointerDown(pid, px, py, w, h, density, layout),
                    hapticAlreadyFired = hitControl
                )
            }

            MotionEvent.ACTION_MOVE -> {
                for (i in 0 until event.pointerCount) {
                    val pid = event.getPointerId(i)
                    val px = event.getX(i).coerceIn(0f, w)
                    val py = event.getY(i).coerceIn(0f, h)
                    processor.updatePointerPosition(pid, px, py, w, h, density)
                }
                dispatchPadState(processor.currentState(layout), hapticAlreadyFired = false)
            }

            MotionEvent.ACTION_UP,
            MotionEvent.ACTION_POINTER_UP -> {
                val pid = event.getPointerId(actionIndex)
                dispatchPadState(processor.onPointerUp(pid, layout))
            }

            MotionEvent.ACTION_CANCEL -> {
                clearActiveTouches()
            }

            else -> return false
        }
        return true
    }

    private fun handleEditTouch(event: MotionEvent, w: Float, h: Float, density: Float): Boolean {
        val layout = layoutStore.currentLayout()
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                val hit = hitTestControl(event.x, event.y, w, h, density, layout)
                if (hit != null) {
                    draggedControlId = hit
                    dragPointerId = event.getPointerId(0)
                    invalidate()
                    return true
                }
                return false
            }

            MotionEvent.ACTION_MOVE -> {
                val id = draggedControlId ?: return false
                val idx = event.findPointerIndex(dragPointerId)
                if (idx < 0) return false
                val nx = (event.getX(idx) / w).coerceIn(0.03f, 0.97f)
                val ny = (event.getY(idx) / h).coerceIn(0.03f, 0.97f)
                val updated = layoutStore.moveControl(id, nx, ny)
                onLayoutEdited?.invoke(updated)
                invalidate()
                return true
            }

            MotionEvent.ACTION_UP,
            MotionEvent.ACTION_CANCEL -> {
                if (draggedControlId != null) {
                    persistLayout(layoutStore.activeProfile)
                    draggedControlId = null
                    dragPointerId = MotionEvent.INVALID_POINTER_ID
                    invalidate()
                    return true
                }
                return false
            }
        }
        return false
    }

    private fun hitTestControl(
        px: Float,
        py: Float,
        w: Float,
        h: Float,
        density: Float,
        layout: TouchControllerModel.TouchLayout
    ): TouchControllerModel.ControlId? {
        return TouchControllerModel.hitTestPixels(px, py, w, h, density, layout)
    }

    private fun dispatchPadState(
        state: TouchControllerModel.VirtualPadState,
        hapticAlreadyFired: Boolean = false
    ) {
        val newlyPressedButtons = state.buttonsMask and lastPadState.buttonsMask.inv()
        val panelEdge = state.panelButtonTapped && !lastPanelPressed
        val fluteEdge = state.fluteToggleTapped && !lastFlutePressed
        if (!hapticAlreadyFired && hapticsEnabled && (newlyPressedButtons != 0 || panelEdge || fluteEdge)) {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
        }
        lastPanelPressed = state.panelButtonTapped
        lastFlutePressed = state.fluteToggleTapped
        lastPadState = state

        onPadStateChanged?.invoke(state)
        if (panelEdge) {
            onPanelButtonPressed?.invoke()
        }
        if (fluteEdge) {
            onFluteTogglePressed?.invoke()
        }
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return

        val layout = shownLayout()
        val density = resources.displayMetrics.density

        if (isEditMode) {
            drawAlignmentGrid(canvas, w, h, layout.gridStep)
        }

        for (ctrl in layout.controls.values) {
            if (!ctrl.visible) continue
            val cx = ctrl.normX * w
            val cy = ctrl.normY * h
            val (drawW, drawH) = TouchControllerModel.controlPixelSize(ctrl, w, h, density)
            val alpha = (ctrl.opacity.coerceIn(0.15f, 1.0f) * 255f).roundToInt().coerceIn(38, 255)
            val isPressed = isControlPressed(ctrl.id)
            val isDragged = isEditMode && draggedControlId == ctrl.id

            when (ctrl.id) {
                TouchControllerModel.ControlId.LEFT_STICK,
                TouchControllerModel.ControlId.RIGHT_STICK -> {
                    val isLeft = ctrl.id == TouchControllerModel.ControlId.LEFT_STICK
                    val (sx, sy) = if (isLeft) {
                        lastPadState.lx to lastPadState.ly
                    } else {
                        lastPadState.rx to lastPadState.ry
                    }
                    val originNormX = if (isLeft) lastPadState.leftStickOriginNormX else lastPadState.rightStickOriginNormX
                    val originNormY = if (isLeft) lastPadState.leftStickOriginNormY else lastPadState.rightStickOriginNormY
                    val drawCx = if (!isEditMode && originNormX != null) originNormX * w else cx
                    val drawCy = if (!isEditMode && originNormY != null) originNormY * h else cy
                    drawJoystick(canvas, drawCx, drawCy, drawW, sx, sy, alpha, isPressed)
                }

                TouchControllerModel.ControlId.DPAD -> {
                    drawDpad(canvas, cx, cy, drawW, alpha)
                }

                TouchControllerModel.ControlId.FLUTE_TOGGLE -> {
                    drawFluteToggle(canvas, cx, cy, drawW * 0.5f, alpha, isPressed)
                }

                else -> {
                    val resId = drawableResFor(ctrl.id, isPressed)
                    drawCenteredVector(canvas, resId, cx, cy, drawW, drawH, alpha)
                }
            }

            if (isEditMode) {
                drawEditOutline(canvas, cx, cy, drawW, drawH, isDragged)
            }
        }
    }

    private fun drawJoystick(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        diameter: Float,
        sx: Float,
        sy: Float,
        alpha: Int,
        isPressed: Boolean
    ) {
        drawCenteredVector(canvas, R.drawable.overlay_joystick_range, cx, cy, diameter, diameter, alpha)
        val knobDiameter = diameter * JOYSTICK_KNOB_RATIO
        val maxOffset = (diameter - knobDiameter) * 0.5f
        val knobX = cx + sx * maxOffset
        val knobY = cy + sy * maxOffset
        val knobRes = if (isPressed) {
            R.drawable.overlay_joystick_depressed
        } else {
            R.drawable.overlay_joystick
        }
        drawCenteredVector(canvas, knobRes, knobX, knobY, knobDiameter, knobDiameter, alpha)
    }

    private fun drawDpad(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        diameter: Float,
        alpha: Int
    ) {
        val mask = lastPadState.buttonsMask
        val up = (mask and TouchControllerModel.BTN_DPAD_UP) != 0
        val down = (mask and TouchControllerModel.BTN_DPAD_DOWN) != 0
        val left = (mask and TouchControllerModel.BTN_DPAD_LEFT) != 0
        val right = (mask and TouchControllerModel.BTN_DPAD_RIGHT) != 0

        val (resId, rotationDeg) = when {
            up && left -> R.drawable.overlay_dpad_standard_diagonal_depressed to 0f
            up && right -> R.drawable.overlay_dpad_standard_diagonal_depressed to 90f
            down && right -> R.drawable.overlay_dpad_standard_diagonal_depressed to 180f
            down && left -> R.drawable.overlay_dpad_standard_diagonal_depressed to 270f
            up -> R.drawable.overlay_dpad_standard_cardinal_depressed to 0f
            right -> R.drawable.overlay_dpad_standard_cardinal_depressed to 90f
            down -> R.drawable.overlay_dpad_standard_cardinal_depressed to 180f
            left -> R.drawable.overlay_dpad_standard_cardinal_depressed to 270f
            else -> R.drawable.overlay_dpad_standard to 0f
        }

        if (rotationDeg == 0f) {
            drawCenteredVector(canvas, resId, cx, cy, diameter, diameter, alpha)
        } else {
            canvas.save()
            canvas.rotate(rotationDeg, cx, cy)
            drawCenteredVector(canvas, resId, cx, cy, diameter, diameter, alpha)
            canvas.restore()
        }
    }

    private fun drawFluteToggle(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        radius: Float,
        alpha: Int,
        isPressed: Boolean
    ) {
        fillPaint.color = if (isPressed) COLOR_TERRACOTTA else COLOR_SURFACE_DARK
        fillPaint.alpha = if (isPressed) (alpha + 55).coerceAtMost(245) else alpha
        canvas.drawCircle(cx, cy, radius, fillPaint)

        strokePaint.color = if (isPressed) COLOR_TERRACOTTA_LIGHT else COLOR_BORDER_IDLE
        strokePaint.alpha = (alpha + 55).coerceAtMost(255)
        canvas.drawCircle(cx, cy, radius, strokePaint)

        // 5-note clay flute ring emblem
        val ringR = radius * 0.48f
        val dotR = (radius * 0.12f).coerceAtLeast(2.5f)
        fillPaint.color = if (isPressed) Color.WHITE else COLOR_TERRACOTTA_LIGHT
        fillPaint.alpha = (alpha + 70).coerceAtMost(255)
        for (i in 0 until 5) {
            val angle = -PI / 2.0 + i * (2.0 * PI / 5.0)
            val dx = (cos(angle) * ringR).toFloat()
            val dy = (sin(angle) * ringR).toFloat()
            canvas.drawCircle(cx + dx, cy + dy, dotR, fillPaint)
        }
    }

    private fun drawEditOutline(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        drawW: Float,
        drawH: Float,
        isDragged: Boolean
    ) {
        val paint = if (isDragged) activeDragStrokePaint else editStrokePaint
        val pad = 4f
        if (drawW > drawH * 1.4f) {
            tempRectF.set(
                cx - drawW * 0.5f - pad,
                cy - drawH * 0.5f - pad,
                cx + drawW * 0.5f + pad,
                cy + drawH * 0.5f + pad
            )
            val corner = (drawH * 0.35f).coerceAtLeast(8f)
            canvas.drawRoundRect(tempRectF, corner, corner, paint)
        } else {
            canvas.drawCircle(cx, cy, maxOf(drawW, drawH) * 0.5f + pad, paint)
        }
    }

    private fun drawCenteredVector(
        canvas: Canvas,
        @DrawableRes resId: Int,
        cx: Float,
        cy: Float,
        widthPx: Float,
        heightPx: Float,
        alpha: Int
    ) {
        val drawable = cachedDrawable(resId)
        if (drawable == null) {
            fillPaint.color = COLOR_SURFACE_DARK
            fillPaint.alpha = alpha
            canvas.drawCircle(cx, cy, minOf(widthPx, heightPx) * 0.5f, fillPaint)
            return
        }
        val halfW = widthPx * 0.5f
        val halfH = heightPx * 0.5f
        drawable.setBounds(
            (cx - halfW).roundToInt(),
            (cy - halfH).roundToInt(),
            (cx + halfW).roundToInt(),
            (cy + halfH).roundToInt()
        )
        drawable.alpha = alpha
        drawable.draw(canvas)
    }

    private fun cachedDrawable(@DrawableRes resId: Int): Drawable? {
        return drawableCache.getOrPut(resId) {
            ContextCompat.getDrawable(context, resId)?.mutate()
        }
    }

    @DrawableRes
    private fun drawableResFor(id: TouchControllerModel.ControlId, depressed: Boolean): Int = when (id) {
        TouchControllerModel.ControlId.BUTTON_A ->
            if (depressed) R.drawable.overlay_facebutton_a_depressed else R.drawable.overlay_facebutton_a
        TouchControllerModel.ControlId.BUTTON_B ->
            if (depressed) R.drawable.overlay_facebutton_b_depressed else R.drawable.overlay_facebutton_b
        TouchControllerModel.ControlId.BUTTON_X ->
            if (depressed) R.drawable.overlay_facebutton_x_depressed else R.drawable.overlay_facebutton_x
        TouchControllerModel.ControlId.BUTTON_Y ->
            if (depressed) R.drawable.overlay_facebutton_y_depressed else R.drawable.overlay_facebutton_y
        TouchControllerModel.ControlId.BUTTON_PLUS ->
            if (depressed) R.drawable.overlay_facebutton_plus_depressed else R.drawable.overlay_facebutton_plus
        TouchControllerModel.ControlId.BUTTON_MINUS ->
            if (depressed) R.drawable.overlay_facebutton_minus_depressed else R.drawable.overlay_facebutton_minus
        TouchControllerModel.ControlId.BUTTON_L ->
            if (depressed) R.drawable.overlay_l_shoulder_depressed else R.drawable.overlay_l_shoulder
        TouchControllerModel.ControlId.BUTTON_R ->
            if (depressed) R.drawable.overlay_r_shoulder_depressed else R.drawable.overlay_r_shoulder
        TouchControllerModel.ControlId.BUTTON_ZL ->
            if (depressed) R.drawable.overlay_zl_trigger_depressed else R.drawable.overlay_zl_trigger
        TouchControllerModel.ControlId.BUTTON_ZR ->
            if (depressed) R.drawable.overlay_zr_trigger_depressed else R.drawable.overlay_zr_trigger
        TouchControllerModel.ControlId.BUTTON_L3 ->
            if (depressed) R.drawable.overlay_button_l3_depressed else R.drawable.overlay_button_l3
        TouchControllerModel.ControlId.BUTTON_R3 ->
            if (depressed) R.drawable.overlay_button_r3_depressed else R.drawable.overlay_button_r3
        TouchControllerModel.ControlId.PANEL_MENU ->
            if (depressed) R.drawable.overlay_facebutton_home_depressed else R.drawable.overlay_facebutton_home
        else -> R.drawable.overlay_facebutton_home
    }

    private fun drawAlignmentGrid(canvas: Canvas, w: Float, h: Float, gridStep: Float) {
        val step = gridStep.coerceIn(0.02f, 0.1f)
        var x = step
        while (x < 1f) {
            canvas.drawLine(x * w, 0f, x * w, h, gridPaint)
            x += step
        }
        var y = step
        while (y < 1f) {
            canvas.drawLine(0f, y * h, w, y * h, gridPaint)
            y += step
        }
    }

    private fun isControlPressed(id: TouchControllerModel.ControlId): Boolean {
        return when (id) {
            TouchControllerModel.ControlId.PANEL_MENU -> lastPadState.panelButtonTapped
            TouchControllerModel.ControlId.FLUTE_TOGGLE -> lastPadState.fluteToggleTapped
            TouchControllerModel.ControlId.LEFT_STICK ->
                lastPadState.leftStickOriginNormX != null || lastPadState.lx != 0f || lastPadState.ly != 0f
            TouchControllerModel.ControlId.RIGHT_STICK ->
                lastPadState.rightStickOriginNormX != null || lastPadState.rx != 0f || lastPadState.ry != 0f
            TouchControllerModel.ControlId.DPAD ->
                (lastPadState.buttonsMask and (
                    TouchControllerModel.BTN_DPAD_UP or
                        TouchControllerModel.BTN_DPAD_DOWN or
                        TouchControllerModel.BTN_DPAD_LEFT or
                        TouchControllerModel.BTN_DPAD_RIGHT
                    )) != 0
            else -> id.buttonBit != 0 && (lastPadState.buttonsMask and id.buttonBit) != 0
        }
    }
}
