// SPDX-License-Identifier: GPL-3.0-or-later
// Default touch overlay geometry adapted from Eden Emulator Project / yuzu Emulator Project.
package io.github.claysong.launchercore

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.hypot
import kotlin.math.min

/**
 * Eden-style on-screen gamepad touch controller model and layout editor.
 * Supports per-screen saved layouts (cover, inner, candybar), per-control
 * scale and opacity, snap-to-grid editing, and automatic hiding whenever a
 * physical USB/Bluetooth controller is active.
 */
object TouchControllerModel {

    // Standard Switch/Pro button bitmask matching REQ-09 nativeSubmitVirtualPadState
    const val BTN_A: Int = 1 shl 0
    const val BTN_B: Int = 1 shl 1
    const val BTN_X: Int = 1 shl 2
    const val BTN_Y: Int = 1 shl 3
    const val BTN_L: Int = 1 shl 4
    const val BTN_R: Int = 1 shl 5
    const val BTN_ZL: Int = 1 shl 6
    const val BTN_ZR: Int = 1 shl 7
    const val BTN_PLUS: Int = 1 shl 8
    const val BTN_MINUS: Int = 1 shl 9
    const val BTN_L3: Int = 1 shl 10
    const val BTN_R3: Int = 1 shl 11
    const val BTN_DPAD_UP: Int = 1 shl 12
    const val BTN_DPAD_DOWN: Int = 1 shl 13
    const val BTN_DPAD_LEFT: Int = 1 shl 14
    const val BTN_DPAD_RIGHT: Int = 1 shl 15
    const val BTN_C_UP: Int = 1 shl 16
    const val BTN_C_DOWN: Int = 1 shl 17
    const val BTN_C_LEFT: Int = 1 shl 18
    const val BTN_C_RIGHT: Int = 1 shl 19

    enum class ScreenProfile {
        COVER,
        INNER,
        CANDYBAR
    }

    enum class InputMode(val envValue: String) {
        PAD_ONLY("pad_only"),
        TOUCH_GAMEPAD("touch_gamepad")
    }

    enum class Edge {
        START,
        CENTER,
        END
    }

    /**
     * Exact Eden/Recompia corner-anchored default geometry specification.
     * Diameter/width = size * base * scale, where base = min(w, h).coerceAtMost(400dp).
     * aspectRatio = height / width of the corresponding vector drawable.
     */
    data class EdenAnchorSpec(
        val size: Float,
        val edge: Edge,
        val dx: Float,
        val fromTop: Boolean,
        val dy: Float,
        val aspectRatio: Float = 1.0f
    )

    enum class ControlId(val buttonBit: Int = 0, val isStick: Boolean = false) {
        LEFT_STICK(isStick = true),
        RIGHT_STICK(isStick = true),
        DPAD(0),
        BUTTON_A(BTN_A),
        BUTTON_B(BTN_B),
        BUTTON_X(BTN_X),
        BUTTON_Y(BTN_Y),
        BUTTON_L(BTN_L),
        BUTTON_R(BTN_R),
        BUTTON_ZL(BTN_ZL),
        BUTTON_ZR(BTN_ZR),
        BUTTON_L3(BTN_L3),
        BUTTON_R3(BTN_R3),
        BUTTON_PLUS(BTN_PLUS),
        BUTTON_MINUS(BTN_MINUS),
        FLUTE_TOGGLE(0),
        PANEL_MENU(0)
    }

    data class ControlPlacement(
        val id: ControlId,
        val normX: Float,
        val normY: Float,
        val radiusNorm: Float,
        val scale: Float = 1.0f,
        val opacity: Float = 0.65f,
        val visible: Boolean = true
    ) {
        val effectiveRadius: Float
            get() = (radiusNorm * scale).coerceIn(0.025f, 0.35f)
    }

    data class TouchLayout(
        val profile: ScreenProfile,
        val globalScale: Float = 1.0f,
        val globalOpacity: Float = 0.65f,
        val snapToGrid: Boolean = true,
        val gridStep: Float = 0.02f,
        val controls: Map<ControlId, ControlPlacement>
    )

    data class VirtualPadState(
        val buttonsMask: Int = 0,
        val lx: Float = 0f,
        val ly: Float = 0f,
        val rx: Float = 0f,
        val ry: Float = 0f,
        val lt: Float = 0f,
        val rt: Float = 0f,
        val panelButtonTapped: Boolean = false,
        val fluteToggleTapped: Boolean = false,
        val leftStickOriginNormX: Float? = null,
        val leftStickOriginNormY: Float? = null,
        val rightStickOriginNormX: Float? = null,
        val rightStickOriginNormY: Float? = null
    )

