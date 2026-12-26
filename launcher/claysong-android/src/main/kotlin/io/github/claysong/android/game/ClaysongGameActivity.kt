// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.app.NativeActivity
import android.content.Context
import android.content.Intent
import android.util.Log
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.hardware.display.DisplayManager
import android.hardware.input.InputManager
import android.os.Build
import android.os.Bundle
import android.os.CombinedVibration
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.Display
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.FrameLayout
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.google.android.material.button.MaterialButton
import io.github.claysong.android.DualScreenCompanion
import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.FluteOverlayController
import io.github.claysong.android.FoldableContinuityManager
import io.github.claysong.android.InGamePanelViewModel
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.display.HdrDisplayHelper
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.ClaysongDesignTokens
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.SaveManager
import io.github.claysong.launchercore.TouchControllerModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import java.io.File
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Main Claysong game host activity subclassing android.app.NativeActivity.
 *
 * Manages pre-boot env.txt emission, HDR color mode, edge-to-edge cutout
 * fullscreen, frame-rate voting, Eden-style touch gamepad overlay, 5-note
 * clay-flute overlay, Android Perf HUD, slide-over in-game menu panel,
 * USB/Bluetooth gamepad hot-plug + remapping + rumble + DualSense hooks,
 * gyroscope aiming, foldable Cover <-> Inner continuity, dual-screen
 * companion Presentation, and safe save flush on suspend.
 */
