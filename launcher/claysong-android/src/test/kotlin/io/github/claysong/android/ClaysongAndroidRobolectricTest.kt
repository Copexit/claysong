// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Context
import android.text.TextUtils
import android.view.MotionEvent
import android.view.View
import android.widget.TextView
import androidx.core.widget.TextViewCompat
import io.github.claysong.android.game.AndroidPerfHudOverlayView
import io.github.claysong.android.game.EdenTouchOverlayView
import io.github.claysong.android.game.FluteOverlayView
import io.github.claysong.android.game.InGamePanelOverlay
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.ui.LauncherUiHelpers
import io.github.claysong.family.CertPinVerifier
import io.github.claysong.launchercore.DumpVerifier
import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.LogScrubber
import io.github.claysong.launchercore.SaveManager
import io.github.claysong.launchercore.TouchControllerModel
import io.github.claysong.updater.ManifestJson
import io.github.claysong.updater.ManifestVerifier
import io.github.claysong.updater.PinnedPublicKey
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import io.github.claysong.android.settings.ClaysongSettingsStore
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.File
import java.security.KeyPairGenerator
import java.security.Signature
import java.util.Base64
import java.util.zip.ZipFile

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ClaysongAndroidRobolectricTest {

    @get:Rule
    val tempFolder: TemporaryFolder = TemporaryFolder()

    private lateinit var appContext: Context

    @Before
    fun setUp() {
        appContext = RuntimeEnvironment.getApplication()
        appContext.getSharedPreferences("claysong_touch_layouts", Context.MODE_PRIVATE)
            .edit()
            .clear()
            .commit()
    }

    @After
    fun tearDown() {
        EngineApiBridge.testCacheKeyProvider = null
    }

    @Test
    fun engineApiBridge_queryCacheKeyParsesSection11JsonAndFailsClosed() {
        assertNull(EngineApiBridge.queryCacheKey("/missing/env.txt"))
        EngineApiBridge.testCacheKeyProvider = { """{"schema":2,"cache_key":"abc","driver_build_id":"drv"}""" }
        assertNull("Unsupported schema must fail closed", EngineApiBridge.queryCacheKey("/env.txt"))
        EngineApiBridge.testCacheKeyProvider = { """{"schema":1,"cache_key":"","driver_build_id":"drv"}""" }
        assertNull("Blank cache_key must fail closed", EngineApiBridge.queryCacheKey("/env.txt"))
        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"0123456789abcdef","driver_build_id":"turnip_v6d","engine_build_id":"b38567a9"}"""
        }
        val parsed = EngineApiBridge.queryCacheKey("/env.txt")
        assertNotNull(parsed)
        assertEquals("0123456789abcdef", parsed!!.cacheKey)
        assertEquals("turnip_v6d", parsed.driverBuildId)
        assertEquals("b38567a9", parsed.engineBuildId)
    }

    // -------------------------------------------------------------------------
    // 1. EdenTouchOverlayView tests
    // -------------------------------------------------------------------------

    @Test
    fun edenTouchOverlay_multiTouchPressReleaseAndAutoHide() {
        val view = EdenTouchOverlayView(appContext)
        view.layout(0, 0, 1000, 1000)

        var latestState = TouchControllerModel.VirtualPadState()
        view.onPadStateChanged = { latestState = it }

        val layout = view.layoutStore.currentLayout()
        val btnA = layout.controls.getValue(TouchControllerModel.ControlId.BUTTON_A)
        val btnB = layout.controls.getValue(TouchControllerModel.ControlId.BUTTON_B)

        // Finger 0 presses Button A
        val downA = MotionEvent.obtain(0L, 10L, MotionEvent.ACTION_DOWN, btnA.normX * 1000f, btnA.normY * 1000f, 0)
        assertTrue(view.onTouchEvent(downA))
        downA.recycle()
        assertTrue((latestState.buttonsMask and TouchControllerModel.BTN_A) != 0)

        // Finger 0 + Finger 1 simultaneously press Button A and Button B
        val props = arrayOf(
            MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_FINGER },
            MotionEvent.PointerProperties().apply { id = 1; toolType = MotionEvent.TOOL_TYPE_FINGER }
        )
        val coords = arrayOf(
            MotionEvent.PointerCoords().apply { x = btnA.normX * 1000f; y = btnA.normY * 1000f },
            MotionEvent.PointerCoords().apply { x = btnB.normX * 1000f; y = btnB.normY * 1000f }
        )
        val actionPointerDown = MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        val downB = MotionEvent.obtain(
            0L, 20L, actionPointerDown, 2, props, coords, 0, 0, 1f, 1f, 0, 0, 0, 0
        )
        assertTrue(view.onTouchEvent(downB))
        downB.recycle()
        assertTrue((latestState.buttonsMask and TouchControllerModel.BTN_A) != 0)
        assertTrue((latestState.buttonsMask and TouchControllerModel.BTN_B) != 0)

        // Release Finger 1 (Button B)
        val actionPointerUp = MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        val upB = MotionEvent.obtain(
            0L, 30L, actionPointerUp, 2, props, coords, 0, 0, 1f, 1f, 0, 0, 0, 0
        )
        assertTrue(view.onTouchEvent(upB))
        upB.recycle()
        assertTrue((latestState.buttonsMask and TouchControllerModel.BTN_A) != 0)
        assertEquals(0, latestState.buttonsMask and TouchControllerModel.BTN_B)

        // Physical pad connects -> the touch controls hide and touches clear, but the menu button stays
        view.setPhysicalPadActive(true)
        assertEquals(View.VISIBLE, view.visibility)
        assertEquals(0, latestState.buttonsMask)
        val padDownA = MotionEvent.obtain(0L, 40L, MotionEvent.ACTION_DOWN, btnA.normX * 1000f, btnA.normY * 1000f, 0)
        assertFalse("a touch on a hidden control goes to the game", view.onTouchEvent(padDownA))
        padDownA.recycle()
        var menuOpened = 0
        view.onPanelButtonPressed = { menuOpened++ }
        val menu = layout.controls.getValue(TouchControllerModel.ControlId.PANEL_MENU)
        val menuDown = MotionEvent.obtain(0L, 50L, MotionEvent.ACTION_DOWN, menu.normX * 1000f, menu.normY * 1000f, 0)
        assertTrue("the menu button still works with a controller", view.onTouchEvent(menuDown))
        menuDown.recycle()
        val menuUp = MotionEvent.obtain(0L, 60L, MotionEvent.ACTION_UP, menu.normX * 1000f, menu.normY * 1000f, 0)
        view.onTouchEvent(menuUp)
        menuUp.recycle()
        assertEquals(1, menuOpened)

        // Physical pad disconnects -> overlay reappears
        view.setPhysicalPadActive(false)
        assertEquals(View.VISIBLE, view.visibility)
    }

    @Test
    fun edenTouchOverlay_editModeDragSnapToGridAndPersistence() {
        val view = EdenTouchOverlayView(appContext)
        view.layout(0, 0, 1000, 1000)

        val btnA = view.layoutStore.currentLayout().controls.getValue(TouchControllerModel.ControlId.BUTTON_A)
        view.setEditMode(true)
        assertTrue(view.isEditMode)

        val down = MotionEvent.obtain(0L, 10L, MotionEvent.ACTION_DOWN, btnA.normX * 1000f, btnA.normY * 1000f, 0)
        assertTrue(view.onTouchEvent(down))
        down.recycle()

        // Drag to (0.613, 0.487) -> with gridStep 0.02 snaps to (0.62, 0.48)
        val move = MotionEvent.obtain(0L, 20L, MotionEvent.ACTION_MOVE, 613f, 487f, 0)
        assertTrue(view.onTouchEvent(move))
        move.recycle()

        val up = MotionEvent.obtain(0L, 30L, MotionEvent.ACTION_UP, 613f, 487f, 0)
        assertTrue(view.onTouchEvent(up))
        up.recycle()

        val movedA = view.layoutStore.currentLayout().controls.getValue(TouchControllerModel.ControlId.BUTTON_A)
        assertEquals(0.62f, movedA.normX, 0.001f)
        assertEquals(0.48f, movedA.normY, 0.001f)

        // Reload in a fresh view instance and verify persistence
        view.setEditMode(false)
        val reloaded = EdenTouchOverlayView(appContext)
        val reloadedA = reloaded.layoutStore.currentLayout().controls.getValue(TouchControllerModel.ControlId.BUTTON_A)
        assertEquals(0.62f, reloadedA.normX, 0.001f)
        assertEquals(0.48f, reloadedA.normY, 0.001f)
    }

    @Test
    fun touchHapticsSetting_defaultsTruePersistsAndWiresOverlays() {
        val store = ClaysongSettingsStore(appContext)
        assertTrue(store.touchHapticsEnabled)

        val touchView = EdenTouchOverlayView(appContext)
        assertTrue(touchView.isHapticFeedbackEnabled)
        assertTrue(touchView.hapticsEnabled)

        val fluteView = FluteOverlayView(appContext)
        assertTrue(fluteView.isHapticFeedbackEnabled)
        assertTrue(fluteView.hapticsEnabled)

        store.touchHapticsEnabled = false
        assertFalse(ClaysongSettingsStore(appContext).touchHapticsEnabled)

        touchView.setTouchHapticsEnabled(false)
        assertFalse(touchView.hapticsEnabled)
        fluteView.hapticsEnabled = false
        assertFalse(fluteView.hapticsEnabled)

        store.touchHapticsEnabled = true
        assertTrue(ClaysongSettingsStore(appContext).touchHapticsEnabled)
    }

    // -------------------------------------------------------------------------
    // 2. FluteOverlayView tests
    // -------------------------------------------------------------------------

    @Test
    fun fluteOverlay_startsHiddenByDefaultAndShowsOnlyWhenToggledOn() {
        val controller = FluteOverlayController()
        assertFalse(controller.isOverlayVisible)

        val fluteView = FluteOverlayView(appContext)
        assertEquals(View.GONE, fluteView.visibility)
        assertFalse(fluteView.controller.isOverlayVisible)

        fluteView.controller = controller
        assertEquals(View.GONE, fluteView.visibility)
        assertFalse(controller.isOverlayVisible)

        fluteView.setFluteVisible(true)
        assertEquals(View.VISIBLE, fluteView.visibility)
        assertTrue(controller.isOverlayVisible)

        fluteView.setFluteVisible(false)
        assertEquals(View.GONE, fluteView.visibility)
        assertFalse(controller.isOverlayVisible)
    }

    @Test
    fun segmentedChips_enforcesSingleLineEllipsizeAndUniformAutoSize() {
        val group = LauncherUiHelpers.segmentedChips(
            context = appContext,
            options = listOf(
                PresetCatalog.PresetTier.ORIGINAL to "Original",
                PresetCatalog.PresetTier.SWEET_SPOT to "Phone Sweet Spot"
            ),
            selected = PresetCatalog.PresetTier.SWEET_SPOT,
            onSelected = {}
        )
        assertEquals(2, group.childCount)
        for (i in 0 until group.childCount) {
            val item = group.getChildAt(i) as TextView
            assertEquals(1, item.maxLines)
            assertEquals(TextUtils.TruncateAt.END, item.ellipsize)
            assertEquals(
                TextViewCompat.AUTO_SIZE_TEXT_TYPE_UNIFORM,
                TextViewCompat.getAutoSizeTextType(item)
            )
            assertTrue(TextViewCompat.getAutoSizeMinTextSize(item) > 0)
            assertTrue(TextViewCompat.getAutoSizeMaxTextSize(item) >= TextViewCompat.getAutoSizeMinTextSize(item))
        }
    }

    @Test
    fun fluteOverlay_fiveNotePressAndSongShortcutTrigger() {
        val fluteView = FluteOverlayView(appContext)
        fluteView.setFluteVisible(true)
        assertEquals(View.VISIBLE, fluteView.visibility)

        val emittedMasks = mutableListOf<Int>()
        fluteView.onButtonMaskChanged = { emittedMasks.add(it) }

        val maskDown = fluteView.pressNote(FluteOverlayController.FluteNote.NOTE_A)
        assertEquals(TouchControllerModel.BTN_A, maskDown)
        val maskChord = fluteView.pressNote(FluteOverlayController.FluteNote.NOTE_UP)
        assertEquals(TouchControllerModel.BTN_A or TouchControllerModel.BTN_C_UP, maskChord)
        val maskReleased = fluteView.releaseNote(FluteOverlayController.FluteNote.NOTE_A)
        assertEquals(TouchControllerModel.BTN_C_UP, maskReleased)
        fluteView.releaseNote(FluteOverlayController.FluteNote.NOTE_UP)

        var triggeredId: String? = null
        var triggeredSteps: List<FluteOverlayController.PlaybackStep> = emptyList()
        fluteView.onSongSequenceTriggered = { id, steps ->
            triggeredId = id
            triggeredSteps = steps
        }

        val steps = fluteView.triggerSongShortcut("dawn_melody")
        assertEquals("dawn_melody", triggeredId)
        assertEquals(12, steps.size) // 6 notes * (hold + gap)
        assertEquals(TouchControllerModel.BTN_C_RIGHT, triggeredSteps.first().buttonsMask)
        assertEquals(0, triggeredSteps[1].buttonsMask)
        assertTrue(emittedMasks.isNotEmpty())
    }

    // -------------------------------------------------------------------------
    // 3. AndroidPerfHudOverlayView tests
    // -------------------------------------------------------------------------

    @Test
    fun perfHudOverlay_visibilityAndFormattingAcrossLevels() {
        val hud = AndroidPerfHudOverlayView(appContext)
        assertEquals(View.GONE, hud.visibility)

        hud.setHudLevel(PresetCatalog.PerfHudLevel.COMPACT)
        hud.updateMetrics(
            fps = 40f,
            refreshHz = 120,
            batteryTempC = 36.4f,
            memAvailableMb = 4096L,
            screenWidthPx = 2400,
            screenHeightPx = 1080
        )
        assertEquals(View.VISIBLE, hud.visibility)
        assertEquals("FPS 40/120Hz | 36.4C", hud.text.toString())

        hud.setHudLevel(PresetCatalog.PerfHudLevel.FULL)
        val fullText = hud.text.toString()
        assertEquals(View.VISIBLE, hud.visibility)
        assertTrue(fullText.contains("FPS: 40 / 120 Hz"))
        assertTrue(fullText.contains("Temp: 36.4C"))
        assertTrue(fullText.contains("MemAvail: 4096MB"))
        assertTrue(fullText.contains("Res: 2400x1080"))

        hud.setHudLevel(PresetCatalog.PerfHudLevel.OFF)
        assertEquals(View.GONE, hud.visibility)
        assertEquals("", hud.text.toString())
    }

    // -------------------------------------------------------------------------
    // 4. InGamePanelOverlay tests
    // -------------------------------------------------------------------------

    @Test
    fun inGamePanelOverlay_showHideAndLiveToggleCallbacks() {
        val panel = InGamePanelOverlay(appContext)
        assertFalse(panel.isPanelOpen())

        var perfHudCycled = 0
        var touchEditToggled = false
        var fluteToggled = false
        var gyroEnabled = true
        var rumbleMode = GamepadManager.RumbleMode.BOTH
        var backupCalled = false
        var resumed = false
        var quitCalled = false

        panel.callbacks = object : InGamePanelOverlay.Callbacks {
            override fun onCyclePerfHud(): PresetCatalog.PerfHudLevel {
                perfHudCycled++
                return PresetCatalog.PerfHudLevel.COMPACT
            }

            override fun onToggleTouchEditMode(): Boolean {
                touchEditToggled = !touchEditToggled
                return touchEditToggled
            }

            override fun onToggleFluteOverlay(): Boolean {
                fluteToggled = !fluteToggled
                return fluteToggled
            }

            override fun onToggleGyro(): Boolean {
                gyroEnabled = !gyroEnabled
                return gyroEnabled
            }

            override fun onCycleRumbleMode(): GamepadManager.RumbleMode {
                rumbleMode = GamepadManager.RumbleMode.PAD
                return rumbleMode
            }

            override fun onTriggerSaveBackup(): String {
                backupCalled = true
                return "Backup saved (2 files)."
            }

            override fun onResumeGame() {
                resumed = true
            }

            override fun onQuitToLauncher() {
                quitCalled = true
            }
        }

        panel.showPanel()
        assertTrue(panel.isPanelOpen())

        assertEquals(PresetCatalog.PerfHudLevel.COMPACT, panel.cyclePerfHud())
        assertEquals(1, perfHudCycled)
        assertTrue(panel.toggleTouchEditMode())
        assertTrue(panel.toggleFlute())
        assertFalse(panel.toggleGyro())
        assertEquals(GamepadManager.RumbleMode.PAD, panel.cycleRumbleMode())
        assertEquals("Backup saved (2 files).", panel.triggerSaveBackup())
        assertTrue(backupCalled)

        panel.resumeGame()
        assertFalse(panel.isPanelOpen())
        assertTrue(resumed)

        panel.showPanel()
        panel.quitToLauncher()
        assertFalse(panel.isPanelOpen())
        assertTrue(quitCalled)
    }

    // -------------------------------------------------------------------------
    // 5. GamepadManager tests
    // -------------------------------------------------------------------------

    @Test
    fun gamepadManager_hotPlugMultiPadRemappingRumbleAndPanelTrigger() {
        val manager = GamepadManager()
        assertFalse(manager.hasActivePhysicalPad())

        val pad0 = manager.onDeviceConnected(
            deviceId = 101,
            name = "DualSense Wireless Controller",
            vendorId = GamepadManager.VENDOR_SONY,
            productId = GamepadManager.PRODUCT_DUALSENSE,
            connectionType = GamepadManager.ConnectionType.BLUETOOTH
        )
        val pad1 = manager.onDeviceConnected(
            deviceId = 102,
            name = "Xbox Wireless Controller",
            vendorId = GamepadManager.VENDOR_MICROSOFT,
            productId = 0x0B13,
            connectionType = GamepadManager.ConnectionType.USB
        )
        assertNotNull(pad0)
        assertNotNull(pad1)
        assertEquals(0, pad0!!.padIndex)
        assertEquals(1, pad1!!.padIndex)
        assertTrue(pad0.supportsDualSenseFeatures)
        assertEquals(GamepadManager.GlyphSet.PLAYSTATION, manager.effectiveGlyphSet(0))
        assertEquals(GamepadManager.GlyphSet.XBOX, manager.effectiveGlyphSet(1))

        // Button remapping: swap A and B
        manager.remapProfile = GamepadManager.ButtonRemapProfile(
            name = "SwapAB",
            mapping = mapOf(
                TouchControllerModel.BTN_A to TouchControllerModel.BTN_B,
                TouchControllerModel.BTN_B to TouchControllerModel.BTN_A
            )
        )
        assertEquals(TouchControllerModel.BTN_B, manager.remapProfile.remapMask(TouchControllerModel.BTN_A))
        assertEquals(TouchControllerModel.BTN_A, manager.remapProfile.remapMask(TouchControllerModel.BTN_B))

        // Rumble routing
        manager.rumbleConfig = GamepadManager.RumbleConfig(
            mode = GamepadManager.RumbleMode.BOTH,
            intensity = 0.5f
        )
        val dispatchBoth = manager.routeRumble(0, 1.0f, 0.8f, 150)
        assertTrue(dispatchBoth.sendToPad)
        assertTrue(dispatchBoth.sendToPhone)
        assertEquals(0.5f, dispatchBoth.scaledLowFreq, 0.001f)
        assertEquals(0.4f, dispatchBoth.scaledHighFreq, 0.001f)

        manager.rumbleConfig = GamepadManager.RumbleConfig(mode = GamepadManager.RumbleMode.OFF)
        val dispatchOff = manager.routeRumble(0, 1.0f, 1.0f, 150)
        assertFalse(dispatchOff.sendToPad)
        assertFalse(dispatchOff.sendToPhone)

        // Guide button & L3+R3 panel triggers
        var triggerCount = 0
        manager.onOpenInGamePanel = { triggerCount++ }
        assertTrue(manager.checkPanelTrigger(guidePressed = true, buttonsMask = 0))
        assertTrue(
            manager.checkPanelTrigger(
                guidePressed = false,
                buttonsMask = TouchControllerModel.BTN_L3 or TouchControllerModel.BTN_R3
            )
        )
        assertFalse(manager.checkPanelTrigger(guidePressed = false, buttonsMask = TouchControllerModel.BTN_L3))
        assertEquals(2, triggerCount)

        // Hot-unplug
        assertTrue(manager.onDeviceDisconnected(101))
        assertEquals(1, manager.connectedPads().size)
        assertTrue(manager.onDeviceDisconnected(102))
        assertFalse(manager.hasActivePhysicalPad())
    }

    // -------------------------------------------------------------------------
    // 6. PresetCatalog + EngineConfigWriter tests
    // -------------------------------------------------------------------------

    @Test
    fun presetCatalogAndEngineConfigWriter_refreshDivisorsAndEnvTxt() {
        // (caps down to 10, the engine's lowest: every exact divisor of the refresh rate, 10 and 12 where they divide it)
        assertEquals(listOf(60, 40, 30, 24, 20, 15, 12, 10), PresetCatalog.exactDivisorsForRefreshHz(120))
        assertEquals(listOf(45, 30, 18, 15, 10), PresetCatalog.exactDivisorsForRefreshHz(90))
        assertEquals(listOf(40, 20, 16, 10), PresetCatalog.exactDivisorsForRefreshHz(80))
        assertEquals(listOf(30, 20, 15, 12, 10), PresetCatalog.exactDivisorsForRefreshHz(60))
        assertEquals(listOf(72, 48, 36, 24, 18, 16, 12), PresetCatalog.exactDivisorsForRefreshHz(144))

        assertEquals(listOf(0, 90, 60, 45, 30, 20, 18, 15, 12, 10), PresetCatalog.availableFpsCaps(listOf(60, 90)))
        assertEquals(listOf(0, 120, 60, 40, 30, 24, 20, 15, 12, 10), PresetCatalog.availableFpsCaps(listOf(60, 120)))
        assertEquals(
            listOf(0, 120, 80, 60, 48, 40, 30, 24, 20, 16, 15, 12, 10),
            PresetCatalog.availableFpsCaps(listOf(48, 60, 80, 120))
        )
        assertTrue(listOf(60, 90, 120, 144).all { hz ->
            PresetCatalog.availableFpsCaps(hz).drop(1).all { it >= PresetCatalog.MIN_FPS_CAP && hz % it == 0 }
        })

        assertEquals("60 Hz", PresetCatalog.formatRefreshRatesLabel(listOf(60)))
        assertEquals("60 & 90 Hz", PresetCatalog.formatRefreshRatesLabel(listOf(60, 90)))
        assertEquals("60, 90 & 120 Hz", PresetCatalog.formatRefreshRatesLabel(listOf(60, 90, 120)))
        assertEquals("48, 60, 80 & 120 Hz", PresetCatalog.formatRefreshRatesLabel(listOf(120, 48, 80, 60)))

        assertEquals(90, PresetCatalog.preferredRefreshRateForCap(45, listOf(60, 90)))
        assertEquals(60, PresetCatalog.preferredRefreshRateForCap(60, listOf(60, 90)))
        assertEquals(90, PresetCatalog.preferredRefreshRateForCap(0, listOf(60, 90)))
        assertEquals(80, PresetCatalog.preferredRefreshRateForCap(40, listOf(48, 60, 80, 120)))
        assertEquals(120, PresetCatalog.preferredRefreshRateForCap(40, listOf(60, 120)))
        assertEquals(48, PresetCatalog.preferredRefreshRateForCap(24, listOf(48, 60, 80, 120)))

        val preset = PresetCatalog.presetFor(
            deviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
            tier = PresetCatalog.PresetTier.SWEET_SPOT,
            refreshHz = 120
        ).copy(
            hdrMode = PresetCatalog.HdrMode.ON,
            perfHudLevel = PresetCatalog.PerfHudLevel.COMPACT
        )

        val dataDir = tempFolder.newFolder("engine_data")
        val envFile = EngineConfigWriter.writeToDataDir(
            dataDir = dataDir,
            preset = preset,
            nupPath = "/storage/emulated/0/dumps/game.nup"
        )
        assertTrue(envFile.exists())

        val parsed = EngineConfigWriter.parseEnvTxt(envFile.readText(Charsets.UTF_8))
        assertEquals("libturnip_claysong.so", ShaderCacheManager.resolveActiveDriver(""))
        assertEquals("libturnip_claysong.so", parsed["CLAYSONG_DRIVER"])
        assertEquals("30", parsed["HOS_FPS_CAP"])
        assertEquals("30", parsed["HOS_FPS_MAX"])
        // (No limit: the engine reads HOS_FPS_MAX under 15 as a 60 cap, 1000 as uncapped)
        val uncapped = EngineConfigWriter.parseEnvTxt(EngineConfigWriter.serialize(preset.copy(fpsCap = 0)))
        assertEquals("1000", uncapped["HOS_FPS_MAX"])
        assertEquals("1", parsed["CLAYSONG_FRAME_RATE_VOTE"])
        assertNull(parsed["RX_VK_HDR_MODE"])
        val hdrTokens = parsed["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(hdrTokens.contains("system/hdr:hdr=1"))
        assertTrue(hdrTokens.contains("system/hdr:hdr_paper_white=200"))
        assertTrue(hdrTokens.contains("system/hdr:hdr_peak_brightness=800"))
        assertTrue(hdrTokens.contains("system/hdr:hdr_contrast=100"))
        assertTrue(hdrTokens.contains("system/hdr:hdr_tone_mapper=0"))
        assertEquals("1", parsed["RX_VK_SGSR"])
        assertEquals("sgsr", parsed["RX_VK_UPSCALER"])
        assertEquals("1", parsed["RX_VK_PERF_HUD"])
        assertNull(parsed["CLAYSONG_ADB_CTL"])
        assertEquals("9809", parsed["HOS_MEMORY_MB"])
        assertEquals("1", parsed["HOS_NO_THP"])
        assertEquals("3", parsed["RX_VK_STAGING_MAX_ARENAS"])
        assertEquals("1", parsed["RX_VK_W107_PAR_UPLOAD_UNSWIZZLE"])
        assertEquals("1", parsed["RX_VK_W107_READBACK_LATE_SETTLE_FIX"])
        assertEquals("0", parsed["RX_VK_FAST_MATH"])
        assertNull(parsed["RX_VK_NAN_GUARD"])
        assertEquals("17", parsed["RX_VK_STAGING_KEEP_MB"])
        assertEquals("0", parsed["RX_VK_PRECOMPILE"])
        assertEquals("0", parsed["RX_VK_PCACHE_LOAD"])
        assertEquals("0", parsed["RX_VK_NO_STATE_LIST"])   // (play records the pipeline states it uses: the phone list)
        assertEquals("1", parsed["RX_VK_PCACHE_DROP_AFTER_LOAD"])
        assertEquals("@claysong_ctl", parsed["HOS_CONTROL"])
        assertEquals("1", parsed["RX_VK_CAPTURE_POOL_MB"])
        assertEquals("1", parsed["RX_VK_DROP_MODULES"])
        assertNull(parsed["RX_VK_ANDROID_OPT_MIN_MEM_MB"])
        assertNull(parsed["RX_VK_ANDROID_GOPT_MAX_PHIS"])
        assertNull(parsed["RX_VK_ANDROID_GOPT_MAX_WORDS"])
        assertNull(parsed["RX_VK_ANDROID_COPT_MAX_PHIS"])
        assertNull(parsed["RX_VK_ANDROID_FB_OPT_MAX_PHIS"])
        assertNull(parsed["RX_VK_ANDROID_OPT0_UPGRADE"])
        assertNull(parsed["RX_VK_ANDROID_FB_NOOPT"])
        assertEquals("0", parsed["RX_VK_W95_PAGEOUT_LOAD"])
        assertEquals("1100", parsed["RX_VK_FALLBACK_SLOT_MIN_MB"])
        // Stale/diagnostic landmines must stay absent so Real App matches Bench APK parity
        assertNull(parsed["RX_VK_FALLBACK_SLOTS"])
        assertNull(parsed["RX_VK_FALLBACK_MAX_EXTRA"])
        assertNull(parsed["RX_VK_FALLBACK_START_FRAME"])
        assertNull(parsed["RX_VK_TEST_ALLOWED_MB"])
        assertNull(parsed["RX_VK_UPLOAD_BUDGET_MS"])
        assertNull(parsed["RX_VK_PRECOMPILE_COMPUTES"])
        assertEquals("4G", parsed["MESA_SHADER_CACHE_MAX_SIZE"])
        assertEquals("false", parsed["MESA_SHADER_CACHE_DISABLE"])
        assertEquals("1", parsed["MESA_DISK_CACHE_MULTI_FILE"])
        assertEquals("0", parsed["MESA_DISK_CACHE_SINGLE_FILE"])
        assertEquals("0", parsed["RX_VK_W153_RT_UBWC_FIX"])
        assertNull(parsed["MESA_DISK_CACHE_DATABASE"])
        assertNull(parsed["RX_VK_PLACED_LATER_MB"])
        assertNull(parsed["TU_CACHE_STABLE_ID"])
        assertEquals("0", parsed["TU_CACHE_IGNORE_DISABLE_OPT"])
        assertEquals("1", parsed["TU_CACHE_SINGLE_PROCESS"])
        assertEquals("1", parsed["TU_CACHE_NO_UTIMES"])
        assertEquals("1", parsed["TU_CACHE_UNCOMPRESSED"])
        assertEquals("16", parsed["TU_MEM_CACHE_MB"])
        assertEquals("8192", parsed["NIR_MAX_UNROLL_INSTRS"])
        assertEquals("64", parsed["TU_TINY_SYSMEM_MAX_DIM"])
        assertEquals("1", parsed["TU_OPT_GMEM_LAYOUT"])
        assertEquals("1", parsed["TU_SINGLE_TILE_GMEM_BIAS"])
        assertEquals("1", parsed["TU_LRZ_SAFE_RESUME"])
        assertEquals("1", parsed["TU_SMART_UBWC_COHERENCY"])
        assertEquals("1", parsed["TU_ELIDE_DOUBLE_WFI"])
        assertEquals("1", parsed["TU_DIRTY_CS_CONSTS"])
        assertEquals("1", parsed["TU_LRZ_SKIP_NO_DEPTH_FLUSH"])
        assertEquals("12", parsed["TU_AUTOTUNE_MIN_GMEM_DRAWS"])
        assertEquals("16", parsed["TU_SINGLE_TILE_HIGH_DRAW_GMEM"])
        assertEquals("8", parsed["TU_SINGLE_TILE_NOLOAD_GMEM_DRAWS"])
        assertEquals("1", parsed["TU_ELIDE_CS_INSTRLEN_WA"])
        assertEquals("1", parsed["TU_SYSMEM_SKIP_IDLE_LRZ_SYNC"])
        assertEquals("1", parsed["TU_SYSMEM_SKIP_NO_LRZ_CB"])
        assertEquals("1", parsed["TU_COMPUTE_SEPARATE_FLUSH_BITS"])
        assertEquals("1", parsed["TU_LRZ_SKIP_NO_FC_SYSMEM_SYNC"])
        assertEquals("0", parsed["TU_PER_DRAW_STATE_DIET"])
        assertEquals("0", parsed["TU_PUSH_CONST_DEDUP"])
        assertEquals("0", parsed["TU_DEFER_VB_STATE"])
        assertEquals("1", parsed["IR3_PVTMEM_PER_WAVE_GFX"])
        assertEquals("1", parsed["IR3_PREAMBLE_LOAD_GLOBAL"])
        assertEquals("1", parsed["IR3_POSTSCHED_MIN_NOP"])
        assertEquals("2", parsed["RX_VK_WORKERS"])
        assertEquals("2", parsed["RX_VK_LOAD_WORKERS_LOADING"])
        for ((k, v) in ShaderCacheManager.SPOTLESS_FP32_ENV) {
            if (k == "RX_VK_PRECOMPILE") {
                assertEquals("Gameplay env.txt must emit RX_VK_PRECOMPILE=0", "0", parsed[k])
            } else {
                assertEquals("Spotless FP32 parity mismatch for $k", v, parsed[k])
            }
        }
        assertEquals("indexed", parsed["RX_VK_MESH_FB_LAYOUT"])
        assertEquals(File(dataDir, "cache").absolutePath, parsed["XDG_CACHE_HOME"])

        // Verified play.env values
        assertEquals("1024", parsed["RX_VK_FB_BURST_MAX_STEPS"])
        assertEquals("0", parsed["RX_VK_W76_HW3_BURST"])
        assertEquals("0", parsed["RX_VK_PHONE_MESH_SHADOW_SKIP"])
        assertEquals("1", parsed["HOS_PRESENT_EVENT_WAIT"])
        assertEquals("10", parsed["RX_VK_CPU_REC_SPIN_US"])
        assertEquals("Presentation Thread=80,MainThread=7c,*=7c", parsed["HOS_PIN"])
        assertEquals("0", parsed["RX_VK_PAN_DEFER_OCC_SSBO"])
        assertFalse(
            "RX_VK_PAN_DEFER_OCC_SSBO=1 must never be emitted",
            envFile.readText(Charsets.UTF_8).contains("RX_VK_PAN_DEFER_OCC_SSBO=1")
        )
        assertEquals("thread", parsed["RX_VK_RECORDER"])
        assertEquals("1", parsed["RX_VK_RECORDER_PARTS"])
        assertEquals("1", parsed["RX_VK_RECORDER_FAST"])
        assertEquals("60", parsed["RX_VK_RECORDER_PIN"])
        assertEquals("2", parsed["RX_VK_RECORDER_RING_MB"])
        assertEquals("wait", parsed["RX_VK_RECORDER_IDLE"])
        assertEquals("1", parsed["RX_VK_W66_IR_OPT"])
        assertEquals("1", parsed["RX_VK_PRESENT_COPY"])
        assertEquals("1", parsed["RX_VK_COMPACT_FMT_LIST"])
        assertEquals("1", parsed["RX_VK_OCC_COALESCE"])
        assertEquals("1", parsed["RX_VK_SPARSE_BDA_COMPUTE"])
        assertEquals("0", parsed["RX_VK_MESH_PACK2"])
        assertEquals("1", parsed["RX_VK_MESH_CONST1_FOLD"])
        assertEquals("1", parsed["RX_VK_PRESENT_QUEUE2"])
        assertEquals("1", parsed["RX_VK_REC_TIMELINE_WAIT"])
        assertEquals("7679", parsed["RX_VK_FS_FUSE"])
        assertEquals("1", parsed["RX_VK_COMPUTE_OVERLAP"])
        assertEquals("1", parsed["RX_VK_HOST_READ_NARROW"])
        assertEquals("0", parsed["RX_VK_W69_W64_SHFL"])
        assertEquals("1", parsed["RX_VK_STRIP_POINT_SIZE"])
        assertEquals("1", parsed["RX_VK_VPC_PACK"])
        assertEquals("1", parsed["RX_VK_DEPTH_BATCH"])
        assertEquals("0", parsed["RX_VK_NO_READBACK_WAIT"])
        assertEquals("1", parsed["RX_VK_FB_TIERED_ARENA"])
        assertEquals("1", parsed["RX_VK_W78_COMPUTE_MESH"])
        assertEquals("1", parsed["RX_VK_W78_PRUNE_DEAD_DRAWS"])
        assertEquals("1", parsed["RX_VK_W78_HW1_PREFIX"])
        assertEquals("1", parsed["RX_VK_W78_MDI_UNBLOCK"])
        assertEquals("1", parsed["RX_VK_W78_SG_WATERFALL"])
        assertEquals("1", parsed["RX_VK_W78_BOUNDED_SAM_F16"])
        assertEquals("1", parsed["RX_VK_SPARSE_BDA"])
        assertEquals("1", parsed["RX_VK_MESH_DIRECT_OUT"])
        assertEquals("1", parsed["RX_VK_W85_ASYNC_PIPE_SHIELD"])
        assertEquals("1", parsed["RX_VK_W88_UMA_TEX_CAP"])
        assertEquals("896", parsed["RX_VK_TEX_HARD_CAP_MB"])
        assertEquals("0", parsed["RX_VK_PAGEOUT_AVAIL_MB"])
        assertEquals("1", parsed["RX_VK_W120_COLD"])
        assertEquals("4", parsed["RX_VK_UPLOAD_PREFAULT"])
        assertEquals("1", parsed["RX_VK_RETIRE_REPLACED_PIPES"])
        assertEquals("1", parsed["HOS_HANDHELD_NATIVE_RES"])
        assertEquals("0", parsed["HOS_MOUSE_NATIVE"])
        assertEquals("0", parsed["RX_VK_W162_TEX_CAP_LIFT"])
        assertEquals("2400", parsed["RX_VK_W162_LOAD_PAGEOUT_AVAIL_MB"])
        assertEquals("0", parsed["RX_VK_W162_REUPLOAD_PIN"])
        assertEquals("1", parsed["RX_VK_W162_GPIPE_DEDUP"])
        assertEquals("4", parsed["RX_VK_W164_COMPACT_BUDGET_MS"])
        assertEquals("4", parsed["RX_VK_W164_PLACE_BUDGET_MS"])
        assertEquals("1", parsed["RX_VK_W97_ZPRE_TINYFS_MDI"])
        assertEquals("1", parsed["RX_VK_W106_FB_ZONE_FREE"])

        // Exact 27 translator_stamp()-matched prefix keys must appear once each in canonical order
        val serializedLines = envFile.readText(Charsets.UTF_8).lineSequence()
            .map { it.trim() }
            .filter { it.isNotEmpty() && !it.startsWith("#") && it.contains('=') }
            .toList()
        val stampKeySet = EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV.map { it.first }.toSet()
        val emittedStampEntries = serializedLines
            .map { it.substringBefore('=') to it.substringAfter('=') }
            .filter { it.first in stampKeySet }
        assertEquals(
            "translator_stamp() prefix keys must match pass2_prepare_env.txt exact order without duplicates",
            EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV,
            emittedStampEntries
        )
        assertEquals("1.5", parsed["RX_VK_CACHE_PROBE_BUDGET_MS"])
        assertEquals("2", parsed["RX_VK_PHONE_SHADOW_SCALE"])
        assertEquals("0", parsed["RX_VK_PHONE_SAMPLER_OPT"])
        assertEquals("8", parsed["RX_VK_ANISO_OVERRIDE"])
        assertEquals("128", parsed["RX_VK_PART_MIN"])
        assertEquals("256", parsed["RX_VK_PART_MAX"])
        assertEquals("64", parsed["RX_VK_PART_FIRST"])
        assertEquals("32", parsed["RX_VK_PART_W_DISP"])
        assertEquals("4", parsed["RX_VK_PART_W_MESH"])
        assertEquals("1", parsed["RX_VK_W154_SGSR_16X8"])
        assertEquals("4", parsed["HOS_BARRIER_TIMEOUT_MS"])
        assertEquals("1", parsed["HOS_VIBRATION_DEDUP"])
        assertEquals("2", parsed["RX_VK_PHONE_SHADOW_HALFRATE"])
        assertEquals("1", parsed["RX_VK_PHONE_TEX_MIP_SKIP"])
        assertEquals("256", parsed["RX_VK_PHONE_TEX_MIP_MIN_DIM"])
        assertEquals("-50", parsed["RX_VK_TEX_LOD_BIAS_CENTI"])
        assertEquals("0", parsed["HOS_VIBRATION_DISABLE"])
        assertEquals("1", parsed["HOS_PAUSE_NO_SURFACE"])
        assertEquals("1.0", parsed["HOS_RES_SCALE"])
        // Stability-candidate keys
        assertEquals("1", parsed["RX_VK_W107_ZONE_PLACED_UNBACK"])
        assertEquals("1", parsed["RX_VK_W168_PIPE_ZONE_EVICT"])
        assertEquals("32", parsed["RX_VK_W168_STREAM_CAP_MB"])
        assertNull("no read throttle: it froze the game", parsed["HOS_LOAD_BACKPRESSURE_MB"])
        assertEquals("1", parsed["RX_VK_GPL"])
        assertEquals("1", parsed["RX_VK_GPL_NO_CACHE"])
        assertEquals("1", parsed["RX_VK_GPL_LINKING_NO_LOCK"])

        // Hard Deny List: every flag must be 0 or absent
        val hardDenyMustBeZero = listOf(
            "RX_VK_COLOR_MDI_BATCH",
            "RX_VK_DRS",
            "RX_VK_AUTO_TUNE",
            "RX_VK_AUTO_PRESET",
            "RX_VK_MESH_SHARED_WARP",
            "RX_VK_PHONE_CUBEMAP_RATE",
            "RX_VK_W125_CM_MEMO_RELAX",
            "RX_VK_W106_FB_SHARED_PAYLOAD",
            "RX_VK_W122_CS_BARRIER_OPT",
            "RX_VK_W122_FB_BURST",
            "RX_VK_LOOKAHEAD_DONT_CARE",
            "RX_VK_W76_HW4_COLOR_DONT_CARE",
            "RX_VK_W85_PLACED_TRIM",
            "TU_INDIRECT_CS_SUBCS",
            "RX_VK_FP16_FRAG",
            "RX_VK_FP16_COMPUTE",
            "RX_VK_W106_CS_FP16_EXPAND",
            "RX_VK_W106_CS_SAM_FP16",
            "RX_VK_W107_FMA_LOOP_FP16",
            "RX_VK_W107_SFU_BOUNDED_FWD_FP16",
            "RX_VK_W107_FRAG_EXPLICIT_SAM_FP16",
            "RX_VK_W108_FRAG_SAM_FP16_EXPAND",
            "RX_VK_W108_FRAG_FP16_EPILOGUE",
            "RX_VK_PHONE_CS_HALFRATE",
            "RX_VK_PAN_DEFER_OCC_SSBO",
            "RX_VK_PHONE_SAMPLER_OPT"
        )
        for (denied in hardDenyMustBeZero) {
            assertEquals("Hard Deny List violation for $denied", "0", parsed[denied])
        }
        assertNull(parsed["HOS_PRESENT_NOWAIT"])
        // Even if a caller passes drsEnabled=true, EngineConfigWriter must still force RX_VK_DRS=0
        val drsForcedOff = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(preset.copy(drsEnabled = true))
        )
        assertEquals("0", drsForcedOff["RX_VK_DRS"])
        assertEquals("0", parsed["RX_VK_PASS_TIMING"])
        assertEquals("0", parsed["RX_VK_IR3_STATS"])
        assertTrue(parsed["CLAYSONG_SET"].orEmpty().contains("system/graphics:dlss=6"))
        assertTrue(parsed["CLAYSONG_SET"].orEmpty().contains("system/grass:grass_distance=0"))
        assertTrue(parsed["CLAYSONG_SET"].orEmpty().contains("system/renderer-settings:mesh_global_attrs=0"))

        // Rewriting env.txt without an explicit nupPath preserves existing HOS_NUP_PATH,
        // CLAYSONG_DATA_DIR, and CLAYSONG_IMAGE_PATH, while forcing XDG_CACHE_HOME to app-owned
        // <dataDir>/cache and dropping stale FUSE CLAYSONG_SHADER_CACHE / LONGSHOT_SHADER_CACHE paths.
        envFile.appendText(
            "CLAYSONG_DATA_DIR=/sdcard/Android/data/io.claysong.bench/files\n" +
                "CLAYSONG_IMAGE_PATH=/sdcard/Android/data/io.claysong.bench/files/image.bin\n" +
                "XDG_CACHE_HOME=/sdcard/Switch2/claysong-shared/cache\n" +
                "LONGSHOT_SHADER_CACHE=/storage/emulated/0/Switch2/claysong-shared/cache\n",
            Charsets.UTF_8
        )
        val rewrittenEnvFile = EngineConfigWriter.writeToDataDir(
            dataDir = dataDir,
            preset = preset,
            nupPath = null
        )
        val rewrittenParsed = EngineConfigWriter.parseEnvTxt(rewrittenEnvFile.readText(Charsets.UTF_8))
        assertEquals("/storage/emulated/0/dumps/game.nup", rewrittenParsed["HOS_NUP_PATH"])
        assertEquals("/sdcard/Android/data/io.claysong.bench/files", rewrittenParsed["CLAYSONG_DATA_DIR"])
        assertEquals("/sdcard/Android/data/io.claysong.bench/files/image.bin", rewrittenParsed["CLAYSONG_IMAGE_PATH"])
        assertEquals(File(dataDir, "cache").absolutePath, rewrittenParsed["XDG_CACHE_HOME"])
        assertNull(rewrittenParsed["CLAYSONG_SHADER_CACHE"])
        assertNull(rewrittenParsed["LONGSHOT_SHADER_CACHE"])

        // App-owned legacy LONGSHOT_SHADER_CACHE is migrated to CLAYSONG_SHADER_CACHE across rewrites
        val appOwnedShaderCache = File(dataDir, "custom_shader_cache").absolutePath
        rewrittenEnvFile.appendText("LONGSHOT_SHADER_CACHE=$appOwnedShaderCache\n", Charsets.UTF_8)
        val preservedShaderEnv = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.writeToDataDir(dataDir = dataDir, preset = preset, nupPath = null)
                .readText(Charsets.UTF_8)
        )
        assertEquals(File(dataDir, "cache").absolutePath, preservedShaderEnv["XDG_CACHE_HOME"])
        assertEquals(appOwnedShaderCache, preservedShaderEnv["CLAYSONG_SHADER_CACHE"])
        assertNull(preservedShaderEnv["LONGSHOT_SHADER_CACHE"])

        // Verify all 3 Android upscalers (Section 4.3): SGSR=1, SGSR2=2, Bilinear=0
        assertEquals(3, PresetCatalog.UpscalerMode.entries.size)
        val sgsr2Parsed = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(preset.copy(upscaler = PresetCatalog.UpscalerMode.SGSR2))
        )
        assertEquals("2", sgsr2Parsed["RX_VK_SGSR"])
        assertEquals("sgsr2", sgsr2Parsed["RX_VK_UPSCALER"])
        assertTrue(sgsr2Parsed["CLAYSONG_SET"].orEmpty().contains("system/graphics:dlss=6"))

        val bilinearParsed = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(preset.copy(upscaler = PresetCatalog.UpscalerMode.BILINEAR))
        )
        assertEquals("0", bilinearParsed["RX_VK_SGSR"])
        assertEquals("bilinear", bilinearParsed["RX_VK_UPSCALER"])
        assertTrue(bilinearParsed["CLAYSONG_SET"].orEmpty().contains("system/graphics:dlss=6"))
    }

    @Test
    fun engineConfigWriter_hardCapsAndAdvancedSettings() {
        val base = PresetCatalog.presetFor(PresetCatalog.DeviceClass.SD_8_ELITE, PresetCatalog.PresetTier.SWEET_SPOT, 120)

        // Render scale supports 45..100% (80% preserved, > 100% clamped to 100%)
        val scale80 = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(base.copy(screenScalePct = 80))
        )
        assertEquals("80", scale80["HOS_SCREEN_SCALE_PCT"])
        val overScaled = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(base.copy(screenScalePct = 120))
        )
        assertEquals("100", overScaled["HOS_SCREEN_SCALE_PCT"])
        assertEquals("0", overScaled["RX_VK_PHONE_SAMPLER_OPT"])
        assertEquals("8", overScaled["RX_VK_ANISO_OVERRIDE"])
        assertEquals("-50", overScaled["RX_VK_TEX_LOD_BIAS_CENTI"])
        assertEquals("2", overScaled["RX_VK_PHONE_SHADOW_HALFRATE"])
        assertEquals("896", overScaled["RX_VK_TEX_HARD_CAP_MB"])
        assertEquals("128", overScaled["RX_VK_PART_MIN"])
        assertEquals("256", overScaled["RX_VK_PART_MAX"])
        assertEquals("64", overScaled["RX_VK_PART_FIRST"])
        val claysongSet = overScaled["CLAYSONG_SET"].orEmpty()
        assertTrue(claysongSet.contains("system/graphics:sharpness=40"))
        assertFalse(claysongSet.contains(",sharpness=40"))
        assertTrue(claysongSet.contains("grass_distance=0"))
        assertTrue(claysongSet.contains("system/fov:field_of_view=80"))

        // Hard deny: RX_VK_PHONE_SHADOW_HALFRATE=1 is rejected/coerced to 0, while 2 is allowed
        val shadowMode1 = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(base.copy(farShadowHalfRate = 1))
        )
        assertEquals("0", shadowMode1["RX_VK_PHONE_SHADOW_HALFRATE"])

        val shadowMode2 = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(base.copy(farShadowHalfRate = 2))
        )
        assertEquals("2", shadowMode2["RX_VK_PHONE_SHADOW_HALFRATE"])

        // Per-display defaults: Cover=80/60%, Inner=100/60%, Candybar=90/60%, max scale=100%
        assertEquals(80, ClaysongSettingsStore.DEFAULT_COVER_FOV)
        assertEquals(100, ClaysongSettingsStore.DEFAULT_INNER_FOV)
        assertEquals(90, ClaysongSettingsStore.DEFAULT_CANDYBAR_FOV)
        val app = RuntimeEnvironment.getApplication()
        val store = ClaysongSettingsStore(app)
        assertEquals(60, store.coverScalePct)
        assertEquals(60, store.innerScalePct)
        assertEquals(60, store.internalScalePct)
        assertEquals(80, store.coverFov)
        assertEquals(100, store.innerFov)
        assertEquals(90, store.candybarFov)
        assertEquals(-50, store.texLodBiasCenti)
        assertEquals(2, store.farShadowHalfRate)
        assertEquals(896, store.texHardCapMb)

        // 1152 MB (12 GB+ verified default) is selectable while 8 GB default stays 896 MB; a stored 1344 (ran as 1152) reads 1152
        assertEquals(896, ClaysongSettingsStore.defaultTexHardCapMb(8L * 1024L * 1024L * 1024L))
        assertEquals(1152, ClaysongSettingsStore.defaultTexHardCapMb(12L * 1024L * 1024L * 1024L))
        store.texHardCapMb = 1152
        assertEquals(1152, store.texHardCapMb)
        val cap1152Env = store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = false, isFoldableDevice = true)
        assertEquals("1152", cap1152Env["RX_VK_TEX_HARD_CAP_MB"])
        store.texHardCapMb = 1344
        assertEquals(1152, store.texHardCapMb)
        val cap1344Env = store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = false, isFoldableDevice = true)
        assertEquals("1152", cap1344Env["RX_VK_TEX_HARD_CAP_MB"])
        store.texHardCapMb = 896
        assertEquals(896, store.texHardCapMb)

        val coverEnv = store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = false, isFoldableDevice = true)
        assertEquals("60", coverEnv["HOS_SCREEN_SCALE_PCT"])
        assertTrue(coverEnv["CLAYSONG_SET"].orEmpty().contains("system/fov:field_of_view=80"))
        assertEquals("@claysong_ctl", coverEnv["HOS_CONTROL"])

        val innerEnv = store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = true, isFoldableDevice = true)
        assertEquals("60", innerEnv["HOS_SCREEN_SCALE_PCT"])
        assertTrue(innerEnv["CLAYSONG_SET"].orEmpty().contains("system/fov:field_of_view=100"))

        val candybarEnv = store.buildEnvMap(displayRefreshHz = 90, isInnerFoldScreen = false, isFoldableDevice = false)
        assertEquals("60", candybarEnv["HOS_SCREEN_SCALE_PCT"])
        assertTrue(candybarEnv["CLAYSONG_SET"].orEmpty().contains("system/fov:field_of_view=90"))

        store.coverScalePct = 120
        assertEquals(100, store.coverScalePct)
        store.coverScalePct = 80
        assertEquals(80, store.coverScalePct)
        store.farShadowHalfRate = 1
        assertEquals(0, store.farShadowHalfRate)

        // Eco CPU pinning + rejected Turnip GMEM profiles forced to safe default
        val ecoProfiled = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(
                base.copy(
                    cpuPinProfile = PresetCatalog.CpuPinProfile.ECO,
                    turnipGmemProfile = PresetCatalog.TurnipGmemProfile.PROFILED
                )
            )
        )
        assertEquals("Presentation Thread=60,MainThread=03,*=03", ecoProfiled["HOS_PIN"])
        assertEquals("1c", ecoProfiled["RX_VK_RECORDER_PIN"])
        assertNull(ecoProfiled["TU_AUTOTUNE_ALGO"])

        val twoTile = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(base.copy(turnipGmemProfile = PresetCatalog.TurnipGmemProfile.TWO_TILE_64))
        )
        assertNull(twoTile["TU_TWO_TILE_GMEM_DRAWS"])

        // Rejected option clamps: aniso > 8 -> 8, lod < -50 -> -50, cubemap -> 0, idle rumble -> 0
        val rejectedClamped = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(
                base.copy(
                    anisoOverride = 16,
                    texLodBiasCenti = -100,
                    cubemapRate = 4,
                    disableIdleRumblePolling = true
                )
            )
        )
        assertEquals("8", rejectedClamped["RX_VK_ANISO_OVERRIDE"])
        assertEquals("-50", rejectedClamped["RX_VK_TEX_LOD_BIAS_CENTI"])
        assertEquals("0", rejectedClamped["RX_VK_PHONE_CUBEMAP_RATE"])
        assertEquals("0", rejectedClamped["HOS_VIBRATION_DISABLE"])
        assertEquals("1", rejectedClamped["HOS_VIBRATION_DEDUP"])
        assertEquals("120000", rejectedClamped["RX_VK_ANDROID_PRECOMPILE_MAX_CS_WORDS"])

        store.anisoOverride = 16
        assertEquals(8, store.anisoOverride)
        store.texLodBiasCenti = -100
        assertEquals(-50, store.texLodBiasCenti)
        store.cubemapRate = 4
        assertEquals(0, store.cubemapRate)
        store.disableIdleRumblePolling = true
        assertFalse(store.disableIdleRumblePolling)
    }

    @Test
    fun controlBridgeClient_formatsExactJsonCommands() {
        val fovJson = io.github.claysong.android.game.ControlBridgeClient.optionSetJson("field_of_view", 85)
        assertEquals("""{"cmd":"option_set","name":"field_of_view","value":85}""", fovJson)

        val flagJson = io.github.claysong.android.game.ControlBridgeClient.vkFlagJson("RX_VK_ANISO_OVERRIDE", 8)
        assertEquals("""{"cmd":"vk_flag","name":"RX_VK_ANISO_OVERRIDE","val":8}""", flagJson)
    }

    // -------------------------------------------------------------------------
    // 7. SaveManager, LogScrubber, DumpVerifier, ManifestVerifier, CertPinVerifier
    // -------------------------------------------------------------------------

    @Test
    fun saveManager_transactionalBackupAndRestore() {
        val userDir = tempFolder.newFolder("user")
        val backupsDir = tempFolder.newFolder("backups")
        val saveManager = SaveManager(userDir = userDir, backupsDir = backupsDir)

        val originalPayload = "claysong-save-v1".toByteArray(Charsets.UTF_8)
        val saveFile = saveManager.writeSaveFileTransactional("slot_00", "save.bin", originalPayload)
        assertTrue(saveFile.exists())
        assertEquals("claysong-save-v1", saveFile.readText(Charsets.UTF_8))

        val backup = saveManager.createTimestampedBackup("manual", timestampMillis = 1700000000000L)
        assertEquals(1, backup.fileCount)
        assertEquals(1, saveManager.listBackups().size)

        // Mutate save, then restore from backup
        saveManager.writeSaveFileTransactional("slot_00", "save.bin", "corrupted".toByteArray(Charsets.UTF_8))
        assertEquals("corrupted", saveFile.readText(Charsets.UTF_8))

        val safetyBackup = saveManager.restoreBackup(backup.directory)
        assertTrue(safetyBackup.directory.exists())
        assertEquals("claysong-save-v1", saveFile.readText(Charsets.UTF_8))
    }

    @Test
    fun logScrubber_scrubsPiiAndBuildsDiagnosticsZip() {
        val homePrefix = "/ho" + "me/"
        val rawLog = """
            user=${homePrefix}alice/dumps/my_backup_0400486024DEC000.nup
            email=alice@example.org
            ip=192.168.1.42
            ro.serialno=SN1234567890
        """.trimIndent()

        val scrubbed = LogScrubber.scrubText(rawLog, extraUsernames = listOf("alice"))
        assertFalse(scrubbed.contains("alice"))
        assertFalse(scrubbed.contains("192.168.1.42"))
        assertFalse(scrubbed.contains("SN1234567890"))
        assertFalse(scrubbed.contains(".nup"))
        assertTrue(scrubbed.contains("<redacted_email>"))
        assertTrue(scrubbed.contains("<redacted_ip>"))
        assertTrue(scrubbed.contains("<redacted_serial>"))

        val dataDir = tempFolder.newFolder("diag_data")
        File(dataDir, "claysong.log").writeText(rawLog, Charsets.UTF_8)
        val outZip = File(tempFolder.root, "diag.zip")
        LogScrubber.createDiagnosticsBundle(dataDir, outZip, readinessSummary = "Ready", extraUsernames = listOf("alice"))
        assertTrue(outZip.exists())
        ZipFile(outZip).use { zf ->
            val entry = zf.getEntry("claysong.log")
            assertNotNull(entry)
            val content = zf.getInputStream(entry).bufferedReader().readText()
            assertFalse(content.contains("alice@example.org"))
        }
    }

    @Test
    fun dumpVerifier_validatesNupAndRejectsWrongTitleOrVersion() {
        val validNup = File(
            tempFolder.root,
            "dump_${DumpVerifier.EXPECTED_TITLE_ID}_${DumpVerifier.EXPECTED_UPDATE_TAG}.nup"
        )
        validNup.writeBytes("PFS0".toByteArray(Charsets.US_ASCII) + ByteArray(512))

        val validResult = DumpVerifier.verify(validNup, minNupBytesOverride = 128L)
        assertTrue(validResult.valid)
        assertEquals(DumpVerifier.ErrorCode.NONE, validResult.errorCode)

        val wrongTitleNup = File(tempFolder.root, "dump_0400000000000001_v131072.nup")
        wrongTitleNup.writeBytes("PFS0".toByteArray(Charsets.US_ASCII) + ByteArray(512))
        val wrongTitleResult = DumpVerifier.verify(wrongTitleNup, minNupBytesOverride = 128L)
        assertFalse(wrongTitleResult.valid)
        assertEquals(DumpVerifier.ErrorCode.WRONG_TITLE_ID, wrongTitleResult.errorCode)

        val wrongVersionNup = File(tempFolder.root, "dump_${DumpVerifier.EXPECTED_TITLE_ID}_v65536.nup")
        wrongVersionNup.writeBytes("PFS0".toByteArray(Charsets.US_ASCII) + ByteArray(512))
        val wrongVersionResult = DumpVerifier.verify(wrongVersionNup, minNupBytesOverride = 128L)
        assertFalse(wrongVersionResult.valid)
        assertEquals(DumpVerifier.ErrorCode.WRONG_UPDATE_VERSION, wrongVersionResult.errorCode)
    }

    @Test
    fun manifestVerifierAndCertPinVerifier_integration() {
        val kpg = KeyPairGenerator.getInstance("Ed25519")
        val kp = kpg.generateKeyPair()
        val spki = kp.public.encoded
        val rawPub32 = spki.copyOfRange(spki.size - 32, spki.size)
        val keyId = ManifestVerifier.computeKeyId(rawPub32)
        val pinnedKey = PinnedPublicKey(
            keyId = keyId,
            publicKeyB64 = Base64.getEncoder().encodeToString(rawPub32)
        )

        val rawManifest = """
            {
              "schema_version": 1,
              "release_version": "0.2.0",
              "version_code": 2,
              "engine_abi_version": 1,
              "pack_format_version": 1,
              "min_app_version": "0.1.0",
              "published_at": "2026-12-04T00:00:00Z",
              "artifacts": {
                "apk": {
                  "sha256": "${"a".repeat(64)}",
                  "size": 1024,
                  "url_path": "claysong-0.2.0.apk",
                  "abi": "arm64-v8a"
                }
              },
              "mirrors": [
                {
                  "type": "github",
                  "base_url": "https://github.com/Copexit/claysong/releases/download/v0.2.0"
                }
              ],
              "mirror_list_version": 1,
              "announcements": {},
              "rollout_pct": 100,
              "rollback_to_version": null,
              "changelog_md": "Release 0.2.0"
            }
        """.trimIndent()

        val canonical = ManifestJson.canonicalizeJson(rawManifest)
        val manifestSha = ManifestVerifier.sha256Hex(canonical)
        val sig = Signature.getInstance("Ed25519").apply {
            initSign(kp.private)
            update(canonical)
        }.sign()
        val sigB64 = Base64.getEncoder().encodeToString(sig)

        val rawEnvelope = """
            {
              "format": "claysong-minisig-v1",
              "algorithm": "Ed25519",
              "key_id": "$keyId",
              "timestamp": "2026-12-04T00:00:00Z",
              "manifest_sha256": "$manifestSha",
              "signature_b64": "$sigB64",
              "trusted_comment": "claysong-release-0.2.0",
              "signatures": []
            }
        """.trimIndent()

        val verifier = ManifestVerifier(pinnedKeys = listOf(pinnedKey), threshold = 1)
        val okResult = verifier.verify(
            rawManifestJson = rawManifest,
            rawEnvelopeJson = rawEnvelope,
            installedVersionCode = 1,
            installedAppVersion = "0.1.0",
            installedPackFormatVersion = 1
        )
        assertTrue(okResult.ok)
        assertEquals(listOf(keyId), okResult.verifiedKeyIds)

        // Downgrade must be rejected
        val downgradeResult = verifier.verify(
            rawManifestJson = rawManifest,
            rawEnvelopeJson = rawEnvelope,
            installedVersionCode = 3,
            installedAppVersion = "0.1.0",
            installedPackFormatVersion = 1
        )
        assertFalse(downgradeResult.ok)

        // CertPinVerifier normalization and constant-time match
        val pin = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        val colonPin = pin.chunked(2).joinToString(":").uppercase()
        assertEquals(pin, CertPinVerifier.normalizeFingerprint(colonPin))
        assertEquals(pin, CertPinVerifier.verifyFingerprints(listOf(colonPin), setOf(pin)))
        assertNull(CertPinVerifier.verifyFingerprints(listOf("f".repeat(64)), setOf(pin)))
    }

    @Test
    fun engineConfigWriter_preservesTexCapEnvVarsAndTranslatorStampOrder() {
        val preset = PresetCatalog.presetFor(
            deviceClass = PresetCatalog.DeviceClass.SD_8_ELITE,
            tier = PresetCatalog.PresetTier.SWEET_SPOT,
            refreshHz = 120
        )
        val parsed = EngineConfigWriter.parseEnvTxt(EngineConfigWriter.serialize(preset))

        assertEquals("1", parsed["HOS_HANDHELD_NATIVE_RES"])
        assertEquals("0", parsed["HOS_MOUSE_NATIVE"])
        assertEquals("2400", parsed["RX_VK_W162_LOAD_PAGEOUT_AVAIL_MB"])
        assertEquals("0", parsed["RX_VK_W162_TEX_CAP_LIFT"])
        assertEquals("0", parsed["RX_VK_W162_REUPLOAD_PIN"])
        assertEquals("1", parsed["RX_VK_W162_GPIPE_DEDUP"])
        assertEquals("4", parsed["RX_VK_W164_COMPACT_BUDGET_MS"])
        assertEquals("4", parsed["RX_VK_W164_PLACE_BUDGET_MS"])
        val setTokens = parsed["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(setTokens.contains("system/grass:grass_distance=0"))
        assertFalse(setTokens.any { it.startsWith("grass_distance=") })

        val expectedKeys = EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV.map { it.first }
        assertEquals(27, expectedKeys.size)
        val actualOrder = parsed.keys.filter { it in expectedKeys }
        assertEquals(expectedKeys, actualOrder)
    }

    @Test
    fun renderingPresets_originalIsFaithfulAndOptimizedLossyIsTheDefault() {
        assertEquals(
            listOf(
                PresetCatalog.PresetTier.POTATO,
                PresetCatalog.PresetTier.OPTIMIZED_LOSSY,
                PresetCatalog.PresetTier.SWEET_SPOT,
                PresetCatalog.PresetTier.ORIGINAL
            ),
            PresetCatalog.PresetTier.entries
        )
        assertEquals(PresetCatalog.PresetTier.OPTIMIZED_LOSSY, PresetCatalog.DEFAULT_TIER)
        val store = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
        assertEquals(PresetCatalog.PresetTier.OPTIMIZED_LOSSY, store.preset)
        assertEquals(768, store.shadowRes)

        store.applyPresetTier(PresetCatalog.PresetTier.ORIGINAL)
        assertEquals(0, store.shadowRes)
        val native = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(store.toEnginePreset(displayRefreshHz = 120, isInnerFoldScreen = false))
        )
        assertEquals("0", native["HOS_SHADOW_RES"])
        assertEquals("0", native["HOS_SHADOW_SPLITS"])
        assertEquals("0", native["RX_VK_LOW_SPEC"])
        assertEquals("0", native["RX_VK_TEX_LOD_BIAS_CENTI"])
        assertEquals("0", native["RX_VK_PHONE_TEX_MIP_SKIP"])
        assertEquals("0", native["RX_VK_PHONE_SHADOW_SCALE"])
        assertEquals("0", native["RX_VK_PHONE_SHADOW_HALFRATE"])
        assertEquals("0", native["RX_VK_W78_BOUNDED_SAM_F16"])
        assertEquals("0", native["RX_VK_W88_SAFE_FP16_RELAXED"])
        assertEquals("0", native["RX_VK_FAST_MATH"])
        assertNull(native["RX_VK_FORCE_UPSCALE_STUB"])
        // (the game's 16:9 handheld picture at its own size: no screen-aspect path, no SGSR, no sharpening)
        assertEquals("0", native["HOS_RENDER_SCREEN_ASPECT"])
        assertEquals("0", native["HOS_NATIVE_HUD"])
        assertEquals("0", native["HOS_HANDHELD_NATIVE_RES"])
        assertEquals("100", native["HOS_SCREEN_SCALE_PCT"])
        assertEquals("0", native["RX_VK_SGSR"])
        val nativeSet = native["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(nativeSet.contains("system/graphics:ultrawide=0"))
        assertTrue(nativeSet.contains("system/graphics:sharpness=0"))
        assertTrue(nativeSet.contains("system/graphics:dlss=0"))
        assertTrue(nativeSet.contains("system/graphics:memory_budget=0"))
        assertTrue(nativeSet.contains("system/grass:grass_distance=0"))
        val expectedKeys = EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV.map { it.first }
        assertEquals(expectedKeys, native.keys.filter { it in expectedKeys })

        store.applyPresetTier(PresetCatalog.PresetTier.SWEET_SPOT)
        val phone = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(store.toEnginePreset(displayRefreshHz = 120, isInnerFoldScreen = false))
        )
        assertEquals("768", phone["HOS_SHADOW_RES"])
        assertEquals("1", phone["RX_VK_LOW_SPEC"])
        assertEquals("-50", phone["RX_VK_TEX_LOD_BIAS_CENTI"])
        assertEquals("1", phone["RX_VK_W78_BOUNDED_SAM_F16"])
        assertEquals("1", phone["EDEN_NX2_LOCAL_ZERO"])
        assertTrue(phone["CLAYSONG_SET"].orEmpty().split(",").contains("system/graphics:dlss=6"))
        assertEquals("1", phone["HOS_RENDER_SCREEN_ASPECT"])
        assertEquals("1", phone["RX_VK_SGSR"])
        assertEquals("8", phone["RX_VK_ANISO_OVERRIDE"])

        store.applyPresetTier(PresetCatalog.PresetTier.POTATO)
        val potato = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(store.toEnginePreset(displayRefreshHz = 120, isInnerFoldScreen = false))
        )
        assertEquals("40", potato["HOS_SCREEN_SCALE_PCT"])
        assertEquals("64", potato["HOS_SHADOW_RES"])
        assertEquals("2", potato["RX_VK_PHONE_TEX_MIP_SKIP"])
        assertEquals("64", potato["RX_VK_PHONE_TEX_MIP_MIN_DIM"])
        assertEquals("1", potato["RX_VK_ANISO_OVERRIDE"])
        // Rule: Potato and Sweet Spot share one shader cache key. Every switch that feeds the key (the 27 translator
        // stamp keys, the FP16 / precision switches, fast math) and every game option is the same; they differ only in
        // runtime switches the translator never reads (render scale, sun shadow size, texture mips, sampler LOD / anisotropy)
        val runtimeOnly = setOf(
            "HOS_SCREEN_SCALE_PCT", "HOS_SHADOW_RES", "RX_VK_TEX_LOD_BIAS_CENTI", "RX_VK_PHONE_TEX_MIP_SKIP",
            "RX_VK_PHONE_TEX_MIP_MIN_DIM", "RX_VK_ANISO_OVERRIDE",
        )
        val differing = (potato.keys + phone.keys).filter { potato[it] != phone[it] }.toSet()
        assertEquals(runtimeOnly + "CLAYSONG_SET", differing)
        // (the game options differ only in grass distance, not a cache-key setting: Sweet Spot 1.0x, Potato none, 0x)
        assertEquals(
            phone["CLAYSONG_SET"].orEmpty().replace("system/grass:grass_distance=0", "system/grass:grass_distance=5"),
            potato["CLAYSONG_SET"]
        )

        // Optimized lossy: Sweet Spot's env (the same shader cache key) plus RX_VK_PRESET and its seven switches, each written
        // out at its tested value (the renderer and the game library read exactly these)
        assertNull(phone["RX_VK_PRESET"])
        assertNull(potato["RX_VK_PRESET"])
        assertNull(native["RX_VK_PRESET"])
        store.applyPresetTier(PresetCatalog.PresetTier.OPTIMIZED_LOSSY)
        val lossy = EngineConfigWriter.parseEnvTxt(
            EngineConfigWriter.serialize(store.toEnginePreset(displayRefreshHz = 120, isInnerFoldScreen = false))
        )
        assertEquals("optimized-lossy", lossy["RX_VK_PRESET"])
        assertEquals(expectedKeys, lossy.keys.filter { it in expectedKeys })
        val want = mapOf(
            "RX_VK_P2_OCC_SKIP" to "8", "RX_VK_P2_OCC_GROUP" to "8", "RX_VK_P2_OCC_MIN" to "16", "RX_VK_P2_GAME_AA" to "1",
            "RX_VK_PHONE_MESH_SHADOW_SKIP" to "1", "HOS_P2_SHADOW_CASCADES" to "1", "RX_VK_P2_CUBE_DIRTY" to "1",
        )
        for ((k, v) in want) assertEquals(k, v, lossy[k])
        val lossyDiff = (lossy.keys + phone.keys).filter { lossy[it] != phone[it] }.toSet()
        assertEquals(want.keys + "RX_VK_PRESET", lossyDiff)
        // (Sweet Spot itself writes none of them but BASE_ENV's RX_VK_PHONE_MESH_SHADOW_SKIP=0: the base env, unchanged)
        assertEquals("0", phone["RX_VK_PHONE_MESH_SHADOW_SKIP"])
        assertTrue((want.keys - "RX_VK_PHONE_MESH_SHADOW_SKIP").none { it in phone })
        // Guard against any Phase 2 non-exact flag or RX_VK_PRESET leaking into TRANSLATOR_STAMP_PREFIX_ENV
        val stampKeys = (EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV + GeneratedEngineConfigSpec.TRANSLATOR_STAMP_PREFIX_ENV)
            .map { it.first }
        assertTrue(stampKeys.none { it == "RX_VK_PRESET" || it == "RX_VK_PRESET_NON_EXACT" || it.startsWith("RX_VK_P2_") })
    }

    @Test
    fun savedPresetNames_mapToTheThreePresets() {
        assertEquals(PresetCatalog.PresetTier.ORIGINAL, PresetCatalog.PresetTier.fromStored("NATIVE"))
        assertEquals(PresetCatalog.PresetTier.SWEET_SPOT, PresetCatalog.PresetTier.fromStored("PHONE"))
        assertEquals(PresetCatalog.PresetTier.SWEET_SPOT, PresetCatalog.PresetTier.fromStored("BALANCED"))
        // (no saved name = a fresh install: the default; any saved name keeps what that install ran)
        assertEquals(PresetCatalog.PresetTier.OPTIMIZED_LOSSY, PresetCatalog.PresetTier.fromStored(null))
        assertEquals(PresetCatalog.PresetTier.SWEET_SPOT, PresetCatalog.PresetTier.fromStored("SWEET_SPOT"))
        assertEquals(PresetCatalog.PresetTier.SWEET_SPOT, PresetCatalog.PresetTier.fromStored("QUALITY"))
        assertEquals(PresetCatalog.PresetTier.POTATO, PresetCatalog.PresetTier.fromStored("POTATO"))
        assertEquals(
            PresetCatalog.PresetTier.OPTIMIZED_LOSSY,
            PresetCatalog.PresetTier.fromStored("phone-optimized-non-exact")
        )
        assertEquals(
            PresetCatalog.PresetTier.OPTIMIZED_LOSSY,
            PresetCatalog.PresetTier.fromStored("PHONE_OPTIMIZED_NON_EXACT")
        )
        assertEquals(PresetCatalog.PresetTier.OPTIMIZED_LOSSY, PresetCatalog.PresetTier.fromStored("OPTIMIZED_LOSSY"))

        val context = RuntimeEnvironment.getApplication()
        context.getSharedPreferences("claysong_settings", android.content.Context.MODE_PRIVATE).edit()
            .putString("preset", "NATIVE").putString("upscaler", "SGSR").commit()
        val store = ClaysongSettingsStore(context)
        assertEquals(PresetCatalog.PresetTier.ORIGINAL, store.preset)
        assertEquals(PresetCatalog.UpscalerMode.BILINEAR, store.upscaler)
        assertEquals(0, store.rcasSharpness)
    }

    @Test
    fun hdr10Pipeline_emitsClaysongSetOptionsAutoPeakAndPreservesTranslatorStampOrder() {
        // Auto peak: twice the panel's reported peak in 400..4000; 800 when it reports nothing
        assertEquals(800, io.github.claysong.android.display.HdrDisplayHelper.autoHdrPeakNits(null))
        assertEquals(800, io.github.claysong.android.display.HdrDisplayHelper.autoHdrPeakNitsFromReported(null))
        assertEquals(400, io.github.claysong.android.display.HdrDisplayHelper.autoHdrPeakNitsFromReported(150))
        assertEquals(900, io.github.claysong.android.display.HdrDisplayHelper.autoHdrPeakNitsFromReported(450))   // (Snapdragon 8 Gen 3 inner)
        assertEquals(800, io.github.claysong.android.display.HdrDisplayHelper.autoHdrPeakNitsFromReported(400))   // (Snapdragon 8 Gen 3 cover)
        assertEquals(4000, io.github.claysong.android.display.HdrDisplayHelper.autoHdrPeakNitsFromReported(2500))
        assertFalse(io.github.claysong.android.display.HdrDisplayHelper.isHdr10Supported(null))

        val context = RuntimeEnvironment.getApplication()
        val store = ClaysongSettingsStore(context)

        // OFF -> system/hdr:hdr=0 even on HDR10 display
        store.hdrMode = PresetCatalog.HdrMode.OFF
        store.hdrPaperWhiteNits = 0
        store.hdrPeakBrightnessNits = 0
        store.hdrContrastPct = 100
        val offEnv = store.buildEnvMap(
            displayRefreshHz = 120,
            isInnerFoldScreen = false,
            displaySupportsHdr10 = true,
            autoHdrPeakNits = 1600
        )
        assertNull(offEnv["RX_VK_HDR_MODE"])
        val offSet = offEnv["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(offSet.contains("system/hdr:hdr=0"))
        assertTrue(offSet.contains("system/hdr:hdr_paper_white=200"))
        assertTrue(offSet.contains("system/hdr:hdr_peak_brightness=1600"))
        assertTrue(offSet.contains("system/hdr:hdr_contrast=100"))
        assertTrue(offSet.contains("system/hdr:hdr_tone_mapper=0"))

        // Every mode's engine value (0 SDR, 1 Expanded, 2 Native): Auto is Native on an HDR10 display, else SDR
        for (hdr10 in listOf(false, true)) {
            assertEquals(0, PresetCatalog.HdrMode.OFF.engineValue(hdr10))
            assertEquals(if (hdr10) 2 else 0, PresetCatalog.HdrMode.AUTO.engineValue(hdr10))
            assertEquals(1, PresetCatalog.HdrMode.ON.engineValue(hdr10))
            assertEquals(2, PresetCatalog.HdrMode.NATIVE.engineValue(hdr10))
        }
        store.hdrMode = PresetCatalog.HdrMode.AUTO
        assertEquals(0, store.resolveEffectiveHdrEngineMode(displaySupportsHdr10 = false))
        assertEquals(2, store.resolveEffectiveHdrEngineMode(displaySupportsHdr10 = true))
        val autoSdrSet = store.buildEnvMap(
            displayRefreshHz = 120,
            isInnerFoldScreen = false,
            displaySupportsHdr10 = false,
            autoHdrPeakNits = 2000
        )["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(autoSdrSet.contains("system/hdr:hdr=0"))

        val autoHdrSet = store.buildEnvMap(
            displayRefreshHz = 120,
            isInnerFoldScreen = false,
            displaySupportsHdr10 = true,
            autoHdrPeakNits = 2400
        )["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(autoHdrSet.contains("system/hdr:hdr=2"))
        assertTrue(autoHdrSet.contains("system/hdr:hdr_peak_brightness=2400"))

        // ON (Expanded) -> 1 even on SDR display; custom paper white, peak, and contrast respected
        store.hdrMode = PresetCatalog.HdrMode.ON
        store.hdrPaperWhiteNits = 260
        store.hdrPeakBrightnessNits = 1450
        store.hdrContrastPct = 125
        val onSet = store.buildEnvMap(
            displayRefreshHz = 120,
            isInnerFoldScreen = false,
            displaySupportsHdr10 = false,
            autoHdrPeakNits = 2000
        )["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(onSet.contains("system/hdr:hdr=1"))
        assertTrue(onSet.contains("system/hdr:hdr_paper_white=260"))
        assertTrue(onSet.contains("system/hdr:hdr_peak_brightness=1450"))
        assertTrue(onSet.contains("system/hdr:hdr_contrast=125"))
        assertTrue(onSet.contains("system/hdr:hdr_tone_mapper=0"))

        // NATIVE -> 2, and translator_stamp() 27-key canonical order remains 100% preserved
        store.hdrMode = PresetCatalog.HdrMode.NATIVE
        val nativeEnv = store.buildEnvMap(
            displayRefreshHz = 120,
            isInnerFoldScreen = false,
            displaySupportsHdr10 = true,
            autoHdrPeakNits = 2000
        )
        val nativeSet = nativeEnv["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(nativeSet.contains("system/hdr:hdr=2"))
        assertTrue(nativeSet.contains("system/hdr:hdr_tone_mapper=0"))

        val expectedKeys = EngineConfigWriter.TRANSLATOR_STAMP_PREFIX_ENV.map { it.first }
        assertEquals(27, expectedKeys.size)
        val actualOrder = nativeEnv.keys.filter { it in expectedKeys }
        assertEquals(expectedKeys, actualOrder)
    }

    @Test
    fun r9RootCauseFixes_noPredictAbsentAndSimplifiedFastMathWiresRxVkFastMath() {
        val ctx = RuntimeEnvironment.getApplication()
        val store = ClaysongSettingsStore(ctx)
        store.simplifiedFastMathAggressive = false

        val defaultEnv = store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = false)
        assertNull("RX_VK_NO_PREDICT must NOT be emitted in env.txt", defaultEnv["RX_VK_NO_PREDICT"])
        assertEquals("0", defaultEnv["RX_VK_FAST_MATH"])

        store.simplifiedFastMathAggressive = true
        val fastMathEnv = store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = false)
        assertNull("RX_VK_NO_PREDICT must NOT be emitted in env.txt", fastMathEnv["RX_VK_NO_PREDICT"])
        assertEquals("1", fastMathEnv["RX_VK_FAST_MATH"])
    }

    @Test
    fun prepareEnvKeepsThePlayFastMathValue_soPreparedAndPlayKeysAgree() {
        val store = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
        for (on in listOf(false, true)) {
            store.simplifiedFastMathAggressive = on
            val play = EngineConfigWriter.serialize(store.toEnginePreset(displayRefreshHz = 120, isInnerFoldScreen = false))
            val prepare = EngineConfigWriter.parseEnvTxt(EngineConfigWriter.applyPrepareEnvOverrides(play))
            assertEquals(if (on) "1" else "0", prepare["RX_VK_FAST_MATH"])
            assertEquals("1", prepare["CLAYSONG_PREPARE_ONLY"])
        }
    }

    @Test
    fun presetKeepsDisplayChoices_andFreshInstallRunsTheDefaultPresetValues() {
        val ctx = RuntimeEnvironment.getApplication()
        val store = ClaysongSettingsStore(ctx)
        assertFalse(store.hasStoredPreset)
        store.fpsCap = 40
        store.frameRateVote = false
        store.hdrMode = PresetCatalog.HdrMode.OFF
        store.applyPresetTier(PresetCatalog.PresetTier.POTATO)
        assertEquals(40, store.fpsCap)
        assertFalse(store.frameRateVote)
        assertEquals(PresetCatalog.HdrMode.OFF, store.hdrMode)
        assertTrue(store.hasStoredPreset)
    }
}