    private const val SHOULDER_ASPECT_RATIO = 98.58f / 244.91f
    private const val STICK_CLICK_ASPECT_RATIO = 37.265f / 34.963f
    const val HIT_RADIUS_SCALE: Float = 0.56f
    const val MIN_HIT_HALF_W_PX: Float = 32f
    const val MIN_HIT_HALF_H_PX: Float = 28f

    /**
     * Returns the exact Eden corner-anchored default specification for [id].
     */
    fun edenSpec(id: ControlId): EdenAnchorSpec = when (id) {
        ControlId.BUTTON_A -> EdenAnchorSpec(0.11f, Edge.END, 0.26f, false, 0.34f)
        ControlId.BUTTON_B -> EdenAnchorSpec(0.11f, Edge.END, 0.365f, false, 0.24f)
        ControlId.BUTTON_X -> EdenAnchorSpec(0.11f, Edge.END, 0.365f, false, 0.44f)
        ControlId.BUTTON_Y -> EdenAnchorSpec(0.11f, Edge.END, 0.47f, false, 0.34f)
        ControlId.BUTTON_PLUS -> EdenAnchorSpec(0.07f, Edge.CENTER, 0.12f, false, 0.07f)
        ControlId.BUTTON_MINUS -> EdenAnchorSpec(0.07f, Edge.CENTER, -0.12f, false, 0.07f)
        ControlId.BUTTON_L -> EdenAnchorSpec(0.26f, Edge.START, 0.18f, false, 0.78f, SHOULDER_ASPECT_RATIO)
        ControlId.BUTTON_R -> EdenAnchorSpec(0.26f, Edge.END, 0.18f, false, 0.78f, SHOULDER_ASPECT_RATIO)
        ControlId.BUTTON_ZL -> EdenAnchorSpec(0.26f, Edge.START, 0.18f, false, 0.92f, SHOULDER_ASPECT_RATIO)
        ControlId.BUTTON_ZR -> EdenAnchorSpec(0.26f, Edge.END, 0.18f, false, 0.92f, SHOULDER_ASPECT_RATIO)
        ControlId.BUTTON_L3 -> EdenAnchorSpec(0.155f, Edge.START, 0.75f, false, 0.50f, STICK_CLICK_ASPECT_RATIO)
        ControlId.BUTTON_R3 -> EdenAnchorSpec(0.155f, Edge.END, 0.75f, false, 0.50f, STICK_CLICK_ASPECT_RATIO)
        ControlId.LEFT_STICK -> EdenAnchorSpec(0.30f, Edge.START, 0.31f, false, 0.45f)
        ControlId.RIGHT_STICK -> EdenAnchorSpec(0.30f, Edge.END, 0.85f, false, 0.24f)
        ControlId.DPAD -> EdenAnchorSpec(0.25f, Edge.START, 0.70f, false, 0.20f)
        ControlId.PANEL_MENU -> EdenAnchorSpec(0.07f, Edge.CENTER, 0.0f, true, 0.06f)
        ControlId.FLUTE_TOGGLE -> EdenAnchorSpec(0.09f, Edge.CENTER, 0.16f, true, 0.06f)
    }

    /**
     * Computes Eden's base sizing dimension: min(w, h) capped at 400dp.
     */
    fun edenBaseDimension(widthPx: Float, heightPx: Float, density: Float): Float {
        val safeDensity = density.coerceAtLeast(0.5f)
        return min(widthPx.coerceAtLeast(1f), heightPx.coerceAtLeast(1f))
            .coerceAtMost(400f * safeDensity)
    }

    /**
     * Computes the rendered pixel width and height for [placement] on a canvas
     * of size [widthPx] x [heightPx] at [density].
     */
    fun controlPixelSize(
        placement: ControlPlacement,
        widthPx: Float,
        heightPx: Float,
        density: Float
    ): Pair<Float, Float> {
        val spec = edenSpec(placement.id)
        val base = edenBaseDimension(widthPx, heightPx, density)
        val drawWidth = (spec.size * base * placement.scale).coerceAtLeast(24f)
        val drawHeight = (drawWidth * spec.aspectRatio).coerceAtLeast(20f)
        return drawWidth to drawHeight
    }