class ClaysongGameActivity :
    NativeActivity(),
    InputManager.InputDeviceListener,
    SensorEventListener,
    DisplayManager.DisplayListener {

    data class PhysicalPadState(
        val keyButtonsMask: Int = 0,
        val axisButtonsMask: Int = 0,
        val lx: Float = 0f,
        val ly: Float = 0f,
        val rx: Float = 0f,
        val ry: Float = 0f,
        val lt: Float = 0f,
        val rt: Float = 0f
    ) {
        val combinedButtonsMask: Int
            get() = keyButtonsMask or axisButtonsMask
    }

    data class MergedPadState(
        val buttonsMask: Int = 0,
        val lx: Float = 0f,
        val ly: Float = 0f,
        val rx: Float = 0f,
        val ry: Float = 0f,
        val lt: Float = 0f,
        val rt: Float = 0f
    )

    companion object {
        private const val KEPT_SESSION_LOGS = 40
        const val PREFS_NAME: String = ClaysongSettingsStore.PREFS_NAME
        const val EXTRA_DATA_DIR: String = "extra_data_dir"
        const val EXTRA_REFRESH_HZ: String = "extra_refresh_hz"
        private const val AXIS_DEADZONE: Float = 0.08f
        private const val TRIGGER_THRESHOLD: Float = 0.25f

        /**
         * Central multi-source merge combining on-screen touch state, remapped physical
         * gamepad state (key + axis masks), and 5-note flute overlay buttons.
         */
        fun mergeInputStates(
            touch: TouchControllerModel.VirtualPadState,
            physical: PhysicalPadState,
            remapProfile: GamepadManager.ButtonRemapProfile,
            fluteMask: Int
        ): MergedPadState {
            val remappedPhysical = remapProfile.remapMask(physical.combinedButtonsMask)
            return MergedPadState(
                buttonsMask = touch.buttonsMask or remappedPhysical or fluteMask,
                lx = (touch.lx + physical.lx).coerceIn(-1f, 1f),
                ly = (touch.ly + physical.ly).coerceIn(-1f, 1f),
                rx = (touch.rx + physical.rx).coerceIn(-1f, 1f),
                ry = (touch.ry + physical.ry).coerceIn(-1f, 1f),
                lt = maxOf(touch.lt, physical.lt).coerceIn(0f, 1f),
                rt = maxOf(touch.rt, physical.rt).coerceIn(0f, 1f)
            )
        }

        /**
         * Rotates raw Android portrait-frame sensor readings (gyro rad/s or accel m/s^2)
         * by [displayRotation] into display-aligned (right, up, out) coordinates, then
         * maps them into the SDL gamepad sensor frame (right, out, -up) expected by
         * hos_android_submit_gyro / hos_motion_update.
         */
        fun rotateAndroidSensorToSdl(
            x: Float,
            y: Float,
            z: Float,
            displayRotation: Int
        ): Triple<Float, Float, Float> {
            val (screenRight, screenUp) = when (displayRotation) {
                Surface.ROTATION_90 -> -y to x
                Surface.ROTATION_180 -> -x to -y
                Surface.ROTATION_270 -> y to -x
                else -> x to y
            }
            val screenOut = z
            return Triple(screenRight, screenOut, -screenUp)
        }
    }

    private lateinit var settingsStore: ClaysongSettingsStore
    private lateinit var activePreset: PresetCatalog.EnginePreset
    private lateinit var saveManager: SaveManager
    private lateinit var fluteController: FluteOverlayController
    private lateinit var panelViewModel: InGamePanelViewModel
    private lateinit var dualScreenCompanion: DualScreenCompanion
    private lateinit var foldableManager: FoldableContinuityManager

    private val gamepadManager: GamepadManager = GamepadManager()
    private val activityScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private lateinit var overlayRoot: FrameLayout
    private lateinit var touchOverlayView: EdenTouchOverlayView
    private lateinit var fluteOverlayView: FluteOverlayView
    private lateinit var perfHudView: AndroidPerfHudOverlayView
    private lateinit var editModeDoneButton: MaterialButton
    private lateinit var inGamePanelOverlay: InGamePanelOverlay
    private var overlayWindowAttached: Boolean = false
    private var overlayWindowParams: WindowManager.LayoutParams? = null

    private var inputManager: InputManager? = null
    private var sensorManager: SensorManager? = null
    private var displayManager: DisplayManager? = null
    private var companionPresentation: DualScreenCompanionPresentation? = null
    private var backInvokedCallback: OnBackInvokedCallback? = null
    private var hasSeenInnerDisplay: Boolean = false
    private var lastSentFov: Int? = null
    private var lastSentHdrMode: Int? = null
    private var lastSentHdrPaperWhite: Int? = null
    private var lastSentHdrPeak: Int? = null
    private var lastSentHdrContrast: Int? = null
    private var sessionResumeElapsedMs: Long = 0L

    private var physicalKeyButtonsMask: Int = 0
    private var physicalAxisButtonsMask: Int = 0
    private var physicalLx: Float = 0f
    private var physicalLy: Float = 0f
    private var physicalRx: Float = 0f
    private var physicalRy: Float = 0f
    private var physicalLt: Float = 0f
    private var physicalRt: Float = 0f

    private var lastAccelX: Float = 0f
    private var lastAccelY: Float = 0f
    private var lastAccelZ: Float = 0f

    override fun onCreate(savedInstanceState: Bundle?) {
        EngineApiBridge.configureNativeLibDir(this)
        settingsStore = ClaysongSettingsStore(this)
        val initialRefreshHz = resolveInitialRefreshHz()
        val initialInnerFold = isInnerFoldScreen(resources.configuration)
        val initialFoldable = isFoldableHardware() || initialInnerFold
        activePreset = settingsStore.toEnginePreset(
            displayRefreshHz = initialRefreshHz,
            isInnerFoldScreen = initialInnerFold,
            isFoldableDevice = initialFoldable
        )
        lastSentFov = activePreset.fieldOfView
        ensureEnvTxtWritten(settingsStore, activePreset)

        // A1 Mandatory readiness gate: never enter the fullscreen engine before READY.
        val dataDir = resolveDataDir()
        val cacheDir = EngineConfigWriter.resolveCacheDir(dataDir)
        val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME)
        if (savedInstanceState == null) keepPreviousSessionLog(dataDir)
        val prePlayCheck = ShaderCacheManager.checkPrePlayReady(
            dataDir = dataDir,
            internalFilesDir = filesDir,
            envFile = envFile,
            cacheDir = cacheDir,
        )

        super.onCreate(savedInstanceState)

        if (!prePlayCheck.ready) {
            val launcherIntent = Intent(this, MainLauncherActivity::class.java).apply {
                addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            }
            runCatching { startActivity(launcherIntent) }
            finish()
            return
        }

        safeNativeCall {
            PackImporter.ensureExecutableGameLibStaged(dataDir, filesDir)
            val nativeLibDir = applicationInfo?.nativeLibraryDir?.takeIf { it.isNotBlank() }?.let(::File)
            EngineApiBridge.tryLoadNativeLibrary(filesDir, nativeLibDir)
        }

        configureImmersiveFullscreen()
        applyHdrMode(sendLiveUpdate = false)
        applyPreferredDisplayRefreshRate(activePreset.fpsCap)

        saveManager = SaveManager(
            userDir = File(dataDir, "user"),
            backupsDir = File(dataDir, "backups")
        )
        fluteController = FluteOverlayController()
        panelViewModel = InGamePanelViewModel(saveManager, fluteController, activePreset.perfHudLevel)
        dualScreenCompanion = DualScreenCompanion(fluteController)

        setupOverlays()
        registerPredictiveBackCallback()
        setupFoldableContinuity()
        setupGamepadAndEngineBridges()

        inputManager = getSystemService(Context.INPUT_SERVICE) as? InputManager
        sensorManager = getSystemService(Context.SENSOR_SERVICE) as? SensorManager
        displayManager = getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager

        scanConnectedGamepads()
        syncCompanionPresentation()
    }

    override fun onResume() {
        super.onResume()
        sessionResumeElapsedMs = SystemClock.elapsedRealtime()
        configureImmersiveFullscreen()
        attachOverlayWindowIfReady()
        applyPreferredDisplayRefreshRate(activePreset.fpsCap)
        inputManager?.registerInputDeviceListener(this, null)
        displayManager?.registerDisplayListener(this, null)
        scanConnectedGamepads()
        registerGyroSensorsIfEnabled()
        syncCompanionPresentation()

        syncPerfHudFallback(activePreset.perfHudLevel, startPollingIfVisible = true)
    }

    override fun onPause() {
        if (sessionResumeElapsedMs > 0L) {
            val elapsedSec = ((SystemClock.elapsedRealtime() - sessionResumeElapsedMs) / 1000L).coerceAtLeast(0L)
            sessionResumeElapsedMs = 0L
            if (elapsedSec > 0L) {
                settingsStore.totalPlayTimeSeconds += elapsedSec
            }
        }
        clearAllInputsAndSubmit()
        super.onPause()
        inputManager?.unregisterInputDeviceListener(this)
        displayManager?.unregisterDisplayListener(this)
        unregisterGyroSensors()
        perfHudView.stopPolling()
    }

    override fun onStart() {
        super.onStart()
        // While visible, so the start is allowed; it keeps :game alive once the player leaves (onStop).
        GameSessionService.start(this)
    }

    override fun onStop() {
        safeNativeCall { EngineApiBridge.requestSaveFlushAndSuspend() }
        perfHudView.stopPolling()
        dismissCompanionPresentation()
        super.onStop()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            configureImmersiveFullscreen()
            attachOverlayWindowIfReady()
        } else {
            clearAllInputsAndSubmit()
        }
    }

    override fun onDestroy() {
        GameSessionService.stop(this)
        detachOverlayWindow()
        activityScope.cancel()
        unregisterPredictiveBackCallback()
        dismissCompanionPresentation()
        safeNativeCall {
            EngineApiBridge.setPanelTriggerListener(null)
            EngineApiBridge.registerRumbleCallback(null)
            EngineApiBridge.registerLedCallback(null)
        }
        super.onDestroy()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        super.surfaceCreated(holder)
        applyFrameRateVote(holder.surface)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        super.surfaceChanged(holder, format, width, height)
        applyFrameRateVote(holder.surface)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        configureImmersiveFullscreen()
        applyCurrentScreenGeometry(newConfig)
        val newDisplayFov = when (foldableManager.activeScreenPreset.profile) {
            TouchControllerModel.ScreenProfile.COVER -> settingsStore.coverFov
            TouchControllerModel.ScreenProfile.INNER -> settingsStore.innerFov
            TouchControllerModel.ScreenProfile.CANDYBAR -> settingsStore.candybarFov
        }
        if (lastSentFov != newDisplayFov) {
            lastSentFov = newDisplayFov
            activePreset = activePreset.copy(fieldOfView = newDisplayFov)
            ControlBridgeClient.sendOptionSet("field_of_view", newDisplayFov, activityScope)
        }
        applyHdrMode(sendLiveUpdate = true)
        applyPreferredDisplayRefreshRate(activePreset.fpsCap)
        syncCompanionPresentation()
        if (!EngineApiBridge.isNativeLoaded && activePreset.perfHudLevel != PresetCatalog.PerfHudLevel.OFF) {
            val refreshHz = currentRefreshHz()
            val targetFps = activePreset.fpsCap.takeIf { it > 0 }?.toFloat() ?: refreshHz.toFloat()
            perfHudView.updateMetrics(fps = targetFps, refreshHz = refreshHz)
        } else {
            syncPerfHudFallback(activePreset.perfHudLevel, startPollingIfVisible = false)
        }
    }

    /**
     * The game rewrites claysong.log at every start. Before a new session starts, the previous session's log is moved to
     * logs/sessions/claysong-<its last change time>.log, and only the newest [KEPT_SESSION_LOGS] are kept, so play tests
     * can be read days later. Best effort: a failure here never stops the game.
     */
    private fun keepPreviousSessionLog(dataDir: File) {
        runCatching {
            val log = File(dataDir, "claysong.log")
            if (!log.isFile || log.length() == 0L) return
            val dir = File(dataDir, "logs/sessions").apply { mkdirs() }
            val stamp = java.text.SimpleDateFormat("yyyyMMdd-HHmmss", java.util.Locale.US).format(java.util.Date(log.lastModified()))
            log.renameTo(File(dir, "claysong-$stamp.log"))
            dir.listFiles { f -> f.name.startsWith("claysong-") }?.sortedByDescending { it.name }?.drop(KEPT_SESSION_LOGS)?.forEach { it.delete() }
        }
    }

    private fun resolveDataDir(): File {
        val explicit = intent?.getStringExtra(EXTRA_DATA_DIR)?.trim()
        if (!explicit.isNullOrEmpty()) {
            val dir = File(explicit)
            if (dir.isDirectory) return dir
        }
        return getExternalFilesDir(null) ?: filesDir
    }

    private fun activeDisplay(): Display? = runCatching {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            display
        } else {
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay
        }
    }.getOrNull()

    private fun ensureEnvTxtWritten(
        store: ClaysongSettingsStore,
        preset: PresetCatalog.EnginePreset
    ) {
        val dataDir = resolveDataDir()
        val currentDisplay = activeDisplay()
        val hdr10Supported = HdrDisplayHelper.isHdr10Supported(currentDisplay)
        val autoPeak = HdrDisplayHelper.autoHdrPeakNits(currentDisplay)
        lastSentHdrMode = store.resolveEffectiveHdrEngineMode(hdr10Supported)
        lastSentHdrPaperWhite = store.resolveEffectivePaperWhiteNits()
        lastSentHdrPeak = store.resolveEffectivePeakBrightnessNits(autoPeak)
        lastSentHdrContrast = store.hdrContrastPct
        // A full disk or revoked storage must not kill the game before it starts: the launcher wrote env.txt just before
        // this launch, and if it is missing the readiness gate below sends the player back to Home.
        runCatching {
            EngineConfigWriter.writeToDataDir(
                dataDir = dataDir,
                preset = preset,
                nupPath = store.dumpPath.takeIf { it.isNotBlank() },
                adbControlEnabled = store.adbControlEnabled,
                displaySupportsHdr10 = hdr10Supported,
                autoHdrPeakNits = autoPeak
            )
        }.onFailure { Log.e("Claysong", "env.txt could not be written at game start: $it", it) }
    }

    private fun registerPredictiveBackCallback() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val callback = OnBackInvokedCallback {
                toggleInGamePanelFromBack()
            }
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                callback
            )
            backInvokedCallback = callback
        }
    }

    private fun unregisterPredictiveBackCallback() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            backInvokedCallback?.let { callback ->
                runCatching { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(callback) }
            }
            backInvokedCallback = null
        }
    }

    private fun toggleInGamePanelFromBack() {
        if (inGamePanelOverlay.isPanelOpen()) {
            inGamePanelOverlay.resumeGame()
        } else {
            openInGamePanel()
        }
    }

    private fun configureImmersiveFullscreen() {
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val lp = window.attributes
        if (lp.layoutInDisplayCutoutMode != WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS) {
            lp.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            window.attributes = lp
        }
        window.setDecorFitsSystemWindows(false)
        window.insetsController?.let { controller ->
            controller.hide(WindowInsets.Type.statusBars() or WindowInsets.Type.navigationBars())
            controller.systemBarsBehavior =
                WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
    }

    private fun applyHdrMode(sendLiveUpdate: Boolean = false) {
        val currentDisplay = activeDisplay()
        val hdr10Supported = HdrDisplayHelper.isHdr10Supported(currentDisplay)
        val effectiveMode = settingsStore.resolveEffectiveHdrEngineMode(hdr10Supported)
        val hdrActive = effectiveMode != 0
        val targetColorMode = if (hdrActive) {
            ActivityInfo.COLOR_MODE_HDR
        } else {
            ActivityInfo.COLOR_MODE_DEFAULT
        }
        if (window.colorMode != targetColorMode) {
            window.colorMode = targetColorMode
        }
        if (sendLiveUpdate) {
            val autoPeak = HdrDisplayHelper.autoHdrPeakNits(currentDisplay)
            val effectivePaperWhite = settingsStore.resolveEffectivePaperWhiteNits()
            val effectivePeak = settingsStore.resolveEffectivePeakBrightnessNits(autoPeak)
            val effectiveContrast = settingsStore.hdrContrastPct
            if (lastSentHdrMode != effectiveMode) {
                lastSentHdrMode = effectiveMode
                ControlBridgeClient.sendOptionSet("hdr", effectiveMode, activityScope)
            }
            if (lastSentHdrPaperWhite != effectivePaperWhite) {
                lastSentHdrPaperWhite = effectivePaperWhite
                ControlBridgeClient.sendOptionSet("hdr_paper_white", effectivePaperWhite, activityScope)
            }
            if (lastSentHdrPeak != effectivePeak) {
                lastSentHdrPeak = effectivePeak
                ControlBridgeClient.sendOptionSet("hdr_peak_brightness", effectivePeak, activityScope)
            }
            if (lastSentHdrContrast != effectiveContrast) {
                lastSentHdrContrast = effectiveContrast
                ControlBridgeClient.sendOptionSet("hdr_contrast", effectiveContrast, activityScope)
            }
        }
    }

    private fun applyPreferredDisplayRefreshRate(fpsCap: Int) {
        // Match refresh rate off: no window vote either (the system picks the rate)
        if (!activePreset.frameRateVote) {
            runCatching {
                val attrs = window.attributes
                if (attrs.preferredDisplayModeId != 0 || attrs.preferredRefreshRate != 0f) {
                    attrs.preferredDisplayModeId = 0
                    attrs.preferredRefreshRate = 0f
                    window.attributes = attrs
                }
            }
            return
        }
        runCatching {
            val activeDisplay = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                display
            } else {
                @Suppress("DEPRECATION")
                windowManager.defaultDisplay
            } ?: return
            val activeMode = activeDisplay.mode
            val matchingModes = (activeDisplay.supportedModes ?: emptyArray()).filter { mode ->
                activeMode == null ||
                    (mode.physicalWidth == activeMode.physicalWidth &&
                        mode.physicalHeight == activeMode.physicalHeight)
            }
            val supportedRates = matchingModes
                .map { it.refreshRate.roundToInt() }
                .filter { it >= 24 }
                .distinct()
                .sorted()
            val targetHz = PresetCatalog.preferredRefreshRateForCap(
                fpsCap = fpsCap,
                supportedRefreshRatesHz = supportedRates.ifEmpty { listOf(currentRefreshHz()) }
            )
            val bestMode = matchingModes.minByOrNull { abs(it.refreshRate - targetHz.toFloat()) }
            val attrs = window.attributes
            val desiredModeId = if (bestMode != null && abs(bestMode.refreshRate - targetHz.toFloat()) <= 2f) {
                bestMode.modeId
            } else {
                attrs.preferredDisplayModeId
            }
            val desiredRefreshRate = targetHz.toFloat()
            if (attrs.preferredDisplayModeId != desiredModeId ||
                attrs.preferredRefreshRate != desiredRefreshRate
            ) {
                attrs.preferredDisplayModeId = desiredModeId
                attrs.preferredRefreshRate = desiredRefreshRate
                window.attributes = attrs
            }
        }
    }

    private fun applyFrameRateVote(surface: Surface?) {
        val targetFps = activePreset.fpsCap
        applyPreferredDisplayRefreshRate(targetFps)
        val enabled = activePreset.frameRateVote && targetFps > 0
        safeNativeCall { EngineApiBridge.setFrameRateVote(enabled, targetFps) }
        if (!enabled || surface == null || !surface.isValid) return

        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                surface.setFrameRate(
                    targetFps.toFloat(),
                    Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                    Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS
                )
            } else {
                surface.setFrameRate(
                    targetFps.toFloat(),
                    Surface.FRAME_RATE_COMPATIBILITY_DEFAULT
                )
            }
        }
    }

    private fun setupOverlays() {
        overlayRoot = object : FrameLayout(this) {
            override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                if (::inGamePanelOverlay.isInitialized && inGamePanelOverlay.isPanelOpen()) {
                    if (event.keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_UP) {
                        inGamePanelOverlay.resumeGame()
                        return true
                    }
                    if (event.keyCode == KeyEvent.KEYCODE_BUTTON_B && event.action == KeyEvent.ACTION_DOWN) {
                        inGamePanelOverlay.resumeGame()
                        return true
                    }
                }
                return super.dispatchKeyEvent(event)
            }
        }

        touchOverlayView = EdenTouchOverlayView(this).apply {
            setInputMode(activePreset.inputMode)
            setAutoHideOnPhysicalPad(settingsStore.autoHideTouch)
            setTouchHapticsEnabled(settingsStore.touchHapticsEnabled)
            onPadStateChanged = {
                submitMergedInputState()
            }
            onPanelButtonPressed = { openInGamePanel() }
            onFluteTogglePressed = { toggleFluteOverlay() }
        }
        overlayRoot.addView(
            touchOverlayView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )

        fluteOverlayView = FluteOverlayView(this).apply {
            controller = fluteController
            hapticsEnabled = settingsStore.touchHapticsEnabled
            setFluteVisible(false)
            onButtonMaskChanged = {
                submitMergedInputState()
            }
        }
        overlayRoot.addView(
            fluteOverlayView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
            ).apply {
                bottomMargin = 24
            }
        )

        perfHudView = AndroidPerfHudOverlayView(this)
        syncPerfHudFallback(activePreset.perfHudLevel, startPollingIfVisible = false)
        val density = resources.displayMetrics.density
        val baseHudMargin = (10 * density).toInt().coerceAtLeast(10)
        overlayRoot.addView(
            perfHudView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.START
            ).apply {
                setMargins(baseHudMargin, baseHudMargin, baseHudMargin, baseHudMargin)
            }
        )

        val palette = ClaysongDesignTokens.current
        val doneTopMarginBase = (12 * density).toInt().coerceAtLeast(12)
        val doneMinHeightPx = (44 * density).toInt().coerceAtLeast(44)
        val doneHorizPadPx = (24 * density).toInt()
        editModeDoneButton = MaterialButton(this).apply {
            text = getString(R.string.game_done)
            textSize = 15f
            isAllCaps = false
            setTypeface(Typeface.DEFAULT, Typeface.BOLD)
            setTextColor(palette.onAccent)
            backgroundTintList = ColorStateList.valueOf(palette.accent)
            cornerRadius = (22 * density).toInt()
            minimumHeight = doneMinHeightPx
            minHeight = doneMinHeightPx
            insetTop = 0
            insetBottom = 0
            elevation = 8 * density
            setPadding(doneHorizPadPx, 0, doneHorizPadPx, 0)
            contentDescription = getString(R.string.game_done_cd)
            visibility = View.GONE
            setOnClickListener { exitTouchEditModeAndResume() }
        }
        overlayRoot.addView(
            editModeDoneButton,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.CENTER_HORIZONTAL
            ).apply {
                topMargin = doneTopMarginBase
            }
        )

        inGamePanelOverlay = InGamePanelOverlay(this).apply {
            callbacks = object : InGamePanelOverlay.Callbacks {
                override fun onCyclePerfHud(): PresetCatalog.PerfHudLevel {
                    val ui = panelViewModel.cyclePerfHud()
                    activePreset = activePreset.copy(perfHudLevel = ui.perfHudLevel)
                    settingsStore.perfHudLevel = ui.perfHudLevel   // (the next start's RX_VK_PERF_HUD matches)
                    syncPerfHudFallback(ui.perfHudLevel, startPollingIfVisible = true)
                    return ui.perfHudLevel
                }

                override fun onToggleTouchEditMode(): Boolean {
                    val ui = panelViewModel.toggleTouchLayoutEditor()
                    touchOverlayView.setEditMode(ui.isTouchLayoutEditorOpen)
                    editModeDoneButton.visibility =
                        if (ui.isTouchLayoutEditorOpen) View.VISIBLE else View.GONE
                    if (ui.isTouchLayoutEditorOpen) {
                        inGamePanelOverlay.hidePanel()
                        setOverlayWindowFocusable(false)
                    }
                    return ui.isTouchLayoutEditorOpen
                }

                override fun onResetTouchLayout() {
                    touchOverlayView.resetCurrentProfileLayout()
                }

                override fun onToggleFluteOverlay(): Boolean = toggleFluteOverlay()

                override fun onToggleGyro(): Boolean {
                    val next = !gamepadManager.gyroEnabled
                    gamepadManager.gyroEnabled = next
                    activePreset = activePreset.copy(gyroEnabled = next)
                    if (next) registerGyroSensorsIfEnabled() else unregisterGyroSensors()
                    return next
                }

                override fun onCycleRumbleMode(): GamepadManager.RumbleMode {
                    val next = when (gamepadManager.rumbleConfig.mode) {
                        GamepadManager.RumbleMode.OFF -> GamepadManager.RumbleMode.PAD
                        GamepadManager.RumbleMode.PAD -> GamepadManager.RumbleMode.PHONE
                        GamepadManager.RumbleMode.PHONE -> GamepadManager.RumbleMode.BOTH
                        GamepadManager.RumbleMode.BOTH -> GamepadManager.RumbleMode.OFF
                    }
                    gamepadManager.rumbleConfig = gamepadManager.rumbleConfig.copy(mode = next)
                    activePreset = activePreset.copy(rumbleMode = next)
                    return next
                }

                override fun onTriggerSaveBackup(): String {
                    activityScope.launch {
                        val msg = runCatching { panelViewModel.triggerQuickSaveBackupAsync() }
                            .map { getString(R.string.panel_backup_done) }
                            .getOrElse { getString(R.string.saves_backup_failed, it.message.orEmpty()) }
                        inGamePanelOverlay.updateState(
                            inGamePanelOverlay.currentState().copy(statusMessage = msg)
                        )
                    }
                    return getString(R.string.panel_backup_running)
                }

                override fun onResumeGame() {
                    exitTouchEditModeAndResume()
                }

                override fun onQuitToLauncher() {
                    editModeDoneButton.visibility = View.GONE
                    setOverlayWindowFocusable(false)
                    panelViewModel.quitToLauncher()
                    // (the game has its own task: without this, finishing it may land on the home screen)
                    runCatching { startActivity(Intent(this@ClaysongGameActivity, MainLauncherActivity::class.java)) }
                    finish()
                }
            }
        }
        overlayRoot.addView(
            inGamePanelOverlay,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )

        ViewCompat.setOnApplyWindowInsetsListener(overlayRoot) { _, windowInsets ->
            val cutout = windowInsets.getInsets(WindowInsetsCompat.Type.displayCutout())
            (perfHudView.layoutParams as? FrameLayout.LayoutParams)?.let { lp ->
                lp.leftMargin = baseHudMargin + cutout.left
                lp.topMargin = baseHudMargin + cutout.top
                lp.rightMargin = baseHudMargin + cutout.right
                lp.bottomMargin = baseHudMargin
                perfHudView.layoutParams = lp
            }
            (editModeDoneButton.layoutParams as? FrameLayout.LayoutParams)?.let { lp ->
                lp.topMargin = doneTopMarginBase + cutout.top
                editModeDoneButton.layoutParams = lp
            }
            (inGamePanelOverlay.layoutParams as? FrameLayout.LayoutParams)?.let { lp ->
                lp.leftMargin = cutout.left
                lp.topMargin = cutout.top
                lp.rightMargin = cutout.right
                lp.bottomMargin = cutout.bottom
                inGamePanelOverlay.layoutParams = lp
            }
            windowInsets
        }

        overlayWindowParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
                WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
            PixelFormat.TRANSLUCENT
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        }
        overlayRoot.visibility = View.VISIBLE
        window.decorView.post { attachOverlayWindowIfReady() }
    }

    private fun attachOverlayWindowIfReady() {
        if (overlayWindowAttached || isFinishing || isDestroyed) return
        if (!::overlayRoot.isInitialized) return
        val lp = overlayWindowParams ?: return
        val token = window?.decorView?.windowToken ?: return
        lp.token = token
        overlayRoot.visibility = View.VISIBLE
        runCatching {
            windowManager.addView(overlayRoot, lp)
            overlayWindowAttached = true
            touchOverlayView.updateOverlayVisibility()
            ViewCompat.requestApplyInsets(overlayRoot)
        }
    }

    private fun setOverlayWindowFocusable(focusable: Boolean) {
        val lp = overlayWindowParams ?: return
        val updatedFlags = if (focusable) {
            lp.flags and WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE.inv()
        } else {
            lp.flags or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
        }
        if (lp.flags == updatedFlags) return
        lp.flags = updatedFlags
        if (overlayWindowAttached && ::overlayRoot.isInitialized) {
            runCatching { windowManager.updateViewLayout(overlayRoot, lp) }
        }
    }

    private fun detachOverlayWindow() {
        if (!overlayWindowAttached || !::overlayRoot.isInitialized) return
        runCatching { windowManager.removeViewImmediate(overlayRoot) }
        overlayWindowAttached = false
    }

    private fun setupFoldableContinuity() {
        foldableManager = FoldableContinuityManager(
            touchLayoutStore = touchOverlayView.layoutStore,
            onApplyScreenPreset = { scale, hud, aspect ->
                safeNativeCall { EngineApiBridge.applyScreenPreset(scale, hud, aspect) }
            }
        )
        foldableManager.updateScreenPreset(
            FoldableContinuityManager.ScreenPreset(
                profile = TouchControllerModel.ScreenProfile.COVER,
                screenScalePct = settingsStore.coverScalePct,
                nativeHud = true,
                renderScreenAspect = true
            )
        )
        foldableManager.updateScreenPreset(
            FoldableContinuityManager.ScreenPreset(
                profile = TouchControllerModel.ScreenProfile.INNER,
                screenScalePct = settingsStore.innerScalePct,
                nativeHud = true,
                renderScreenAspect = true
            )
        )
        foldableManager.updateScreenPreset(
            FoldableContinuityManager.ScreenPreset(
                profile = TouchControllerModel.ScreenProfile.CANDYBAR,
                screenScalePct = settingsStore.internalScalePct,
                nativeHud = true,
                renderScreenAspect = true
            )
        )
        applyCurrentScreenGeometry(resources.configuration)
    }

    private fun currentWindowBoundsPx(): Pair<Int, Int> {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bounds = runCatching { windowManager?.currentWindowMetrics?.bounds }.getOrNull()
            if (bounds != null && bounds.width() > 0 && bounds.height() > 0) {
                return bounds.width() to bounds.height()
            }
        }
        val dm = resources.displayMetrics
        return dm.widthPixels to dm.heightPixels
    }

    private fun isInnerFoldScreen(config: Configuration): Boolean {
        val (widthPx, heightPx) = currentWindowBoundsPx()
        val swDp = config.smallestScreenWidthDp.takeIf { it > 0 } ?: 360
        val shortEdge = minOf(widthPx, heightPx)
        val aspect = if (shortEdge > 0) {
            maxOf(widthPx, heightPx).toFloat() / shortEdge
        } else {
            2.0f
        }
        val isInner = swDp >= 580 || aspect <= 1.55f
        if (isInner) {
            hasSeenInnerDisplay = true
        }
        return isInner
    }

    private fun isFoldableHardware(): Boolean {
        val hasHinge = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            runCatching { packageManager.hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE) }
                .getOrDefault(false)
        return hasHinge || hasSeenInnerDisplay
    }

    private fun applyCurrentScreenGeometry(config: Configuration) {
        val (widthPx, heightPx) = currentWindowBoundsPx()
        val swDp = config.smallestScreenWidthDp.takeIf { it > 0 } ?: 360
        val isInner = isInnerFoldScreen(config)
        val isFoldable = isFoldableHardware() || isInner
        val geometry = FoldableContinuityManager.ScreenGeometry(
            widthPx = widthPx,
            heightPx = heightPx,
            smallestWidthDp = swDp,
            isFoldableDevice = isFoldable
        )
        val preset = foldableManager.onDisplayChanged(geometry)
        touchOverlayView.setScreenProfile(preset.profile)
        companionPresentation?.updateSessionStatus(getString(R.string.companion_screen, getString(when (preset.profile) {
            TouchControllerModel.ScreenProfile.COVER -> R.string.profile_cover
            TouchControllerModel.ScreenProfile.INNER -> R.string.profile_inner
            TouchControllerModel.ScreenProfile.CANDYBAR -> R.string.profile_phone
        }), activePreset.screenScalePct)) // (env.txt's launch value: a fold change mid-session does not rescale)
    }

    private fun setupGamepadAndEngineBridges() {
        gamepadManager.rumbleConfig = GamepadManager.RumbleConfig(
            mode = activePreset.rumbleMode,
            intensity = settingsStore.rumbleIntensity
        )
        gamepadManager.gyroEnabled = activePreset.gyroEnabled
        gamepadManager.gyroSensitivity = activePreset.gyroSensitivity
        gamepadManager.remapProfile = GamepadManager.ButtonRemapProfile(
            mapping = settingsStore.buttonRemapMap
        )
        gamepadManager.glyphSetOverride = when (settingsStore.gamepadGlyphSet) {
            ClaysongSettingsStore.GlyphPreference.AUTO -> null
            ClaysongSettingsStore.GlyphPreference.XBOX -> GamepadManager.GlyphSet.XBOX
            ClaysongSettingsStore.GlyphPreference.PLAYSTATION -> GamepadManager.GlyphSet.PLAYSTATION
            ClaysongSettingsStore.GlyphPreference.SWITCH_STYLE -> GamepadManager.GlyphSet.SWITCH_STYLE
        }

        gamepadManager.onOpenInGamePanel = {
            runOnUiThread { openInGamePanel() }
        }
        gamepadManager.onGyroSample = { sample ->
            safeNativeCall {
                EngineApiBridge.submitGyroSample(
                    sample.gx,
                    sample.gy,
                    sample.gz,
                    sample.ax,
                    sample.ay,
                    sample.az,
                    sample.timestampNs
                )
            }
        }

        safeNativeCall {
            EngineApiBridge.setPanelTriggerListener {
                runOnUiThread { openInGamePanel() }
            }
            EngineApiBridge.registerRumbleCallback { padIndex, lowFreq, highFreq, durationMs ->
                val dispatch = gamepadManager.routeRumble(padIndex, lowFreq, highFreq, durationMs)
                executeRumble(dispatch)
            }
            EngineApiBridge.registerLedCallback { padIndex, r, g, b ->
                gamepadManager.updateLightBar(padIndex, GamepadManager.LightBarColor(r, g, b))
            }
        }
    }

    private fun openInGamePanel() {
        if (inGamePanelOverlay.isPanelOpen()) return
        attachOverlayWindowIfReady()
        setOverlayWindowFocusable(true)
        val ui = panelViewModel.openPanel(pauseEmulation = true)
        inGamePanelOverlay.showPanel(
            InGamePanelOverlay.PanelState(
                perfHudLevel = ui.perfHudLevel,
                isTouchEditMode = touchOverlayView.isEditMode,
                isFluteVisible = fluteController.isOverlayVisible,
                isGyroEnabled = gamepadManager.gyroEnabled,
                rumbleMode = gamepadManager.rumbleConfig.mode,
                statusMessage = ui.lastBackupMessage.orEmpty()
            )
        )
    }

    private fun toggleFluteOverlay(): Boolean {
        val ui = panelViewModel.toggleFluteOverlay()
        fluteOverlayView.setFluteVisible(ui.isFluteOverlayVisible)
        return ui.isFluteOverlayVisible
    }

    private fun exitTouchEditModeAndResume() {
        touchOverlayView.setEditMode(false)
        panelViewModel.closePanelAndResume()
        if (::editModeDoneButton.isInitialized) {
            editModeDoneButton.visibility = View.GONE
        }
        setOverlayWindowFocusable(false)
    }

    private fun syncPerfHudFallback(
        level: PresetCatalog.PerfHudLevel,
        startPollingIfVisible: Boolean
    ) {
        if (!::perfHudView.isInitialized) return
        if (EngineApiBridge.isNativeLoaded || level == PresetCatalog.PerfHudLevel.OFF) {
            perfHudView.setHudLevel(PresetCatalog.PerfHudLevel.OFF)
            perfHudView.stopPolling()
            perfHudView.visibility = View.GONE
            return
        }
        perfHudView.setHudLevel(level)
        if (startPollingIfVisible) {
            val refreshHz = currentRefreshHz()
            val targetFps = activePreset.fpsCap.takeIf { it > 0 }?.toFloat() ?: refreshHz.toFloat()
            perfHudView.startPolling(initialFps = targetFps, refreshHz = refreshHz)
        }
    }

    // --- USB & Bluetooth Gamepad hot-plug and input dispatch ---

    private fun scanConnectedGamepads() {
        val deviceIds = InputDevice.getDeviceIds()
        for (id in deviceIds) {
            registerGamepadIfApplicable(id)
        }
        touchOverlayView.setPhysicalPadActive(gamepadManager.hasActivePhysicalPad())
    }

    private fun registerGamepadIfApplicable(deviceId: Int) {
        val device = InputDevice.getDevice(deviceId) ?: return
        val sources = device.sources
        val isGamepad = (sources and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
            (sources and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
        if (!isGamepad) return

        val descriptor = device.descriptor.orEmpty().lowercase()
        val nameLower = device.name.orEmpty().lowercase()
        val connectionType = if (descriptor.contains("bluetooth") || nameLower.contains("wireless")) {
            GamepadManager.ConnectionType.BLUETOOTH
        } else {
            GamepadManager.ConnectionType.USB
        }
        gamepadManager.onDeviceConnected(
            deviceId = device.id,
            name = device.name ?: getString(R.string.game_controller),
            vendorId = device.vendorId,
            productId = device.productId,
            connectionType = connectionType
        )
    }

    override fun onInputDeviceAdded(deviceId: Int) {
        registerGamepadIfApplicable(deviceId)
        touchOverlayView.setPhysicalPadActive(gamepadManager.hasActivePhysicalPad())
    }

    override fun onInputDeviceRemoved(deviceId: Int) {
        gamepadManager.onDeviceDisconnected(deviceId)
        resetPhysicalInputState()
        submitMergedInputState()
        touchOverlayView.setPhysicalPadActive(gamepadManager.hasActivePhysicalPad())
    }

    override fun onInputDeviceChanged(deviceId: Int) {
        registerGamepadIfApplicable(deviceId)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU &&
            event.keyCode == KeyEvent.KEYCODE_BACK &&
            event.action == KeyEvent.ACTION_UP
        ) {
            toggleInGamePanelFromBack()
            return true
        }

        if (::inGamePanelOverlay.isInitialized && inGamePanelOverlay.isPanelOpen()) {
            if (event.keyCode == KeyEvent.KEYCODE_BUTTON_B && event.action == KeyEvent.ACTION_DOWN) {
                inGamePanelOverlay.resumeGame()
                return true
            }
            return super.dispatchKeyEvent(event)
        }

        val isGamepadSource = (event.source and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
            (event.source and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
        if (!isGamepadSource) {
            return super.dispatchKeyEvent(event)
        }

        registerGamepadIfApplicable(event.deviceId)
        touchOverlayView.setPhysicalPadActive(true)

        val isDown = event.action == KeyEvent.ACTION_DOWN
        if (event.keyCode == KeyEvent.KEYCODE_BUTTON_MODE) {
            if (isDown && event.repeatCount == 0) {
                gamepadManager.checkPanelTrigger(guidePressed = true, buttonsMask = combinedPhysicalButtonsMask())
            }
            return true
        }

        val bit = mapKeyCodeToButtonBit(event.keyCode)
        if (bit != 0) {
            physicalKeyButtonsMask = if (isDown) {
                physicalKeyButtonsMask or bit
            } else {
                physicalKeyButtonsMask and bit.inv()
            }
            if (isDown && event.repeatCount == 0) {
                gamepadManager.checkPanelTrigger(guidePressed = false, buttonsMask = combinedPhysicalButtonsMask())
            }
            submitMergedInputState()
            return true
        }

        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (::inGamePanelOverlay.isInitialized && inGamePanelOverlay.isPanelOpen()) {
            return super.dispatchGenericMotionEvent(event)
        }

        val isJoystick = (event.source and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
        if (!isJoystick || event.action != MotionEvent.ACTION_MOVE) {
            return super.dispatchGenericMotionEvent(event)
        }

        registerGamepadIfApplicable(event.deviceId)
        touchOverlayView.setPhysicalPadActive(true)

        physicalLx = applyDeadzone(event.getAxisValue(MotionEvent.AXIS_X))
        physicalLy = applyDeadzone(event.getAxisValue(MotionEvent.AXIS_Y))
        val rxRaw = event.getAxisValue(MotionEvent.AXIS_Z).takeIf { abs(it) > AXIS_DEADZONE }
            ?: event.getAxisValue(MotionEvent.AXIS_RX)
        val ryRaw = event.getAxisValue(MotionEvent.AXIS_RZ).takeIf { abs(it) > AXIS_DEADZONE }
            ?: event.getAxisValue(MotionEvent.AXIS_RY)
        physicalRx = applyDeadzone(rxRaw)
        physicalRy = applyDeadzone(ryRaw)

        physicalLt = maxOf(
            event.getAxisValue(MotionEvent.AXIS_LTRIGGER),
            event.getAxisValue(MotionEvent.AXIS_BRAKE)
        ).coerceIn(0f, 1f)
        physicalRt = maxOf(
            event.getAxisValue(MotionEvent.AXIS_RTRIGGER),
            event.getAxisValue(MotionEvent.AXIS_GAS)
        ).coerceIn(0f, 1f)

        val hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X)
        val hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
        var axisMask = 0
        axisMask = updateBit(axisMask, TouchControllerModel.BTN_DPAD_LEFT, hatX < -0.5f)
        axisMask = updateBit(axisMask, TouchControllerModel.BTN_DPAD_RIGHT, hatX > 0.5f)
        axisMask = updateBit(axisMask, TouchControllerModel.BTN_DPAD_UP, hatY < -0.5f)
        axisMask = updateBit(axisMask, TouchControllerModel.BTN_DPAD_DOWN, hatY > 0.5f)
        axisMask = updateBit(axisMask, TouchControllerModel.BTN_ZL, physicalLt >= TRIGGER_THRESHOLD)
        axisMask = updateBit(axisMask, TouchControllerModel.BTN_ZR, physicalRt >= TRIGGER_THRESHOLD)
        physicalAxisButtonsMask = axisMask

        submitMergedInputState()
        return true
    }

    private fun executeRumble(dispatch: GamepadManager.RumbleDispatch) {
        if (!dispatch.sendToPad && !dispatch.sendToPhone) return
        val lowNorm = dispatch.scaledLowFreq.coerceIn(0f, 1f)
        val highNorm = dispatch.scaledHighFreq.coerceIn(0f, 1f)
        val lowAmp = (lowNorm * 255f).toInt().coerceIn(0, 255)
        val highAmp = (highNorm * 255f).toInt().coerceIn(0, 255)
        if (lowAmp == 0 && highAmp == 0) return

        val duration = dispatch.durationMs.toLong().coerceIn(10L, 5000L)
        // Perceptual single-motor merge for phones / single-motor pads (heavy low motor weighted higher)
        val mergedNorm = maxOf(lowNorm, (0.65f * lowNorm + 0.35f * highNorm), highNorm * 0.85f).coerceIn(0f, 1f)
        val mergedAmp = (mergedNorm * 255f).toInt().coerceIn(1, 255)
        val mergedEffect = VibrationEffect.createOneShot(duration, mergedAmp)

        if (dispatch.sendToPad) {
            val pad = gamepadManager.getPad(dispatch.padIndex)
            val inputDevice = pad?.let { InputDevice.getDevice(it.deviceId) }
            if (inputDevice != null) {
                runCatching {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        val vm = inputDevice.vibratorManager
                        val ids = vm.vibratorIds
                        if (ids.size >= 2) {
                            // Drive left (heavy/low-freq) and right (light/high-freq) controller motors independently
                            val builder = CombinedVibration.startParallel()
                            if (lowAmp > 0) {
                                builder.addVibrator(ids[0], VibrationEffect.createOneShot(duration, lowAmp))
                            }
                            if (highAmp > 0) {
                                builder.addVibrator(ids[1], VibrationEffect.createOneShot(duration, highAmp))
                            }
                            vm.vibrate(builder.combine())
                        } else {
                            vm.vibrate(CombinedVibration.createParallel(mergedEffect))
                        }
                    } else {
                        @Suppress("DEPRECATION")
                        inputDevice.vibrator.vibrate(mergedEffect)
                    }
                }
            }
        }

        if (dispatch.sendToPhone) {
            runCatching {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    val vm = getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager
                    vm?.defaultVibrator?.vibrate(mergedEffect)
                } else {
                    @Suppress("DEPRECATION")
                    val vib = getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
                    vib?.vibrate(mergedEffect)
                }
            }
        }
    }

    // --- Gyroscope Aiming ---

    private fun registerGyroSensorsIfEnabled() {
        if (!gamepadManager.gyroEnabled) return
        val sm = sensorManager ?: return
        sm.getDefaultSensor(Sensor.TYPE_GYROSCOPE)?.let { gyro ->
            sm.registerListener(this, gyro, SensorManager.SENSOR_DELAY_GAME)
        }
        sm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER)?.let { accel ->
            sm.registerListener(this, accel, SensorManager.SENSOR_DELAY_GAME)
        }
    }

    private fun unregisterGyroSensors() {
        sensorManager?.unregisterListener(this)
    }

    override fun onSensorChanged(event: SensorEvent) {
        if (!gamepadManager.gyroEnabled) return
        val displayRotation = runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                display?.rotation
            } else {
                @Suppress("DEPRECATION")
                windowManager.defaultDisplay?.rotation
            }
        }.getOrNull() ?: Surface.ROTATION_0

        when (event.sensor.type) {
            Sensor.TYPE_ACCELEROMETER -> {
                val (ax, ay, az) = rotateAndroidSensorToSdl(
                    event.values[0],
                    event.values[1],
                    event.values[2],
                    displayRotation
                )
                lastAccelX = ax
                lastAccelY = ay
                lastAccelZ = az
            }

            Sensor.TYPE_GYROSCOPE -> {
                // Pass unscaled physical rad/s in display-aligned SDL coordinates so
                // native hos_motion_update's Mahony orientation filter stays aligned
                // with gravity (sensitivity is applied inside the motion pipeline).
                val (gx, gy, gz) = rotateAndroidSensorToSdl(
                    event.values[0],
                    event.values[1],
                    event.values[2],
                    displayRotation
                )
                safeNativeCall {
                    EngineApiBridge.submitGyroSample(
                        gx = gx,
                        gy = gy,
                        gz = gz,
                        ax = lastAccelX,
                        ay = lastAccelY,
                        az = lastAccelZ,
                        timestampNs = event.timestamp
                    )
                }
            }
        }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {
        // No-op
    }

    // --- Dual-Screen Companion Presentation ---

    private fun syncCompanionPresentation() {
        val dm = displayManager ?: return
        val presentationDisplays = dm.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)
        val currentDisplayId = runCatching { display?.displayId }.getOrNull()
        val secondary = presentationDisplays.firstOrNull { it.displayId != currentDisplayId }

        if (secondary == null) {
            dismissCompanionPresentation()
            return
        }
        if (companionPresentation?.display?.displayId == secondary.displayId) {
            return
        }

        dismissCompanionPresentation()
        runCatching {
            val presentation = DualScreenCompanionPresentation(
                outerContext = this,
                display = secondary,
                companion = dualScreenCompanion,
                onSongSelected = { shortcutId, _ ->
                    fluteOverlayView.triggerSongShortcut(shortcutId)
                }
            )
            presentation.show()
            companionPresentation = presentation
        }
    }

    private fun dismissCompanionPresentation() {
        runCatching { companionPresentation?.dismiss() }
        companionPresentation = null
    }

    override fun onDisplayAdded(displayId: Int) {
        syncCompanionPresentation()
    }

    override fun onDisplayRemoved(displayId: Int) {
        if (companionPresentation?.display?.displayId == displayId) {
            dismissCompanionPresentation()
        }
    }

    override fun onDisplayChanged(displayId: Int) {
        syncCompanionPresentation()
    }

    // --- Helpers ---

    private fun combinedPhysicalButtonsMask(): Int = physicalKeyButtonsMask or physicalAxisButtonsMask

    private fun currentPhysicalPadState(): PhysicalPadState = PhysicalPadState(
        keyButtonsMask = physicalKeyButtonsMask,
        axisButtonsMask = physicalAxisButtonsMask,
        lx = physicalLx,
        ly = physicalLy,
        rx = physicalRx,
        ry = physicalRy,
        lt = physicalLt,
        rt = physicalRt
    )

    private fun resetPhysicalInputState() {
        physicalKeyButtonsMask = 0
        physicalAxisButtonsMask = 0
        physicalLx = 0f
        physicalLy = 0f
        physicalRx = 0f
        physicalRy = 0f
        physicalLt = 0f
        physicalRt = 0f
    }

    private fun clearAllInputsAndSubmit() {
        resetPhysicalInputState()
        if (::touchOverlayView.isInitialized) {
            touchOverlayView.clearActiveTouches()
        }
        submitMergedInputState()
    }

    private fun submitMergedInputState() {
        val touch = if (::touchOverlayView.isInitialized) {
            touchOverlayView.currentPadState()
        } else {
            TouchControllerModel.VirtualPadState()
        }
        val fluteMask = if (::fluteController.isInitialized) {
            fluteController.currentButtonMask()
        } else {
            0
        }
        val merged = mergeInputStates(
            touch = touch,
            physical = currentPhysicalPadState(),
            remapProfile = gamepadManager.remapProfile,
            fluteMask = fluteMask
        )
        safeNativeCall {
            EngineApiBridge.submitVirtualPadState(
                merged.buttonsMask,
                merged.lx,
                merged.ly,
                merged.rx,
                merged.ry,
                merged.lt,
                merged.rt
            )
        }
    }

    private fun resolveInitialRefreshHz(): Int {
        val extraHz = intent?.getIntExtra(EXTRA_REFRESH_HZ, 0) ?: 0
        if (extraHz >= 60) return extraHz
        val defaultDisplayHz = runCatching {
            val dm = getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager
            dm?.getDisplay(Display.DEFAULT_DISPLAY)?.mode?.refreshRate?.toInt()
        }.getOrNull()
        if (defaultDisplayHz != null && defaultDisplayHz >= 60) return defaultDisplayHz
        return 60
    }

    private fun currentRefreshHz(): Int {
        val liveHz = runCatching { display?.refreshRate?.toInt() }.getOrNull()
        if (liveHz != null && liveHz >= 60) return liveHz
        return resolveInitialRefreshHz()
    }

    private fun applyDeadzone(value: Float): Float =
        if (abs(value) < AXIS_DEADZONE) 0f else value.coerceIn(-1f, 1f)

    private fun updateBit(mask: Int, bit: Int, active: Boolean): Int =
        if (active) mask or bit else mask and bit.inv()

    private fun mapKeyCodeToButtonBit(keyCode: Int): Int = when (keyCode) {
        KeyEvent.KEYCODE_BUTTON_A -> TouchControllerModel.BTN_A
        KeyEvent.KEYCODE_BUTTON_B -> TouchControllerModel.BTN_B
        KeyEvent.KEYCODE_BUTTON_X -> TouchControllerModel.BTN_X
        KeyEvent.KEYCODE_BUTTON_Y -> TouchControllerModel.BTN_Y
        KeyEvent.KEYCODE_BUTTON_L1 -> TouchControllerModel.BTN_L
        KeyEvent.KEYCODE_BUTTON_R1 -> TouchControllerModel.BTN_R
        KeyEvent.KEYCODE_BUTTON_L2 -> TouchControllerModel.BTN_ZL
        KeyEvent.KEYCODE_BUTTON_R2 -> TouchControllerModel.BTN_ZR
        KeyEvent.KEYCODE_BUTTON_START -> TouchControllerModel.BTN_PLUS
        KeyEvent.KEYCODE_BUTTON_SELECT -> TouchControllerModel.BTN_MINUS
        KeyEvent.KEYCODE_BUTTON_THUMBL -> TouchControllerModel.BTN_L3
        KeyEvent.KEYCODE_BUTTON_THUMBR -> TouchControllerModel.BTN_R3
        KeyEvent.KEYCODE_DPAD_UP -> TouchControllerModel.BTN_DPAD_UP
        KeyEvent.KEYCODE_DPAD_DOWN -> TouchControllerModel.BTN_DPAD_DOWN
        KeyEvent.KEYCODE_DPAD_LEFT -> TouchControllerModel.BTN_DPAD_LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT -> TouchControllerModel.BTN_DPAD_RIGHT
        else -> 0
    }

    private inline fun safeNativeCall(block: () -> Unit) {
        try {
            block()
        } catch (e: UnsatisfiedLinkError) {
            // Native hook not present in current libclaysong.so build; degrade gracefully.
            Log.e("Claysong", "native call unavailable: $e", e)
        }
    }
}
