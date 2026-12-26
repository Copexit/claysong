// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Context
import android.view.MotionEvent
import android.view.Surface
import io.github.claysong.android.game.ClaysongGameActivity
import io.github.claysong.android.game.EdenTouchOverlayView
import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.TouchControllerModel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import kotlin.math.hypot

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InputAuditFixesTest {

    private lateinit var appContext: Context

    @Before
    fun setUp() {
        appContext = RuntimeEnvironment.getApplication()
        appContext.getSharedPreferences("claysong_touch_layouts", Context.MODE_PRIVATE)
            .edit()
            .clear()
            .commit()
    }

    @Test
    fun p0_floatingStickOrigin_touchDownLeftOfCenterEmitsZeroThenDragRightIsStrictlyPositive() {
        val w = 2400f
        val h = 1080f
        val density = 2.75f
        val layout = TouchControllerModel.defaultLayout(
            TouchControllerModel.ScreenProfile.CANDYBAR,
            w.toInt(),
            h.toInt(),
            density
        )
        val stick = layout.controls.getValue(TouchControllerModel.ControlId.LEFT_STICK)
        val (drawW, _) = TouchControllerModel.controlPixelSize(stick, w, h, density)
        val radius = drawW * 0.5f
        val centerX = stick.normX * w
        val centerY = stick.normY * h

        val processor = TouchControllerModel.TouchGamepadProcessor(deadzone = 0.08f, dynamicStickOrigin = true)

        // Land 30% left of the resting stick center
        val touchDownX = centerX - radius * 0.30f
        val downState = processor.onPointerDown(0, touchDownX, centerY, w, h, density, layout)
        assertEquals(0f, downState.lx, 1e-5f)
        assertEquals(0f, downState.ly, 1e-5f)
        assertNotNull(downState.leftStickOriginNormX)
        assertEquals(touchDownX / w, downState.leftStickOriginNormX!!, 1e-4f)
        assertEquals(centerY / h, downState.leftStickOriginNormY!!, 1e-4f)

        // Dragging right in small increments from touchDownX must NEVER emit negative lx
        for (step in 1..6) {
            val dragX = touchDownX + radius * (step * 0.15f)
            val moveState = processor.onPointerMove(0, dragX, centerY, w, h, density, layout)
            assertTrue("Expected lx >= 0 at step $step, got ${moveState.lx}", moveState.lx >= 0f)
            if (step >= 1) {
                assertTrue("Expected lx > 0 at step $step, got ${moveState.lx}", moveState.lx > 0f)
            }
        }

        // Release clears active origin and returns to neutral
        val upState = processor.onPointerUp(0, layout)
        assertEquals(0f, upState.lx, 1e-5f)
        assertEquals(0f, upState.ly, 1e-5f)
        assertNull(upState.leftStickOriginNormX)
        assertNull(upState.leftStickOriginNormY)
    }

    @Test
    fun p0_fixedStickOrigin_whenDynamicDisabledUsesRestingCenter() {
        val w = 2400f
        val h = 1080f
        val density = 2.75f
        val layout = TouchControllerModel.defaultLayout(
            TouchControllerModel.ScreenProfile.CANDYBAR,
            w.toInt(),
            h.toInt(),
            density
        )
        val stick = layout.controls.getValue(TouchControllerModel.ControlId.LEFT_STICK)
        val (drawW, _) = TouchControllerModel.controlPixelSize(stick, w, h, density)
        val radius = drawW * 0.5f
        val centerX = stick.normX * w
        val centerY = stick.normY * h

        val processor = TouchControllerModel.TouchGamepadProcessor(deadzone = 0.08f, dynamicStickOrigin = false)
        val downState = processor.onPointerDown(0, centerX - radius * 0.5f, centerY, w, h, density, layout)
        assertTrue("Fixed origin mode should emit negative lx left of center", downState.lx < -0.3f)
        assertEquals(stick.normX, downState.leftStickOriginNormX!!, 1e-4f)
    }

    @Test
    fun p2_radialDeadzoneRescaling_smoothRampFromDeadzoneToEdge() {
        val w = 2400f
        val h = 1080f
        val density = 2.75f
        val dz = 0.10f
        val layout = TouchControllerModel.defaultLayout(
            TouchControllerModel.ScreenProfile.CANDYBAR,
            w.toInt(),
            h.toInt(),
            density
        )
        val stick = layout.controls.getValue(TouchControllerModel.ControlId.LEFT_STICK)
        val (drawW, _) = TouchControllerModel.controlPixelSize(stick, w, h, density)
        val radius = drawW * 0.5f
        val cx = stick.normX * w
        val cy = stick.normY * h

        val processor = TouchControllerModel.TouchGamepadProcessor(deadzone = dz, dynamicStickOrigin = true)
        processor.onPointerDown(0, cx, cy, w, h, density, layout)

        // Inside deadzone -> 0
        val inside = processor.onPointerMove(0, cx + radius * 0.09f, cy, w, h, density, layout)
        assertEquals(0f, inside.lx, 1e-5f)

        // Just past deadzone (0.11) -> smooth small value (~0.0111), NOT a jump to 0.11
        val justPast = processor.onPointerMove(0, cx + radius * 0.11f, cy, w, h, density, layout)
        assertEquals((0.11f - dz) / (1f - dz), justPast.lx, 0.005f)
        assertTrue(justPast.lx < 0.03f)

        // Halfway between deadzone and edge (0.55) -> 0.5
        val mid = processor.onPointerMove(0, cx + radius * 0.55f, cy, w, h, density, layout)
        assertEquals(0.5f, mid.lx, 0.005f)

        // Diagonal beyond edge -> unit magnitude 1.0
        val diag = processor.onPointerMove(0, cx + radius * 1.2f, cy + radius * 1.2f, w, h, density, layout)
        val mag = hypot(diag.lx.toDouble(), diag.ly.toDouble()).toFloat()
        assertEquals(1.0f, mag, 0.005f)
        assertEquals(diag.lx, diag.ly, 0.005f)
    }

    @Test
    fun p2_multiPointerAntiTheft_secondPointerCannotStealActiveStick() {
        val w = 2400f
        val h = 1080f
        val density = 2.75f
        val layout = TouchControllerModel.defaultLayout(
            TouchControllerModel.ScreenProfile.CANDYBAR,
            w.toInt(),
            h.toInt(),
            density
        )
        val stick = layout.controls.getValue(TouchControllerModel.ControlId.LEFT_STICK)
        val (drawW, _) = TouchControllerModel.controlPixelSize(stick, w, h, density)
        val radius = drawW * 0.5f
        val cx = stick.normX * w
        val cy = stick.normY * h

        val processor = TouchControllerModel.TouchGamepadProcessor(deadzone = 0.08f, dynamicStickOrigin = true)
        processor.onPointerDown(0, cx, cy, w, h, density, layout)
        val moved = processor.onPointerMove(0, cx + radius * 0.8f, cy, w, h, density, layout)
        assertTrue(moved.lx > 0.7f)

        // Pointer 1 touches inside LEFT_STICK area and drags left -> must be ignored
        val afterSecondDown = processor.onPointerDown(1, cx - radius * 0.1f, cy, w, h, density, layout)
        assertEquals(moved.lx, afterSecondDown.lx, 1e-4f)
        assertEquals(moved.leftStickOriginNormX, afterSecondDown.leftStickOriginNormX)

        val afterSecondMove = processor.onPointerMove(1, cx - radius * 0.9f, cy, w, h, density, layout)
        assertEquals(moved.lx, afterSecondMove.lx, 1e-4f)

        val afterSecondUp = processor.onPointerUp(1, layout)
        assertEquals(moved.lx, afterSecondUp.lx, 1e-4f)
    }

    @Test
    fun p2_edenTouchOverlay_batchesActionMoveToSingleDispatch() {
        val view = EdenTouchOverlayView(appContext)
        view.layout(0, 0, 2000, 1000)

        var dispatchCount = 0
        var latestState = TouchControllerModel.VirtualPadState()
        view.onPadStateChanged = {
            dispatchCount++
            latestState = it
        }

        val layout = view.layoutStore.currentLayout()
        val stick = layout.controls.getValue(TouchControllerModel.ControlId.LEFT_STICK)
        val btnA = layout.controls.getValue(TouchControllerModel.ControlId.BUTTON_A)
        val sx = stick.normX * 2000f
        val sy = stick.normY * 1000f
        val ax = btnA.normX * 2000f
        val ay = btnA.normY * 1000f

        val down0 = MotionEvent.obtain(0L, 10L, MotionEvent.ACTION_DOWN, sx, sy, 0)
        view.onTouchEvent(down0)
        down0.recycle()

        val props = arrayOf(
            MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_FINGER },
            MotionEvent.PointerProperties().apply { id = 1; toolType = MotionEvent.TOOL_TYPE_FINGER }
        )
        val coordsDown = arrayOf(
            MotionEvent.PointerCoords().apply { x = sx; y = sy },
            MotionEvent.PointerCoords().apply { x = ax; y = ay }
        )
        val down1 = MotionEvent.obtain(
            0L, 20L,
            MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT),
            2, props, coordsDown, 0, 0, 1f, 1f, 0, 0, 0, 0
        )
        view.onTouchEvent(down1)
        down1.recycle()

        dispatchCount = 0
        val coordsMove = arrayOf(
            MotionEvent.PointerCoords().apply { x = sx + 80f; y = sy },
            MotionEvent.PointerCoords().apply { x = ax; y = ay }
        )
        val move = MotionEvent.obtain(
            0L, 30L, MotionEvent.ACTION_MOVE, 2, props, coordsMove, 0, 0, 1f, 1f, 0, 0, 0, 0
        )
        view.onTouchEvent(move)
        move.recycle()

        assertEquals("ACTION_MOVE with 2 pointers should dispatch exactly once", 1, dispatchCount)
        assertTrue(latestState.lx > 0f)
        assertTrue((latestState.buttonsMask and TouchControllerModel.BTN_A) != 0)
    }

    @Test
    fun p1_physicalKeyDpadAndTriggersNotClobberedByAxisMotion() {
        // Key events hold DPAD_UP and ZL; axis motion reports neutral hat & triggers (axisButtonsMask = 0)
        val physical = ClaysongGameActivity.PhysicalPadState(
            keyButtonsMask = TouchControllerModel.BTN_DPAD_UP or TouchControllerModel.BTN_ZL,
            axisButtonsMask = 0,
            lx = 0.5f,
            ly = 0f
        )
        assertEquals(
            TouchControllerModel.BTN_DPAD_UP or TouchControllerModel.BTN_ZL,
            physical.combinedButtonsMask
        )

        val merged = ClaysongGameActivity.mergeInputStates(
            touch = TouchControllerModel.VirtualPadState(),
            physical = physical,
            remapProfile = GamepadManager.ButtonRemapProfile(),
            fluteMask = 0
        )
        assertTrue((merged.buttonsMask and TouchControllerModel.BTN_DPAD_UP) != 0)
        assertTrue((merged.buttonsMask and TouchControllerModel.BTN_ZL) != 0)
        assertEquals(0.5f, merged.lx, 1e-5f)

        // Axis adds DPAD_RIGHT and ZR while key still holds DPAD_UP and ZL
        val physicalBoth = physical.copy(
            axisButtonsMask = TouchControllerModel.BTN_DPAD_RIGHT or TouchControllerModel.BTN_ZR,
            rt = 0.9f
        )
        val mergedBoth = ClaysongGameActivity.mergeInputStates(
            touch = TouchControllerModel.VirtualPadState(),
            physical = physicalBoth,
            remapProfile = GamepadManager.ButtonRemapProfile(),
            fluteMask = 0
        )
        assertTrue((mergedBoth.buttonsMask and TouchControllerModel.BTN_DPAD_UP) != 0)
        assertTrue((mergedBoth.buttonsMask and TouchControllerModel.BTN_DPAD_RIGHT) != 0)
        assertTrue((mergedBoth.buttonsMask and TouchControllerModel.BTN_ZL) != 0)
        assertTrue((mergedBoth.buttonsMask and TouchControllerModel.BTN_ZR) != 0)
        assertEquals(0.9f, mergedBoth.rt, 1e-5f)
    }

    @Test
    fun p1_mergedTouchAndPhysicalPreservesBothSourcesAndZeroesCleanly() {
        val touch = TouchControllerModel.VirtualPadState(
            buttonsMask = TouchControllerModel.BTN_A,
            lx = 0.4f,
            ly = -0.3f,
            lt = 0.8f
        )
        val physical = ClaysongGameActivity.PhysicalPadState(
            keyButtonsMask = TouchControllerModel.BTN_B,
            axisButtonsMask = TouchControllerModel.BTN_ZR,
            lx = 0.8f,
            rx = -0.6f,
            rt = 1.0f
        )
        val merged = ClaysongGameActivity.mergeInputStates(
            touch = touch,
            physical = physical,
            remapProfile = GamepadManager.ButtonRemapProfile(),
            fluteMask = TouchControllerModel.BTN_C_UP
        )
        assertTrue((merged.buttonsMask and TouchControllerModel.BTN_A) != 0)
        assertTrue((merged.buttonsMask and TouchControllerModel.BTN_B) != 0)
        assertTrue((merged.buttonsMask and TouchControllerModel.BTN_ZR) != 0)
        assertTrue((merged.buttonsMask and TouchControllerModel.BTN_C_UP) != 0)
        assertEquals(1.0f, merged.lx, 1e-5f) // 0.4 + 0.8 clamped to 1.0
        assertEquals(-0.3f, merged.ly, 1e-5f)
        assertEquals(-0.6f, merged.rx, 1e-5f)
        assertEquals(0.8f, merged.lt, 1e-5f)
        assertEquals(1.0f, merged.rt, 1e-5f)

        // Pause / focus-loss / disconnect zeroing produces all zeros
        val cleared = ClaysongGameActivity.mergeInputStates(
            touch = TouchControllerModel.VirtualPadState(),
            physical = ClaysongGameActivity.PhysicalPadState(),
            remapProfile = GamepadManager.ButtonRemapProfile(),
            fluteMask = 0
        )
        assertEquals(0, cleared.buttonsMask)
        assertEquals(0f, cleared.lx, 1e-5f)
        assertEquals(0f, cleared.ly, 1e-5f)
        assertEquals(0f, cleared.rx, 1e-5f)
        assertEquals(0f, cleared.ry, 1e-5f)
        assertEquals(0f, cleared.lt, 1e-5f)
        assertEquals(0f, cleared.rt, 1e-5f)
    }

    @Test
    fun p1_gyroDisplayRotation_mapsGravityAndLandscapeAxesToSdlFrame() {
        val g = 9.80665f
        // Flat face-up device: Android accel (0, 0, +g) -> SDL (0, +g, 0) in every display rotation
        for (rot in listOf(
            Surface.ROTATION_0,
            Surface.ROTATION_90,
            Surface.ROTATION_180,
            Surface.ROTATION_270
        )) {
            val (sx, sy, sz) = ClaysongGameActivity.rotateAndroidSensorToSdl(0f, 0f, g, rot)
            assertEquals("rot=$rot sx", 0f, sx, 1e-5f)
            assertEquals("rot=$rot sy", g, sy, 1e-5f)
            assertEquals("rot=$rot sz", 0f, sz, 1e-5f)
        }

        // Standard landscape (ROTATION_90): Android portrait +X points UP on screen, -Y points RIGHT
        val (r90x, r90y, r90z) = ClaysongGameActivity.rotateAndroidSensorToSdl(1f, 2f, 3f, Surface.ROTATION_90)
        assertEquals(-2f, r90x, 1e-5f) // screenRight = -y
        assertEquals(3f, r90y, 1e-5f)  // screenOut = z
        assertEquals(-1f, r90z, 1e-5f) // -screenUp = -x

        // Reverse landscape (ROTATION_270): Android portrait +Y points RIGHT, -X points UP
        val (r270x, r270y, r270z) = ClaysongGameActivity.rotateAndroidSensorToSdl(1f, 2f, 3f, Surface.ROTATION_270)
        assertEquals(2f, r270x, 1e-5f)  // screenRight = +y
        assertEquals(3f, r270y, 1e-5f)  // screenOut = z
        assertEquals(1f, r270z, 1e-5f)  // -screenUp = +x
    }
}