    fun defaultLayout(
        profile: ScreenProfile,
        widthPx: Int,
        heightPx: Int,
        density: Float
    ): TouchLayout {
        val w = widthPx.coerceAtLeast(1).toFloat()
        val h = heightPx.coerceAtLeast(1).toFloat()
        val base = edenBaseDimension(w, h, density)
        return layoutForBase(profile, base / w, base / h)
    }

    /**
     * The default layout of a canvas whose base dimension is [baseOfWidth] of its width and [baseOfHeight] of its
     * height: the normalized positions depend on nothing else.
     */
    private fun layoutForBase(profile: ScreenProfile, baseOfWidth: Float, baseOfHeight: Float): TouchLayout {
        val items = ControlId.entries.associateWith { id ->
            val spec = edenSpec(id)
            val nx = when (spec.edge) {
                Edge.START -> spec.dx * baseOfWidth
                Edge.CENTER -> 0.5f + spec.dx * baseOfWidth
                Edge.END -> 1f - spec.dx * baseOfWidth
            }
            val ny = if (spec.fromTop) spec.dy * baseOfHeight else 1f - spec.dy * baseOfHeight
            ControlPlacement(
                id = id,
                normX = nx.coerceIn(0.03f, 0.97f),
                normY = ny.coerceIn(0.03f, 0.97f),
                radiusNorm = (spec.size * 0.5f).coerceIn(0.025f, 0.25f)
            )
        }

        return TouchLayout(profile = profile, controls = items)
    }

    /**
     * The default layout of each profile before the real canvas size is known, from reference proportions:
     * COVER an ultra-wide 27:11 screen whose short side is the base; INNER a near-square 135:116 screen where the
     * base is the 400 dp cap, 35/72 of the width and 525/928 of the height; CANDYBAR a 20:9 phone.
     */
    fun defaultLayout(profile: ScreenProfile): TouchLayout {
        return when (profile) {
            ScreenProfile.COVER -> layoutForBase(profile, 11f / 27f, 1f)
            ScreenProfile.INNER -> layoutForBase(profile, 35f / 72f, 525f / 928f)
            ScreenProfile.CANDYBAR -> defaultLayout(profile, 2400, 1080, 2.75f)
        }
    }

    /**
     * Stores per-screen layouts and supports live Eden-style layout editing
     * plus auto-hide visibility rules when a physical gamepad is active.
     */
    class LayoutStore {
        private val layouts = mutableMapOf(
            ScreenProfile.COVER to defaultLayout(ScreenProfile.COVER),
            ScreenProfile.INNER to defaultLayout(ScreenProfile.INNER),
            ScreenProfile.CANDYBAR to defaultLayout(ScreenProfile.CANDYBAR)
        )

        var activeProfile: ScreenProfile = ScreenProfile.CANDYBAR
        var inputMode: InputMode = InputMode.TOUCH_GAMEPAD
        var autoHideWhenPhysicalPadActive: Boolean = true

        fun currentLayout(): TouchLayout = layouts.getValue(activeProfile)

        fun layoutFor(profile: ScreenProfile): TouchLayout = layouts.getValue(profile)

        fun shouldShowOverlay(physicalPadConnected: Boolean): Boolean {
            if (inputMode == InputMode.PAD_ONLY) return false
            if (autoHideWhenPhysicalPadActive && physicalPadConnected) return false
            return true
        }

        fun moveControl(id: ControlId, newNormX: Float, newNormY: Float): TouchLayout {
            val layout = currentLayout()
            val existing = layout.controls[id] ?: return layout
            val snappedX = snap(newNormX.coerceIn(0.03f, 0.97f), layout)
            val snappedY = snap(newNormY.coerceIn(0.03f, 0.97f), layout)
            val updated = layout.copy(
                controls = layout.controls + (id to existing.copy(normX = snappedX, normY = snappedY))
            )
            layouts[activeProfile] = updated
            return updated
        }

        fun setControlStyle(id: ControlId, scale: Float, opacity: Float, visible: Boolean = true): TouchLayout {
            val layout = currentLayout()
            val existing = layout.controls[id] ?: return layout
            val updated = layout.copy(
                controls = layout.controls + (
                    id to existing.copy(
                        scale = scale.coerceIn(0.5f, 2.0f),
                        opacity = opacity.coerceIn(0.15f, 1.0f),
                        visible = visible
                    )
                    )
            )
            layouts[activeProfile] = updated
            return updated
        }

        fun setGlobalOpacity(opacity: Float): TouchLayout {
            val clamped = opacity.coerceIn(0.15f, 1.0f)
            val layout = currentLayout()
            val updatedControls = layout.controls.mapValues { (_, c) -> c.copy(opacity = clamped) }
            val updated = layout.copy(globalOpacity = clamped, controls = updatedControls)
            layouts[activeProfile] = updated
            return updated
        }

        fun resetCurrentProfile(): TouchLayout {
            val reset = defaultLayout(activeProfile)
            layouts[activeProfile] = reset
            return reset
        }

        fun resetCurrentProfile(widthPx: Int, heightPx: Int, density: Float): TouchLayout {
            val reset = if (widthPx > 0 && heightPx > 0) {
                defaultLayout(activeProfile, widthPx, heightPx, density)
            } else {
                defaultLayout(activeProfile)
            }
            layouts[activeProfile] = reset
            return reset
        }

        private fun snap(value: Float, layout: TouchLayout): Float {
            if (!layout.snapToGrid || layout.gridStep <= 0f) return value
            val steps = kotlin.math.round(value / layout.gridStep)
            return (steps * layout.gridStep).coerceIn(0.03f, 0.97f)
        }
    }

    /**
     * Unified pixel-space hit-test shared between [TouchGamepadProcessor] and
     * [EdenTouchOverlayView] so touch capture, haptics, and edit-mode drag use
     * identical hit bounds.
     */
    /**
     * The layout shown while a physical controller hides the touch controls: only the menu button stays,
     * so the in-game menu is always reachable (a controller's own Home key may be taken by the system).
     */
    fun menuButtonOnly(layout: TouchLayout): TouchLayout =
        layout.copy(controls = layout.controls.mapValues { (id, c) -> c.copy(visible = id == ControlId.PANEL_MENU) })

    fun hitTestPixels(
        px: Float,
        py: Float,
        widthPx: Float,
        heightPx: Float,
        density: Float,
        layout: TouchLayout
    ): ControlId? {
        var best: ControlId? = null
        var bestDist = Float.MAX_VALUE
        for (ctrl in layout.controls.values) {
            if (!ctrl.visible) continue
            val cx = ctrl.normX * widthPx
            val cy = ctrl.normY * heightPx
            val (drawW, drawH) = controlPixelSize(ctrl, widthPx, heightPx, density)
            val halfW = (drawW * HIT_RADIUS_SCALE).coerceAtLeast(MIN_HIT_HALF_W_PX)
            val halfH = (drawH * HIT_RADIUS_SCALE).coerceAtLeast(MIN_HIT_HALF_H_PX)
            val dx = px - cx
            val dy = py - cy
            val isWidePill = drawW > drawH * 1.4f
            val inside = if (isWidePill) {
                abs(dx) <= halfW && abs(dy) <= halfH
            } else {
                hypot(dx.toDouble(), dy.toDouble()).toFloat() <= halfW
            }
            if (inside) {
                val dist = hypot(dx.toDouble(), dy.toDouble()).toFloat()
                if (dist < bestDist) {
                    bestDist = dist
                    best = ctrl.id
                }
            }
        }
        return best
    }

    /**
     * Maps multi-touch pointer events strictly to the on-screen virtual gamepad
     * controls (buttons, 8-way D-pad, and analog sticks) for REQ-09 nativeSubmitVirtualPadState.
     */
    class TouchGamepadProcessor(
        private val deadzone: Float = 0.08f,
        var dynamicStickOrigin: Boolean = true
    ) {
        private data class ActivePointer(
            val controlId: ControlId,
            val normX: Float,
            val normY: Float,
            val originNormX: Float,
            val originNormY: Float,
            val widthPx: Float = 1f,
            val heightPx: Float = 1f,
            val density: Float = 1f,
            val pixelSpace: Boolean = false
        )

        private val activePointers = mutableMapOf<Int, ActivePointer>()

        private fun isStickOwnedByOther(controlId: ControlId, pointerId: Int): Boolean {
            if (!controlId.isStick) return false
            return activePointers.any { (id, ptr) -> id != pointerId && ptr.controlId == controlId }
        }

        private fun resolveOrigin(
            controlId: ControlId,
            touchNormX: Float,
            touchNormY: Float,
            layout: TouchLayout
        ): Pair<Float, Float> {
            val placement = layout.controls[controlId]
            if (controlId.isStick && dynamicStickOrigin) {
                return touchNormX to touchNormY
            }
            return if (placement != null) {
                placement.normX to placement.normY
            } else {
                touchNormX to touchNormY
            }
        }

        fun onPointerDown(pointerId: Int, normX: Float, normY: Float, layout: TouchLayout): VirtualPadState {
            val hit = hitTestNormalized(normX, normY, layout)
            if (hit != null && !isStickOwnedByOther(hit, pointerId)) {
                val (ox, oy) = resolveOrigin(hit, normX, normY, layout)
                activePointers[pointerId] = ActivePointer(
                    controlId = hit,
                    normX = normX,
                    normY = normY,
                    originNormX = ox,
                    originNormY = oy
                )
            }
            return buildState(layout)
        }

        fun onPointerDown(
            pointerId: Int,
            px: Float,
            py: Float,
            widthPx: Float,
            heightPx: Float,
            density: Float,
            layout: TouchLayout
        ): VirtualPadState {
            val hit = hitTestPixels(px, py, widthPx, heightPx, density, layout)
            if (hit != null && !isStickOwnedByOther(hit, pointerId)) {
                val nx = (px / widthPx.coerceAtLeast(1f)).coerceIn(0f, 1f)
                val ny = (py / heightPx.coerceAtLeast(1f)).coerceIn(0f, 1f)
                val (ox, oy) = resolveOrigin(hit, nx, ny, layout)
                activePointers[pointerId] = ActivePointer(
                    controlId = hit,
                    normX = nx,
                    normY = ny,
                    originNormX = ox,
                    originNormY = oy,
                    widthPx = widthPx.coerceAtLeast(1f),
                    heightPx = heightPx.coerceAtLeast(1f),
                    density = density.coerceAtLeast(0.5f),
                    pixelSpace = true
                )
            }
            return buildState(layout)
        }

        fun onPointerMove(pointerId: Int, normX: Float, normY: Float, layout: TouchLayout): VirtualPadState {
            val existing = activePointers[pointerId] ?: return buildState(layout)
            activePointers[pointerId] = existing.copy(normX = normX, normY = normY)
            return buildState(layout)
        }

        fun updatePointerPosition(
            pointerId: Int,
            px: Float,
            py: Float,
            widthPx: Float,
            heightPx: Float,
            density: Float
        ): Boolean {
            val existing = activePointers[pointerId] ?: return false
            activePointers[pointerId] = existing.copy(
                normX = (px / widthPx.coerceAtLeast(1f)).coerceIn(0f, 1f),
                normY = (py / heightPx.coerceAtLeast(1f)).coerceIn(0f, 1f),
                widthPx = widthPx.coerceAtLeast(1f),
                heightPx = heightPx.coerceAtLeast(1f),
                density = density.coerceAtLeast(0.5f),
                pixelSpace = true
            )
            return true
        }

        fun onPointerMove(
            pointerId: Int,
            px: Float,
            py: Float,
            widthPx: Float,
            heightPx: Float,
            density: Float,
            layout: TouchLayout
        ): VirtualPadState {
            updatePointerPosition(pointerId, px, py, widthPx, heightPx, density)
            return buildState(layout)
        }

        fun currentState(layout: TouchLayout): VirtualPadState = buildState(layout)

        fun onPointerUp(pointerId: Int, layout: TouchLayout): VirtualPadState {
            activePointers.remove(pointerId)
            return buildState(layout)
        }

        fun clear(): VirtualPadState {
            activePointers.clear()
            return VirtualPadState()
        }

        private fun hitTestNormalized(normX: Float, normY: Float, layout: TouchLayout): ControlId? {
            var best: ControlId? = null
            var bestDist = Float.MAX_VALUE
            for (ctrl in layout.controls.values) {
                if (!ctrl.visible) continue
                val dist = hypot((normX - ctrl.normX).toDouble(), (normY - ctrl.normY).toDouble()).toFloat()
                if (dist <= ctrl.effectiveRadius && dist < bestDist) {
                    bestDist = dist
                    best = ctrl.id
                }
            }
            return best
        }

        private fun buildState(layout: TouchLayout): VirtualPadState {
            var mask = 0
            var lx = 0f
            var ly = 0f
            var rx = 0f
            var ry = 0f
            var lt = 0f
            var rt = 0f
            var panelTapped = false
            var fluteTapped = false
            var leftOriginX: Float? = null
            var leftOriginY: Float? = null
            var rightOriginX: Float? = null
            var rightOriginY: Float? = null

            for ((_, pointer) in activePointers) {
                val ctrlId = pointer.controlId
                val placement = layout.controls[ctrlId] ?: continue
                when (ctrlId) {
                    ControlId.LEFT_STICK -> {
                        val (sx, sy) = computeStickAxis(pointer, placement)
                        lx = sx
                        ly = sy
                        leftOriginX = pointer.originNormX
                        leftOriginY = pointer.originNormY
                    }
                    ControlId.RIGHT_STICK -> {
                        val (sx, sy) = computeStickAxis(pointer, placement)
                        rx = sx
                        ry = sy
                        rightOriginX = pointer.originNormX
                        rightOriginY = pointer.originNormY
                    }
                    ControlId.DPAD -> {
                        mask = mask or computeDpadMask(pointer, placement)
                    }
                    ControlId.BUTTON_ZL -> {
                        mask = mask or ctrlId.buttonBit
                        lt = 1f
                    }
                    ControlId.BUTTON_ZR -> {
                        mask = mask or ctrlId.buttonBit
                        rt = 1f
                    }
                    ControlId.PANEL_MENU -> panelTapped = true
                    ControlId.FLUTE_TOGGLE -> fluteTapped = true
                    else -> mask = mask or ctrlId.buttonBit
                }
            }

            return VirtualPadState(
                buttonsMask = mask,
                lx = lx,
                ly = ly,
                rx = rx,
                ry = ry,
                lt = lt,
                rt = rt,
                panelButtonTapped = panelTapped,
                fluteToggleTapped = fluteTapped,
                leftStickOriginNormX = leftOriginX,
                leftStickOriginNormY = leftOriginY,
                rightStickOriginNormX = rightOriginX,
                rightStickOriginNormY = rightOriginY
            )
        }

        private fun computeRelativeOffset(
            pointer: ActivePointer,
            placement: ControlPlacement
        ): Pair<Float, Float> {
            val centerX = if (pointer.controlId.isStick) pointer.originNormX else placement.normX
            val centerY = if (pointer.controlId.isStick) pointer.originNormY else placement.normY
            return if (pointer.pixelSpace) {
                val (drawW, _) = controlPixelSize(placement, pointer.widthPx, pointer.heightPx, pointer.density)
                val radius = (drawW * 0.5f).coerceAtLeast(12f)
                val dx = (pointer.normX - centerX) * pointer.widthPx / radius
                val dy = (pointer.normY - centerY) * pointer.heightPx / radius
                dx to dy
            } else {
                val radius = placement.effectiveRadius.coerceAtLeast(0.01f)
                val dx = (pointer.normX - centerX) / radius
                val dy = (pointer.normY - centerY) / radius
                dx to dy
            }
        }

        private fun computeStickAxis(pointer: ActivePointer, placement: ControlPlacement): Pair<Float, Float> {
            val (dx, dy) = computeRelativeOffset(pointer, placement)
            val mag = hypot(dx.toDouble(), dy.toDouble()).toFloat()
            val dz = deadzone.coerceIn(0f, 0.95f)
            if (mag < dz || mag <= 1e-6f) return 0f to 0f
            val scaled = ((mag - dz) / (1f - dz)).coerceIn(0f, 1f)
            val ux = dx / mag
            val uy = dy / mag
            return (ux * scaled).coerceIn(-1f, 1f) to (uy * scaled).coerceIn(-1f, 1f)
        }

        private fun computeDpadMask(pointer: ActivePointer, placement: ControlPlacement): Int {
            val (dx, dy) = computeRelativeOffset(pointer, placement)
            val mag = hypot(dx.toDouble(), dy.toDouble()).toFloat()
            if (mag < 0.15f) return 0
            val deg = atan2(dy.toDouble(), dx.toDouble()) * (180.0 / PI)
            return when {
                deg >= -112.5 && deg < -67.5 -> BTN_DPAD_UP
                deg >= -67.5 && deg < -22.5 -> BTN_DPAD_UP or BTN_DPAD_RIGHT
                deg >= -22.5 && deg < 22.5 -> BTN_DPAD_RIGHT
                deg >= 22.5 && deg < 67.5 -> BTN_DPAD_DOWN or BTN_DPAD_RIGHT
                deg >= 67.5 && deg < 112.5 -> BTN_DPAD_DOWN
                deg >= 112.5 && deg < 157.5 -> BTN_DPAD_DOWN or BTN_DPAD_LEFT
                deg >= 157.5 || deg < -157.5 -> BTN_DPAD_LEFT
                else -> BTN_DPAD_UP or BTN_DPAD_LEFT
            }
        }
    }
}
