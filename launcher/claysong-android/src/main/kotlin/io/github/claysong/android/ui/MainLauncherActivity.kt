// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.app.ActivityManager
import android.app.Dialog
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.hardware.display.DisplayManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.StatFs
import android.util.Log
import android.provider.DocumentsContract
import android.provider.Settings
import android.system.Os
import android.view.Display
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.appcompat.app.AppCompatDelegate
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.os.LocaleListCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.documentfile.provider.DocumentFile
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.EngineConfigWriter
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.display.HdrDisplayHelper
import io.github.claysong.android.prepare.CacheKeyGuard
import io.github.claysong.android.prepare.GameBuild
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.family.CrossInstallSessionResult
import io.github.claysong.family.FamilyCatalog
import io.github.claysong.family.RecompiaCrossInstallManager
import io.github.claysong.launchercore.DumpVerifier
import io.github.claysong.launchercore.FrontendIntentParser
import io.github.claysong.launchercore.LogScrubber
import io.github.claysong.launchercore.SaveManager
import io.github.claysong.launchercore.ThemeEngine
import io.github.claysong.launchercore.TouchControllerModel
import io.github.claysong.updater.AndroidDevicePolicyProvider
import io.github.claysong.updater.ApkInstallController
import io.github.claysong.updater.DownloadPolicy
import io.github.claysong.updater.ManifestJson
import io.github.claysong.updater.ManifestVerifier
import io.github.claysong.updater.MirrorEndpoint
import io.github.claysong.updater.MirrorResolver
import io.github.claysong.updater.MirrorType
import io.github.claysong.updater.PinnedPublicKey
import io.github.claysong.updater.PolicyCheckResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileOutputStream
import java.util.Calendar
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.roundToInt

/** Every page of the launcher (ux-revamp/ROADMAP.md section 3). Home is the hub; the rest open with a back arrow. */
enum class LauncherPage { HOME, SETUP, SETTINGS, GRAPHICS, DISPLAY, CONTROLS, APPEARANCE, ADVANCED, SAVES, ABOUT }

/**
 * The Claysong launcher: a hub (Home) and pages, no tab bar. Handles frontend launch intents via [FrontendIntentParser],
 * themes via [ThemeEngine], and bridges `:launcher-core`, `:updater-core` and `:claysong-family`. Results the player must
 * read appear as an inline notice at the top of the current page, not as toasts.
 */
class MainLauncherActivity : AppCompatActivity() {

    private data class Notice(val tone: StatusTone, val message: String, val title: String? = null, val detail: String? = null)

    private lateinit var settings: ClaysongSettingsStore
    private lateinit var dataDir: File
    private lateinit var saveManager: SaveManager
    private lateinit var mirrorResolver: MirrorResolver
    private lateinit var manifestVerifier: ManifestVerifier
    private lateinit var apkInstallController: ApkInstallController
    private lateinit var recompiaManager: RecompiaCrossInstallManager

    private lateinit var backdropView: ClaysongBackdropView
    private lateinit var contentHost: FrameLayout
    private var activePalette: ClaysongUiPalette = ClaysongDesignTokens.TERRACOTTA

    private val stack = ArrayList<LauncherPage>()
    internal val currentPage: LauncherPage get() = stack.lastOrNull() ?: LauncherPage.HOME
    private var wizardStep: Int = 0
    private var setupEntryStep: Int = 0
    private var lastDumpVerification: DumpVerifier.VerificationResult? = null
    private var isVerifyingFiles: Boolean = false
    private var updateState: UpdateState = UpdateState.Idle
    private var notice: Notice? = null
    private var recompiaDialogHandle: RecompiaDetailDialogHandle? = null
    private var cachedBackups: List<SaveManager.BackupEntry> = emptyList()
    private var cachedPrePlayCheck: ShaderCacheManager.PrePlayCacheCheck? = null
    /** The Graphics page's shader cache report, made by [refreshReadinessAsync] off the main thread. */
    private var cachedShaderReport: ShaderCacheManager.ShaderCacheReport? = null
    private var cachedPrepareJobState: PrepareJobService.PersistedJobState? = null
    private var currentGameStatus: GameStatus = GameStatus.DUMP_MISSING
    private var readinessJob: Job? = null
    private var envWriteJob: Job? = null
    /** The settings as last applied, for the cache-key confirmation's Cancel. */
    @Volatile private var confirmedSettings: Map<String, Any?> = emptyMap()
    /** What the next guarded env write names in its confirmation ("Switch to <preset>?"). */
    private var pendingChangeLabel: String? = null
    private var cacheKeyDialogOpen = false
    private val isLaunchingGame = AtomicBoolean(false)
    private val trackedDialogs = mutableListOf<Dialog>()
    private var lastRenderedKey: String = ""
    private lateinit var backPressedCallback: OnBackPressedCallback
    private val livenessHandler = Handler(Looper.getMainLooper())
    private var livenessPollingActive = false
    private val livenessRunnable = object : Runnable {
        override fun run() {
            if (!livenessPollingActive || isFinishing || isDestroyed) {
                livenessPollingActive = false
                return
            }
            if (isPrepareStateActiveOrPaused()) {
                refreshReadinessAsync()
                livenessHandler.postDelayed(this, LIVENESS_POLL_INTERVAL_MS)
            } else {
                livenessPollingActive = false
            }
        }
    }

    private val prepareStateReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action != PrepareJobService.ACTION_PREPARE_STATE_CHANGED) return
            // (only a nudge: the refresh reads the job file and draws when it differs from what is shown; copying the
            // broadcast's state in here first made every refresh see "no change", and the card froze on its first
            // numbers)
            refreshReadinessAsync()
        }
    }

    private val pickNupLauncher = registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) handlePickedNupDocument(uri)
    }
    private var pendingPickNupAfterPermission: Boolean = false
    private val manageAllFilesAccessLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val shouldPick = pendingPickNupAfterPermission
        pendingPickNupAfterPermission = false
        refreshReadinessAsync()
        if (shouldPick && GameStatus.hasAllFilesAccess()) {
            launchPicker(pickNupLauncher, arrayOf("*/*"))
        }
    }
    private val pickDumpFolderLauncher = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) handlePickedDumpTree(uri)
    }
    private val importPcSaveLauncher = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) handleImportPcSaveTree(uri)
    }
    private val importPackLauncher = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) handleImportPreparedPackTree(uri)
    }
    private val importShaderCacheLauncher = registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) handleImportShaderCacheZip(uri)
    }
    private val touchEditorLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        renderPage()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        EngineApiBridge.configureNativeLibDir(this)
        settings = ClaysongSettingsStore(this)
        // Fresh install: run the selected default preset's values for this phone (Optimized 55 / 50 / 45%), not the bare 60%
        // (an install from before the phone class was kept gets it once, so Custom compares with this phone's values)
        if (!settings.hasStoredPreset || !settings.hasStoredPresetDeviceClass) {
            val deviceClass = LauncherUiHelpers.detectDeviceClass(LauncherUiHelpers.probeDeviceReadiness(this, filesDir).first.socName)
            if (settings.hasStoredPreset) settings.presetDeviceClass = deviceClass
            else settings.applyPresetTier(PresetCatalog.DEFAULT_TIER, deviceClass)
        }
        confirmedSettings = settings.snapshot()
        applyConfiguredTheme()
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null && bringRunningGameToFront(intent)) {
            finish()
            return
        }
        QaHooks.apply(this)
        WindowCompat.setDecorFitsSystemWindows(window, false)

        dataDir = getExternalFilesDir(null) ?: filesDir
        dataDir.mkdirs()
        saveManager = SaveManager(userDir = File(dataDir, "user"), backupsDir = File(dataDir, "backups"))
        mirrorResolver = MirrorResolver(
            initialMirrors = defaultReleaseMirrors(),
            initialMirrorListVersion = 1,
            policyProvider = AndroidDevicePolicyProvider(this)
        )
        manifestVerifier = ManifestVerifier(pinnedKeys = defaultPinnedUpdaterKeys(), threshold = 1)
        apkInstallController = ApkInstallController(this)
        recompiaManager = RecompiaCrossInstallManager(this)
        if (settings.recompiaOptOut != recompiaManager.isOptedOut()) {
            recompiaManager.setOptedOut(settings.recompiaOptOut)
        }

        setContentView(buildRootLayout())

        backPressedCallback = object : OnBackPressedCallback(false) {
            override fun handleOnBackPressed() = goBack()
        }
        onBackPressedDispatcher.addCallback(this, backPressedCallback)

        lifecycleScope.launch {
            recompiaManager.snapshot.collectLatest { snap ->
                recompiaDialogHandle?.update(snap)
                if (currentPage == LauncherPage.HOME || currentPage == LauncherPage.ABOUT) renderPage()
            }
        }
        lifecycleScope.launch {
            PrepareJobService.state.drop(1).collectLatest {
                if (currentPage == LauncherPage.SETUP || currentPage == LauncherPage.HOME || currentPage == LauncherPage.GRAPHICS) renderPage()
            }
        }

        var reopenRecompia = false
        if (savedInstanceState != null) {
            savedInstanceState.getStringArrayList(STATE_STACK)?.mapNotNull { name ->
                LauncherPage.entries.firstOrNull { it.name == name }
            }?.let { stack.addAll(it) }
            wizardStep = savedInstanceState.getInt(STATE_WIZARD_STEP, 0).coerceIn(0, SetupWizardTabBuilder.STEP_COUNT - 1)
            setupEntryStep = savedInstanceState.getInt(STATE_SETUP_ENTRY, 0)
            updateState = UpdateState.decode(savedInstanceState.getString(STATE_UPDATE))
            reopenRecompia = savedInstanceState.getBoolean(STATE_RECOMPIA_DIALOG_OPEN, false)
        }
        if (stack.isEmpty()) {
            stack.add(LauncherPage.HOME)
            val hasGameLib = GameStatus.hasInstalledGameLibrary(dataDir, internalFilesDir = filesDir)
            val initialStatus = GameStatus.resolve(
                settings = settings,
                dataDir = dataDir,
                hasStoragePermission = hasGameLib || GameStatus.hasAllFilesAccess(),
                prePlayReady = cachedPrePlayCheck?.ready == true,
                missingShaderSeed = cachedPrePlayCheck?.missingShaderSeed ?: !ShaderCacheManager.hasShaderSeed(dataDir),
                jobState = cachedPrepareJobState,
                internalFilesDir = filesDir,
            )
            currentGameStatus = initialStatus
            if (!settings.onboardingComplete && !hasGameLib) {
                stack.add(LauncherPage.SETUP)
                wizardStep = SetupWizardTabBuilder.STEP_WELCOME
                setupEntryStep = SetupWizardTabBuilder.STEP_WELCOME
            }
        }
        renderPage()
        refreshBackupsAsync()
        refreshReadinessAsync()
        if (savedInstanceState == null) io.github.claysong.android.prepare.PreparedSetups.housekeepAsync(this, dataDir)
        if (reopenRecompia) openRecompiaDetailCard()
        if (savedInstanceState == null) handleFrontendLaunchIntent(intent)
        handleQaActionIntent(intent)
        // (the tip sheet's open count; the sheet itself only comes on a return from a play session, see onResume)
        if (savedInstanceState == null) DonationPrompt.countOpen(settings)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putStringArrayList(STATE_STACK, ArrayList(stack.map { it.name }))
        outState.putInt(STATE_WIZARD_STEP, wizardStep)
        outState.putInt(STATE_SETUP_ENTRY, setupEntryStep)
        outState.putString(STATE_UPDATE, updateState.encode())
        outState.putBoolean(STATE_RECOMPIA_DIALOG_OPEN, recompiaDialogHandle?.isShowing == true)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        recompiaDialogHandle?.refreshWindowWidth(this)
        renderPage()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (bringRunningGameToFront(intent)) return
        setIntent(intent)
        QaHooks.apply(this)
        handleFrontendLaunchIntent(intent)
        handleQaActionIntent(intent)
    }

    /** The launcher icon with a game running: show the game, as Recents does (the game has its own task). */
    private fun bringRunningGameToFront(intent: Intent?): Boolean {
        if (!isLauncherIconIntent(intent)) return false
        val task = runningGameTask(getSystemService(ActivityManager::class.java)) ?: return false
        return runCatching { task.moveToFront() }.isSuccess
    }

    private fun handleQaActionIntent(intent: Intent?) {
        if (!BuildConfig.DEBUG || intent == null) return
        val action = intent.getStringExtra("qa_action").orEmpty().trim()
        if (action.isEmpty()) return
        intent.removeExtra("qa_action")
        val driverName = ShaderCacheManager.resolveActiveDriver(settings.customTurnipDriverPath)
        when (action) {
            "start_shaders" -> startShaderPrepare()
            "pause_shaders" -> PrepareJobService.pause(
                context = this,
                dataDir = dataDir,
            )
            "resume_shaders" -> PrepareJobService.resume(
                context = this,
                driverName = driverName,
                dumpPath = settings.dumpPath,
                dataDir = dataDir,
            )
            "cancel_shaders" -> PrepareJobService.cancel(
                context = this,
                dataDir = dataDir,
            )
            "launch_game" -> startActivity(
                Intent(this, io.github.claysong.android.game.ClaysongGameActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            )
            "simulate_low_storage" -> PrepareJobService.startShaderPrecompile(
                context = this,
                driverName = driverName,
                dataDir = dataDir,
                simulateLowStorage = true,
            )
        }
    }

    override fun onStart() {
        super.onStart()
        // (the one re-sync point on every return to the front: the settings as the other processes left them, the
        // in-game HUD choice and touch layout included, then readiness and the page from the files below)
        settings = ClaysongSettingsStore(this)
        if (!cacheKeyDialogOpen) confirmedSettings = settings.snapshot()
        val filter = IntentFilter(PrepareJobService.ACTION_PREPARE_STATE_CHANGED)
        ContextCompat.registerReceiver(this, prepareStateReceiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
    }

    override fun onStop() {
        runCatching { unregisterReceiver(prepareStateReceiver) }
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        refreshReadinessAsync()
        refreshBackupsAsync()   // (the in-game menu makes backups too)
        if (isPrepareStateActiveOrPaused()) {
            startLivenessPolling()
        }
        // (any page drawn before: drawn again from the sources, the game may have changed settings, play time, saves)
        if (lastRenderedKey.isNotEmpty()) renderPage()
        // (back from a payment page: the thank-you; back from a 10+ minute play session: the tip sheet when due)
        DonationPrompt.onLauncherResume(this, settings, gameRunning = isLaunchingGame.get() ||
            runningGameTask(getSystemService(ActivityManager::class.java)) != null)
        // (the GPU driver reset under the game: started again once by itself, at most once in 10 minutes)
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            if (!io.github.claysong.android.LastGameExit.takeAutoRestart(this@MainLauncherActivity, dataDir)) return@launch
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                android.widget.Toast.makeText(this@MainLauncherActivity, R.string.game_auto_restart_device_lost, android.widget.Toast.LENGTH_LONG).show()
                launchGameSession()
            }
        }
    }

    override fun onPause() {
        stopLivenessPolling()
        super.onPause()
    }

    override fun onDestroy() {
        stopLivenessPolling()
        readinessJob?.cancel()
        readinessJob = null
        envWriteJob?.cancel()
        envWriteJob = null
        recompiaDialogHandle?.dismiss()
        recompiaDialogHandle = null
        for (dialog in trackedDialogs.toList()) {
            runCatching { if (dialog.isShowing) dialog.dismiss() }
        }
        trackedDialogs.clear()
        super.onDestroy()
    }

    // --- Navigation ---

    internal fun openPage(page: LauncherPage) {
        if (page == currentPage) return
        notice = null
        if (page == LauncherPage.HOME) {
            stack.clear()
            stack.add(LauncherPage.HOME)
            renderPage(forward = false)
            return
        }
        stack.add(page)
        renderPage(forward = true)
        if (page == LauncherPage.GRAPHICS || page == LauncherPage.SETUP) refreshReadinessAsync()
    }

    private fun openSetup(step: Int) {
        wizardStep = step.coerceIn(0, SetupWizardTabBuilder.STEP_COUNT - 1)
        setupEntryStep = wizardStep
        if (currentPage == LauncherPage.SETUP) {
            notice = null
            renderPage(forward = true)
        } else {
            openPage(LauncherPage.SETUP)
        }
    }

    private fun goBack() {
        notice = null
        if (currentPage == LauncherPage.SETUP && wizardStep > setupEntryStep) {
            wizardStep--
            renderPage(forward = false)
            return
        }
        if (stack.size > 1) {
            stack.removeAt(stack.lastIndex)
            renderPage(forward = false)
        }
    }

    private fun updateBackCallbackState() {
        if (::backPressedCallback.isInitialized) {
            backPressedCallback.isEnabled = stack.size > 1 || (currentPage == LauncherPage.SETUP && wizardStep > setupEntryStep)
        }
    }

    private fun trackDialog(dialog: Dialog) {
        trackedDialogs.removeAll { !it.isShowing }
        trackedDialogs.add(dialog)
        dialog.setOnDismissListener { trackedDialogs.remove(dialog) }
    }

    private fun showNotice(tone: StatusTone, message: String, title: String? = null, detail: String? = null) {
        notice = Notice(tone, message, title, detail)
        renderPage()
        (contentHost.findViewWithTag<View>(LauncherUiHelpers.PAGE_SCROLL_TAG) as? ScrollView)?.let { sv -> sv.post { sv.smoothScrollTo(0, 0) } }
    }

    // --- Rendering ---

    private fun applyConfiguredTheme() {
        val hour = Calendar.getInstance().get(Calendar.HOUR_OF_DAY)
        val effective = if (settings.themeMode == ThemeEngine.ThemeMode.AUTO) ThemeEngine.resolveForHour(hour) else settings.themeMode
        activePalette = ClaysongDesignTokens.forMode(effective, hour)
        ClaysongDesignTokens.current = activePalette
        setTheme(when (effective) {
            ThemeEngine.ThemeMode.SUNRISE -> R.style.Theme_Claysong_Sunrise
            ThemeEngine.ThemeMode.MEADOW -> R.style.Theme_Claysong_Meadow
            ThemeEngine.ThemeMode.DUSK -> R.style.Theme_Claysong_Dusk
            else -> R.style.Theme_Claysong_Terracotta
        })
    }

    private fun buildRootLayout(): FrameLayout {
        val root = FrameLayout(this).apply {
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
            setBackgroundColor(activePalette.bg)
        }
        backdropView = ClaysongBackdropView(this).apply {
            layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
            setPalette(activePalette)
        }
        root.addView(backdropView)
        contentHost = FrameLayout(this).apply {
            layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
            clipToPadding = false
        }
        root.addView(contentHost)
        ViewCompat.setOnApplyWindowInsetsListener(root) { _, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            contentHost.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }
        return root
    }

    private fun renderPage(forward: Boolean? = null) {
        updateBackCallbackState()
        val page = currentPage
        val key = "$page/${if (page == LauncherPage.SETUP) wizardStep else 0}"
        val sameKey = key == lastRenderedKey
        val savedScrollY = if (sameKey) (contentHost.findViewWithTag<View>(LauncherUiHelpers.PAGE_SCROLL_TAG) as? ScrollView)?.scrollY ?: 0 else 0
        lastRenderedKey = key

        backdropView.setPalette(activePalette)
        backdropView.setHeroMode(page == LauncherPage.HOME || (page == LauncherPage.SETUP && wizardStep == SetupWizardTabBuilder.STEP_WELCOME))

        val view = buildPageView(page)
        notice?.let { n ->
            (view.findViewWithTag<View>(LauncherUiHelpers.PAGE_COLUMN_TAG) as? LinearLayout)?.addView(
                LauncherUiHelpers.banner(this, n.tone, n.message, activePalette, title = n.title, detail = n.detail), 0
            )
        }
        // (a progress tick on the same page: only the progress card and the status pill change, updated in place; the old
        // rebuild drew one frame of the new ScrollView at scrollY 0 before the posted scrollTo restored it: a
        // "jump on every progress update")
        val old = contentHost.getChildAt(0)
        if (sameKey && forward == null && old != null && LauncherUiHelpers.syncInPlace(old, view, LIVE_PROGRESS_TAGS)) return
        contentHost.removeAllViews()
        contentHost.addView(view)
        if (sameKey && savedScrollY > 0) {
            // (restored before the first draw, after layout: a posted scrollTo ran after a frame at 0)
            (view.findViewWithTag<View>(LauncherUiHelpers.PAGE_SCROLL_TAG) as? ScrollView)?.let { sv ->
                sv.viewTreeObserver.addOnPreDrawListener(object : android.view.ViewTreeObserver.OnPreDrawListener {
                    override fun onPreDraw(): Boolean {
                        if (sv.viewTreeObserver.isAlive) sv.viewTreeObserver.removeOnPreDrawListener(this)
                        sv.scrollTo(0, savedScrollY)
                        return true
                    }
                })
            }
        }
        if (forward != null) LauncherUiHelpers.animateEnter(view, forward)
        if (!view.isInTouchMode) {
            view.post {
                (view.findViewById<View?>(R.id.home_main_action) ?: view.findViewById<View?>(R.id.page_main_action))?.requestFocus()
            }
        }
    }

    private fun buildPageView(page: LauncherPage): View = when (page) {
        LauncherPage.HOME -> HomeTabBuilder.build(
            context = this,
            settings = settings,
            dataDir = dataDir,
            updateBadgeText = (updateState as? UpdateState.Available)?.version.orEmpty(),
            callbacks = homeCallbacks,
            palette = activePalette,
            recompiaSnapshot = recompiaManager.snapshot.value,
            backupCount = cachedBackups.size,
            gameStatus = currentGameStatus,
            prePlayCheck = cachedPrePlayCheck,
            prepareJobState = cachedPrepareJobState,
        )
        LauncherPage.SETUP -> SetupWizardTabBuilder.build(
            context = this,
            settings = settings,
            dataDir = dataDir,
            currentStep = wizardStep,
            lastVerification = lastDumpVerification,
            callbacks = setupCallbacks,
            palette = activePalette,
            isVerifying = isVerifyingFiles,
            prepareJobState = cachedPrepareJobState,
            shaderReport = cachedShaderReport,
        )
        LauncherPage.SAVES -> SavesPageBuilder.build(this, cachedBackups, savesCallbacks, activePalette)
        LauncherPage.ABOUT -> AboutPageBuilder.build(
            context = this,
            settings = settings,
            dataDir = dataDir,
            updateState = updateState,
            rollbackState = apkInstallController.getRollbackState(),
            recompiaSnapshot = recompiaManager.snapshot.value,
            callbacks = aboutCallbacks,
            palette = activePalette
        )
        else -> {
            val activeDisplay = runCatching { display }.getOrNull()
            SettingsTabBuilder.build(
                context = this,
                settings = settings,
                displayRefreshHz = currentDisplayRefreshHz(),
                backups = cachedBackups,
                callbacks = settingsCallbacks,
                palette = activePalette,
                supportedRefreshRatesHz = supportedDisplayRefreshRatesHz(),
                trackDialog = ::trackDialog,
                isFoldableDevice = isFoldableHardware(),
                page = when (page) {
                    LauncherPage.GRAPHICS -> SettingsPage.GRAPHICS
                    LauncherPage.DISPLAY -> SettingsPage.DISPLAY
                    LauncherPage.CONTROLS -> SettingsPage.CONTROLS
                    LauncherPage.APPEARANCE -> SettingsPage.APPEARANCE
                    LauncherPage.ADVANCED -> SettingsPage.ADVANCED
                    else -> SettingsPage.INDEX
                },
                dataDir = dataDir,
                shaderReport = cachedShaderReport,
                displaySupportsHdr10 = HdrDisplayHelper.isHdr10Supported(activeDisplay),
                autoHdrPeakNits = HdrDisplayHelper.autoHdrPeakNits(activeDisplay)
            )
        }
    }

    // --- Callbacks ---

    private val homeCallbacks = object : HomeTabCallbacks {
        override fun onPlayClicked() {
            launchGameSession()
        }
        override fun onPresetSelected(tier: PresetCatalog.PresetTier) {
            applyPreset(tier)
            renderPage()
        }
        override fun onBackupSavesClicked() = performBackupSaves()
        override fun onImportPcSaveClicked() = launchPicker(importPcSaveLauncher, null)
        override fun onClearCachesClicked() = confirmClearCaches()
        override fun onShareDiagnosticsClicked() = shareDiagnosticsBundle()
        override fun onOpenSetupWizardClicked() = openSetup(SetupWizardTabBuilder.STEP_WELCOME)
        override fun onOpenUpdatesClicked() = openPage(LauncherPage.ABOUT)
        override fun onOpenRecompiaCardClicked() = openRecompiaDetailCard()
        override fun onOpenSetupStep(step: Int) = openSetup(step)
        override fun onOpenSettings() = openPage(LauncherPage.SETTINGS)
        override fun onOpenSaves() = openPage(LauncherPage.SAVES)
        override fun onTouchControlsChanged(enabled: Boolean) {
            settings.inputMode = if (enabled) TouchControllerModel.InputMode.TOUCH_GAMEPAD else TouchControllerModel.InputMode.PAD_ONLY
            scheduleWriteEnvTxt()
            renderPage()
        }
        override fun onFinishPreparingClicked() = startShaderPrepare()
        override fun onRetryPreparingClicked() = startShaderPrepare()
        override fun onUseLessMemoryClicked() {
            settings.texHardCapMb = HomeTabBuilder.LOW_MEMORY_TEX_CAP_MB
            io.github.claysong.android.LastGameExit.markSeen(this@MainLauncherActivity)
            scheduleWriteEnvTxt()
            renderPage()
        }
        override fun onRebuildGameClicked() {
            lifecycleScope.launch(io.github.claysong.android.SafeIo) {
                io.github.claysong.android.GameLaunchError.rebuild(dataDir, filesDir)
                withContext(Dispatchers.Main) {
                    if (isFinishing || isDestroyed) return@withContext
                    refreshReadinessAsync()
                }
            }
        }
        override fun onViewPrepareProgressClicked() = openPage(LauncherPage.HOME)
        override fun onPausePreparingClicked() {
            PrepareJobService.pause(
                context = this@MainLauncherActivity,
                dataDir = dataDir,
            )
            refreshReadinessAsync()
        }
        override fun onCancelPreparingClicked() {
            PrepareJobService.cancel(
                context = this@MainLauncherActivity,
                dataDir = dataDir,
            )
            refreshReadinessAsync()
        }
        override fun onResumePreparingClicked() {
            PrepareJobService.resume(
                context = this@MainLauncherActivity,
                driverName = ShaderCacheManager.resolveActiveDriver(settings.customTurnipDriverPath),
                dumpPath = settings.dumpPath,
                dataDir = dataDir,
            )?.let { showPrepareStartFailed(it); return }
            startLivenessPolling()
            refreshReadinessAsync()
        }
        override fun onGrantPermissionClicked() {
            if (!GameStatus.hasAllFilesAccess()) {
                launchManageAllFilesAccessSettings()
            } else {
                openSetup(SetupWizardTabBuilder.STEP_FILES)
            }
        }
    }

    private val setupCallbacks = object : SetupWizardCallbacks {
        override fun onPickNupFileClicked() = requestStoragePermissionOrPickNup()
        override fun onPickDumpFolderClicked() = launchPicker(pickDumpFolderLauncher, null)
        override fun onImportPreparedPackClicked() = launchPicker(importPackLauncher, null)
        override fun onCompleteOnboardingClicked() {
            settings.onboardingComplete = true
            openPage(LauncherPage.HOME)
        }
        override fun onStepChanged(stepIndex: Int) {
            val target = stepIndex.coerceIn(0, SetupWizardTabBuilder.STEP_COUNT - 1)
            val forward = target > wizardStep
            wizardStep = target
            if (target >= SetupWizardTabBuilder.STEP_FILES) settings.onboardingComplete = true
            notice = null
            renderPage(forward)
        }
        override fun onStartBuild() {
            if (settings.dumpPath.isBlank()) return
            // (the choice goes with the build's work folder: a resumed build goes on as it started)
            GameBuild.requestOptimize(dataDir, settings.optimizeForPhone)
            startPrepareService(PrepareJobService.ACTION_START, foreground = true)
        }
        override fun onPauseBuild() = startPrepareService(PrepareJobService.ACTION_PAUSE, foreground = false)
        override fun onResumeBuild() = startPrepareService(PrepareJobService.ACTION_RESUME, foreground = true)
        override fun onCancelBuild() {
            LauncherUiHelpers.confirm(
                this@MainLauncherActivity,
                getString(R.string.setup_build_cancel_title),
                getString(R.string.setup_build_cancel_body),
                getString(R.string.setup_build_cancel),
                getString(R.string.setup_build_keep),
                ::trackDialog
            ) { startPrepareService(PrepareJobService.ACTION_CANCEL, foreground = false) }
        }
        override fun onStartShaderPrecompile() {
            startShaderPrepare()
        }
        override fun onImportShaderCacheClicked() {
            launchPicker(importShaderCacheLauncher, arrayOf("application/zip", "application/octet-stream", "*/*"))
        }
        override fun onSkipShaderPrecompile() {
            settings.onboardingComplete = true
            openPage(LauncherPage.HOME)
        }
        override fun onPlay() {
            settings.onboardingComplete = true
            launchGameSession()
        }
        override fun onBack() = goBack()
    }

    private val settingsCallbacks = object : SettingsTabCallbacks {
        override fun onPresetApplied(tier: PresetCatalog.PresetTier) {
            val lost = settings.settingsLostByApplying(tier)
            if (lost.isEmpty()) {
                applyPreset(tier)
                renderPage()
                return
            }
            val name = SettingsTabBuilder.presetLabel(this@MainLauncherActivity, tier)
            LauncherUiHelpers.confirm(
                context = this@MainLauncherActivity,
                title = getString(R.string.preset_switch_title),
                message = getString(R.string.preset_switch_body, name,
                    SettingsTabBuilder.presetSettingLabels(this@MainLauncherActivity, lost)),
                confirmLabel = getString(R.string.preset_switch_confirm, name),
                trackDialog = ::trackDialog
            ) {
                applyPreset(tier)
                renderPage()
            }
        }
        override fun onOpenTouchLayoutEditor() {
            touchEditorLauncher.launch(Intent(this@MainLauncherActivity, TouchLayoutEditorActivity::class.java))
        }
        override fun onThemeChanged(mode: ThemeEngine.ThemeMode) {
            if (settings.themeMode == mode) return
            settings.themeMode = mode
            applyConfiguredTheme()
            renderPage()
        }
        override fun onLanguageChanged(lang: String) {
            if (settings.language == lang) return
            settings.language = lang
            AppCompatDelegate.setApplicationLocales(
                if (lang == "system") LocaleListCompat.getEmptyLocaleList() else LocaleListCompat.forLanguageTags(lang)
            )
        }
        override fun onBackupSaves() = performBackupSaves()
        override fun onImportPcSave() = launchPicker(importPcSaveLauncher, null)
        override fun onRestoreBackup(entry: SaveManager.BackupEntry) = confirmRestore(entry)
        override fun onSettingsMutated() = scheduleWriteEnvTxt()
        override fun onSettingsLayoutChanged() {
            scheduleWriteEnvTxt()
            renderPage()
        }
        override fun onOpenSettingsPage(page: SettingsPage) = openPage(when (page) {
            SettingsPage.GRAPHICS -> LauncherPage.GRAPHICS
            SettingsPage.DISPLAY -> LauncherPage.DISPLAY
            SettingsPage.CONTROLS -> LauncherPage.CONTROLS
            SettingsPage.APPEARANCE -> LauncherPage.APPEARANCE
            SettingsPage.ADVANCED -> LauncherPage.ADVANCED
            SettingsPage.INDEX -> LauncherPage.SETTINGS
        })
        override fun onPrecompileShaders() {
            startShaderPrepare()
        }
        override fun onImportShaderCache() {
            launchPicker(importShaderCacheLauncher, arrayOf("application/zip", "application/octet-stream", "*/*"))
        }
        override fun onReclaimShaderSeed() = reclaimShaderSeedStorage()
        override fun onClearShaderCache() = confirmClearCaches()
        override fun onBack() = goBack()
    }

    private val savesCallbacks = object : SavesCallbacks {
        override fun onBackupSaves() = performBackupSaves()
        override fun onImportPcSave() = launchPicker(importPcSaveLauncher, null)
        override fun onRestoreBackup(entry: SaveManager.BackupEntry) = confirmRestore(entry)
        override fun onBack() = goBack()
    }

    private val aboutCallbacks = object : AboutCallbacks {
        override fun onCheckClaysongUpdates() = checkForClaysongUpdates()
        override fun onWifiOnlyChanged(wifiOnly: Boolean) {
            settings.wifiOnlyUpdates = wifiOnly
        }
        override fun onRecompiaOptOutChanged(optedOut: Boolean) {
            settings.recompiaOptOut = optedOut
            recompiaManager.setOptedOut(optedOut)
            renderPage()
        }
        override fun onCheckRecompiaRelease() {
            updatePolicyBlockReason()?.let { showNotice(StatusTone.WARN, it); return }
            lifecycleScope.launch {
                val snap = recompiaManager.refreshStatus()
                val error = snap.errorMessage
                if (error != null) showNotice(StatusTone.WARN, getString(R.string.family_no_release), detail = error) else renderPage()
            }
        }
        override fun onInstallOrUpdateRecompia() = performOneTapRecompiaInstall()
        override fun onLaunchRecompia() = launchRecompiaApp()
        override fun onOpenRecompiaCardClicked() = openRecompiaDetailCard()
        override fun onShareDiagnostics() = shareDiagnosticsBundle()
        override fun onClearCaches() = confirmClearCaches()
        override fun onOpenPhoneCheck() = openSetup(SetupWizardTabBuilder.STEP_PHONE)
        override fun onBack() = goBack()
    }

    private fun <I> launchPicker(launcher: ActivityResultLauncher<I>, input: I) {
        runCatching { launcher.launch(input) }.onFailure { exc ->
            Log.e("Claysong", "no activity for the picker: $exc", exc)
            showNotice(StatusTone.WARN, getString(R.string.err_picker))
        }
    }

    private fun requestStoragePermissionOrPickNup() {
        if (!GameStatus.hasAllFilesAccess()) {
            pendingPickNupAfterPermission = true
            launchManageAllFilesAccessSettings()
            return
        }
        launchPicker(pickNupLauncher, arrayOf("*/*"))
    }

    private fun launchManageAllFilesAccessSettings() {
        val launched = runCatching {
            manageAllFilesAccessLauncher.launch(buildManageAllFilesAccessIntent(packageName))
        }.onFailure { Log.e("Claysong", "app all-files-access settings not available: $it", it) }.isSuccess
        if (!launched) {
            runCatching {
                manageAllFilesAccessLauncher.launch(buildManageAllFilesAccessFallbackIntent())
            }.onFailure {
                Log.e("Claysong", "all-files-access settings not available: $it", it)
                pendingPickNupAfterPermission = false
                showNotice(StatusTone.WARN, getString(R.string.err_picker))
            }
        }
    }

    private fun isPrepareStateActiveOrPaused(): Boolean {
        if (currentGameStatus == GameStatus.PREPARING ||
            currentGameStatus == GameStatus.PAUSED_THERMAL ||
            currentGameStatus == GameStatus.PAUSED
        ) return true
        val st = cachedPrepareJobState?.status
        return st != null && (st.isActive || st.isPaused)
    }

    private fun startLivenessPolling() {
        if (livenessPollingActive || isFinishing || isDestroyed) return
        livenessPollingActive = true
        livenessHandler.removeCallbacks(livenessRunnable)
        livenessHandler.postDelayed(livenessRunnable, LIVENESS_POLL_INTERVAL_MS)
    }

    private fun stopLivenessPolling() {
        livenessPollingActive = false
        livenessHandler.removeCallbacks(livenessRunnable)
    }

    private fun startShaderPrepare() {
        // (no seed: Setup builds it again from the game's files, unless the translation for this key is recorded, PrePlayCacheCheck)
        if (cachedPrePlayCheck?.missingShaderSeed ?: !ShaderCacheManager.hasShaderSeed(dataDir)) {
            openSetup(SetupWizardTabBuilder.STEP_BUILD)
            return
        }
        val driverName = ShaderCacheManager.resolveActiveDriver(settings.customTurnipDriverPath)
        val startError = PrepareJobService.startShaderPrecompile(
            context = this,
            driverName = driverName,
            dataDir = dataDir,
        )
        openPage(LauncherPage.HOME)
        if (startError != null) {
            showPrepareStartFailed(startError)
            return
        }
        startLivenessPolling()
        refreshReadinessAsync()
    }

    private fun refreshReadinessAsync() {
        val refreshHz = currentDisplayRefreshHz()
        val innerFold = isInnerFoldScreen()
        val foldable = isFoldableHardware()
        val activeDisplay = runCatching { display }.getOrNull()
        val displaySupportsHdr10 = HdrDisplayHelper.isHdr10Supported(activeDisplay)
        val autoHdrPeakNits = HdrDisplayHelper.autoHdrPeakNits(activeDisplay)
        val showsShaderReport = currentPage == LauncherPage.GRAPHICS || currentPage == LauncherPage.SETUP
        val previousReport = cachedShaderReport

        readinessJob?.cancel()
        readinessJob = lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val envFile = File(dataDir, EngineConfigWriter.ENV_FILENAME)
            if (!envFile.isFile) {
                runCatching {
                    settings.writeEnvTxt(
                        targetDir = dataDir,
                        displayRefreshHz = refreshHz,
                        isInnerFoldScreen = innerFold,
                        isFoldableDevice = foldable,
                        displaySupportsHdr10 = displaySupportsHdr10,
                        autoHdrPeakNits = autoHdrPeakNits,
                    )
                }.onFailure { Log.e("Claysong", "env.txt could not be written: $it", it) }
            }
            val restoredJob = PrepareJobService.reconcileLivenessAndState(
                context = this@MainLauncherActivity,
                dataDir = dataDir,
                internalFilesDir = filesDir,
                envFile = envFile,
            ) ?: PrepareJobService.readPersistedState(dataDir)
            val cacheDir = EngineConfigWriter.resolveCacheDir(dataDir)
            val prePlayCheck = ShaderCacheManager.checkPrePlayReady(
                dataDir = dataDir,
                internalFilesDir = filesDir,
                envFile = envFile,
                cacheDir = cacheDir,
            )
            // (the cache walk only for the page that shows it; the check above is reused, no second key query)
            val shaderReport = if (showsShaderReport) {
                ShaderCacheManager.inspect(dataDir, filesDir, envFile, precomputed = prePlayCheck)
            } else previousReport
            val hasGameLib = GameStatus.hasInstalledGameLibrary(dataDir, internalFilesDir = filesDir)
            val resolvedStatus = HomeTabBuilder.resolveStatus(
                hasStoragePermission = hasGameLib || GameStatus.hasAllFilesAccess(),
                hasGameLibrary = hasGameLib,
                hasDump = GameStatus.hasValidDumpPath(settings),
                libraryStale = false,
                prePlayReady = prePlayCheck.ready,
                missingShaderSeed = prePlayCheck.missingShaderSeed,
                jobState = restoredJob,
                inProcessPhase = PrepareJobService.state.value.phase,
            )
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                val changed = resolvedStatus != currentGameStatus ||
                    prePlayCheck != cachedPrePlayCheck ||
                    restoredJob != cachedPrepareJobState ||
                    shaderReport != cachedShaderReport
                cachedPrePlayCheck = prePlayCheck
                cachedShaderReport = shaderReport
                cachedPrepareJobState = restoredJob
                currentGameStatus = resolvedStatus
                if (lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) {
                    if (isPrepareStateActiveOrPaused()) {
                        startLivenessPolling()
                    } else {
                        stopLivenessPolling()
                    }
                }
                if (changed && (currentPage == LauncherPage.HOME || currentPage == LauncherPage.SETUP || currentPage == LauncherPage.GRAPHICS)) {
                    renderPage()
                }
            }
        }
    }

    private fun startPrepareService(action: String, foreground: Boolean) {
        val svc = Intent(this, PrepareJobService::class.java).apply {
            this.action = action
            putExtra(PrepareJobService.EXTRA_DUMP_PATH, settings.dumpPath)
            putExtra(
                PrepareJobService.EXTRA_DRIVER_NAME,
                ShaderCacheManager.resolveActiveDriver(settings.customTurnipDriverPath)
            )
        }
        runCatching { if (foreground) startForegroundService(svc) else startService(svc) }
            .onFailure { exc ->
                Log.e("Claysong", "prepare service could not be started ($action): $exc", exc)
                showPrepareStartFailed(exc)
            }
    }

    /** Android refused to start the :prepare service (background start limits, a dead system service): FAILED, Try again. */
    private fun showPrepareStartFailed(error: Throwable) {
        showNotice(
            StatusTone.DANGER,
            getString(R.string.preplay_err_start_process, error.javaClass.simpleName),
            detail = error.toString(),
        )
    }

    // --- Recompia ---

    private fun openRecompiaDetailCard() {
        recompiaDialogHandle?.dismiss()
        recompiaDialogHandle = RecompiaCardViews.showRecompiaDetailDialog(
            context = this,
            initialSnapshot = recompiaManager.snapshot.value,
            palette = activePalette,
            onOneTapInstall = { performOneTapRecompiaInstall() },
            onOpenInstalled = { launchRecompiaApp() },
            onOpenProject = { openExternalUrl(FamilyCatalog.RECOMPIA.projectUrl) },
            onOpenDiscord = { openExternalUrl(FamilyCatalog.RECOMPIA.discordUrl) },
            onDismiss = { recompiaDialogHandle = null }
        )
    }

    private fun performOneTapRecompiaInstall() {
        updatePolicyBlockReason()?.let { showNotice(StatusTone.WARN, it); return }
        lifecycleScope.launch {
            var release = recompiaManager.snapshot.value.latestRelease
            if (release == null) {
                val refreshed = recompiaManager.refreshStatus()
                release = refreshed.latestRelease
                if (release == null) {
                    showNotice(StatusTone.WARN, getString(R.string.family_no_release), detail = refreshed.errorMessage)
                    return@launch
                }
            }
            when (val result = recompiaManager.downloadVerifyAndInstall(release)) {
                is CrossInstallSessionResult.Committed -> showNotice(StatusTone.INFO, getString(R.string.family_handoff))
                is CrossInstallSessionResult.Failed -> showNotice(StatusTone.DANGER, getString(R.string.family_blocked, result.reason))
            }
        }
    }

    private fun launchRecompiaApp() {
        val launched = runCatching { recompiaManager.launchRecompia() }
            .onFailure { Log.e("Claysong", "Recompia could not be opened: $it", it) }
            .getOrDefault(false)
        if (!launched) showNotice(StatusTone.WARN, getString(R.string.family_launch_failed))
    }

    private fun openExternalUrl(url: String) {
        runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
            .onFailure {
                Log.e("Claysong", "no activity for $url: $it", it)
                showNotice(StatusTone.WARN, getString(R.string.no_browser), detail = url)
            }
    }

    // --- Game launch and frontend intents ---

    private fun handleFrontendLaunchIntent(incoming: Intent?): Boolean {
        if (incoming == null) return false
        val extrasMap = buildMap {
            val bundle = incoming.extras ?: return@buildMap
            for (key in bundle.keySet()) {
                if (key.startsWith("qa")) continue
                @Suppress("DEPRECATION")
                val v = bundle.get(key)?.toString()
                if (!v.isNullOrBlank()) put(key, v)
            }
        }
        val parsed = FrontendIntentParser.parse(
            FrontendIntentParser.RawLaunchIntent(
                action = incoming.action,
                dataUri = incoming.dataString,
                callingPackage = callingPackage,
                extras = extrasMap
            )
        )
        if (!parsed.isSafe) {
            showNotice(StatusTone.WARN, getString(R.string.err_intent), detail = parsed.rejectionReason)
            return false
        }
        if (!parsed.autoLaunch) return false
        parsed.presetOverride?.let { name ->
            PresetCatalog.PresetTier.entries.firstOrNull { it.name.equals(name, ignoreCase = true) }?.let { applyPreset(it) }
        }
        parsed.targetPath?.let { settings.dumpPath = it }
        launchGameSession()
        return true
    }

    private fun launchGameSession() {
        if (!isLaunchingGame.compareAndSet(false, true)) return
        val refreshHz = currentDisplayRefreshHz()
        val innerFold = isInnerFoldScreen()
        val foldable = isFoldableHardware()
        val activeDisplay = runCatching { display }.getOrNull()
        val displaySupportsHdr10 = HdrDisplayHelper.isHdr10Supported(activeDisplay)
        val autoHdrPeakNits = HdrDisplayHelper.autoHdrPeakNits(activeDisplay)
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            try {
                if (!GameStatus.hasInstalledGameLibrary(dataDir, internalFilesDir = filesDir)) {
                    withContext(Dispatchers.Main) {
                        if (!isFinishing && !isDestroyed) {
                            openPage(LauncherPage.HOME)
                            showNotice(StatusTone.WARN, getString(R.string.home_note_setup), title = getString(R.string.home_status_setup))
                        }
                    }
                    return@launch
                }
                val envFile = runCatching {
                    settings.writeEnvTxt(
                        targetDir = dataDir,
                        displayRefreshHz = refreshHz,
                        isInnerFoldScreen = innerFold,
                        isFoldableDevice = foldable,
                        displaySupportsHdr10 = displaySupportsHdr10,
                        autoHdrPeakNits = autoHdrPeakNits
                    )
                }.getOrElse { exc ->
                    Log.e("Claysong", "env.txt could not be written: $exc", exc)
                    withContext(Dispatchers.Main) {
                        if (!isFinishing && !isDestroyed) {
                            showNotice(StatusTone.DANGER, getString(R.string.err_env, exc.message.orEmpty()))
                        }
                    }
                    return@launch
                }
                val cacheDir = EngineConfigWriter.resolveCacheDir(dataDir)
                val cacheCheck = ShaderCacheManager.checkPrePlayReady(
                    dataDir = dataDir,
                    internalFilesDir = filesDir,
                    envFile = envFile,
                    cacheDir = cacheDir,
                )
                val persistedJob = PrepareJobService.reconcileLivenessAndState(
                    context = this@MainLauncherActivity,
                    dataDir = dataDir,
                    internalFilesDir = filesDir,
                    envFile = envFile,
                ) ?: PrepareJobService.readPersistedState(dataDir)
                val resolvedStatus = HomeTabBuilder.resolveStatus(
                    hasStoragePermission = true,
                    hasGameLibrary = true,
                    hasDump = GameStatus.hasValidDumpPath(settings),
                    libraryStale = false,
                    prePlayReady = cacheCheck.ready,
                    missingShaderSeed = cacheCheck.missingShaderSeed,
                    jobState = persistedJob,
                    inProcessPhase = PrepareJobService.state.value.phase,
                )
                withContext(Dispatchers.Main) {
                    if (isFinishing || isDestroyed) return@withContext
                    cachedPrePlayCheck = cacheCheck
                    cachedPrepareJobState = persistedJob
                    currentGameStatus = resolvedStatus
                    if (resolvedStatus != GameStatus.READY || !cacheCheck.ready) {
                        openPage(LauncherPage.HOME)
                        val isRebuild = resolvedStatus == GameStatus.NEEDS_REBUILD
                        // (the engine's reason is English and technical: the log keeps it, the player gets the translated note)
                        if (cacheCheck.reason.isNotBlank()) Log.i("Claysong", "play refused: ${cacheCheck.reason}")
                        showNotice(
                            if (isRebuild) StatusTone.WARN else StatusTone.INFO,
                            when {
                                isRebuild -> getString(R.string.home_note_needs_rebuild)
                                (cacheCheck.statusSnapshot?.cutShort ?: 0) > 0 -> getString(R.string.preplay_status_cut_short)
                                else -> getString(R.string.home_note_needs_prepare)
                            },
                            title = if (isRebuild) getString(R.string.home_status_needs_rebuild)
                            else getString(R.string.home_status_needs_prepare),
                        )
                        return@withContext
                    }
                    settings.lastPlayedEpochMs = System.currentTimeMillis()
                    DonationPrompt.onGameLaunched(settings)
                    io.github.claysong.android.LastGameExit.markSeen(this@MainLauncherActivity)
                    val gameIntent = Intent().apply {
                        setClassName(packageName, GAME_ACTIVITY_CLASS)
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)   // (its own task: see the manifest)
                        putExtra(EXTRA_DATA_DIR, dataDir.absolutePath)
                        putExtra(EXTRA_REFRESH_HZ, refreshHz)
                        putExtra(EXTRA_IS_INNER_FOLD, innerFold)
                    }
                    runCatching { startActivity(gameIntent) }.onFailure { exc ->
                        Log.e("Claysong", "game activity could not start: $exc", exc)
                        showNotice(StatusTone.DANGER, getString(R.string.err_launch, exc.message.orEmpty()))
                    }
                }
            } finally {
                isLaunchingGame.set(false)
            }
        }
    }

    // --- Pickers and verification ---

    private fun handlePickedNupDocument(uri: Uri) {
        isVerifyingFiles = true
        renderPage()
        launchVerification(DumpVerifier.DumpKind.NUP_FILE) {
            runCatching { contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
            val directFile = resolveDirectReadableFileFromUri(this@MainLauncherActivity, uri)
            if (directFile != null) {
                val result = runCatching {
                    DumpVerifier.verify(directFile)
                }.getOrElse { exc -> unreadableDump(DumpVerifier.DumpKind.NUP_FILE, exc) }
                withContext(Dispatchers.Main) { finishVerification(result, directFile.absolutePath) }
                return@launchVerification
            }

            val doc = DocumentFile.fromSingleUri(this@MainLauncherActivity, uri)
            val name = sanitizeDocumentName(doc?.name) ?: "selected_dump.nup"
            val dumpsDir = File(dataDir, "dumps").apply { mkdirs() }
            val stagedFile = File(dumpsDir, name)
            val result = try {
                val expectedSize = runCatching { doc?.length() ?: -1L }.getOrDefault(-1L)
                if (expectedSize > 0L) {
                    val availableBytes = runCatching { StatFs(dumpsDir.absolutePath).availableBytes }
                        .getOrDefault(Long.MAX_VALUE)
                    if (availableBytes < expectedSize) {
                        throw java.io.IOException(
                            "No space left to copy $name ($expectedSize bytes required, $availableBytes bytes available)"
                        )
                    }
                }
                val inputStream = contentResolver.openInputStream(uri)
                    ?: throw java.io.IOException("Unable to open selected document: $name")
                inputStream.use { input ->
                    FileOutputStream(stagedFile).use { output -> input.copyTo(output, bufferSize = 65536) }
                }
                DumpVerifier.verify(stagedFile)
            } catch (t: Throwable) {
                runCatching { if (stagedFile.exists()) stagedFile.delete() }
                unreadableDump(DumpVerifier.DumpKind.NUP_FILE, t)
            }
            withContext(Dispatchers.Main) { finishVerification(result, stagedFile.absolutePath) }
        }
    }

    private fun handlePickedDumpTree(uri: Uri) {
        isVerifyingFiles = true
        renderPage()
        launchVerification(DumpVerifier.DumpKind.EXTRACTED_FOLDER) {
            runCatching { contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
            val tree = DocumentFile.fromTreeUri(this@MainLauncherActivity, uri)
            val stagingDir = File(dataDir, "dumps/extracted").apply {
                deleteRecursively()
                mkdirs()
            }
            if (tree != null) copyDocumentTreeToDir(tree, stagingDir)
            val result = DumpVerifier.verify(stagingDir)
            withContext(Dispatchers.Main) { finishVerification(result, stagingDir.absolutePath) }
        }
    }

    /**
     * Runs a dump verification; any error (storage access revoked mid-copy, a full disk, an interrupted import) ends it as
     * UNREADABLE (err_dump_unreadable) instead of leaving the "Checking files" spinner forever.
     */
    private fun launchVerification(kind: DumpVerifier.DumpKind, block: suspend kotlinx.coroutines.CoroutineScope.() -> Unit) {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            try {
                block()
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (t: Throwable) {
                withContext(Dispatchers.Main) { finishVerification(unreadableDump(kind, t), "") }
            }
        }
    }

    private fun unreadableDump(kind: DumpVerifier.DumpKind, error: Throwable): DumpVerifier.VerificationResult {
        Log.e("Claysong", "game files could not be read: $error", error)
        return DumpVerifier.VerificationResult(
            valid = false,
            kind = kind,
            detectedTitleId = null,
            detectedUpdateVersion = null,
            totalSizeBytes = 0L,
            fileCount = 0,
            errorCode = if (io.github.claysong.android.DiskFull.error(error)) DumpVerifier.ErrorCode.NO_SPACE
            else DumpVerifier.ErrorCode.UNREADABLE,
            userMessage = error.message ?: error.javaClass.simpleName
        )
    }

    private fun finishVerification(result: DumpVerifier.VerificationResult, path: String) {
        if (isFinishing || isDestroyed) return
        isVerifyingFiles = false
        lastDumpVerification = result
        if (result.valid) {
            settings.dumpPath = path
        }
        renderPage()
    }

    private fun handleImportPcSaveTree(uri: Uri) {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val tree = DocumentFile.fromTreeUri(this@MainLauncherActivity, uri)
            val tempDir = File(cacheDir, "pc_save_import_${System.currentTimeMillis()}").apply { mkdirs() }
            val outcome: Notice = try {
                if (tree == null) {
                    Notice(StatusTone.WARN, getString(R.string.saves_import_unreadable))
                } else {
                    copyDocumentTreeToDir(tree, tempDir)
                    val imported = saveManager.importPcSave(tempDir)
                    Notice(StatusTone.OK, resources.getQuantityString(R.plurals.saves_import_done, imported, imported))
                }
            } catch (exc: Exception) {
                Log.e("Claysong", "PC save import failed: $exc", exc)
                Notice(StatusTone.DANGER, getString(R.string.saves_import_failed, exc.message ?: exc.javaClass.simpleName))
            } finally {
                tempDir.deleteRecursively()
            }
            val updated = runCatching { saveManager.listBackups() }.getOrDefault(cachedBackups)
            withContext(Dispatchers.Main) {
                cachedBackups = updated
                if (isFinishing || isDestroyed) return@withContext
                showNotice(outcome.tone, outcome.message)
            }
        }
    }

    private fun handleImportPreparedPackTree(uri: Uri) {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val tree = DocumentFile.fromTreeUri(this@MainLauncherActivity, uri)
            val tempDir = File(cacheDir, "pack_import_${System.currentTimeMillis()}").apply { mkdirs() }
            val result = try {
                if (tree == null) {
                    null
                } else {
                    copyDocumentTreeToDir(tree, tempDir)
                    val imported = PackImporter.importFromDirectory(tempDir, dataDir, filesDir)
                    if (imported is PackImporter.ImportResult.Success) {
                        val nativeLibDir = applicationInfo?.nativeLibraryDir?.takeIf { it.isNotBlank() }?.let(::File)
                        runCatching { PackImporter.ensureTurnipDriverSymlinks(filesDir, nativeLibDir) }
                    }
                    imported
                }
            } catch (exc: Exception) {
                Log.e("Claysong", "pack import failed: $exc", exc)
                PackImporter.ImportResult.Failed(exc.message ?: exc.javaClass.simpleName)
            } finally {
                tempDir.deleteRecursively()
            }
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                when (result) {
                    null -> showNotice(StatusTone.WARN, getString(R.string.import_unreadable))
                    is PackImporter.ImportResult.Success -> {
                        settings.onboardingComplete = true
                        renderPage()
                    }
                    is PackImporter.ImportResult.Failed -> {
                        showNotice(StatusTone.DANGER, getString(R.string.import_failed_body), getString(R.string.import_failed_title),
                            getString(R.string.details_prefix, result.reason))
                    }
                }
            }
        }
    }

    private fun handleImportShaderCacheZip(uri: Uri) {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val tempZip = File(cacheDir, "shader_cache_import_${System.currentTimeMillis()}.zip")
            val result: ShaderCacheManager.ImportResult? = try {
                val inputStream = contentResolver.openInputStream(uri)
                if (inputStream == null) {
                    null
                } else {
                    inputStream.use { input ->
                        FileOutputStream(tempZip).use { output -> input.copyTo(output, bufferSize = 65536) }
                    }
                    ShaderCacheManager.importFromZip(tempZip, dataDir, filesDir)
                }
            } catch (exc: Exception) {
                Log.e("Claysong", "shader cache import failed: $exc", exc)
                ShaderCacheManager.ImportResult.Failed(exc.message ?: exc.javaClass.simpleName)
            } finally {
                runCatching { if (tempZip.exists()) tempZip.delete() }
            }
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                when (result) {
                    null -> showNotice(StatusTone.WARN, getString(R.string.shader_import_unreadable))
                    is ShaderCacheManager.ImportResult.Success ->
                        showNotice(StatusTone.OK, getString(R.string.shader_import_done, result.extractedFiles))
                    is ShaderCacheManager.ImportResult.Failed ->
                        showNotice(StatusTone.DANGER, getString(R.string.shader_import_failed, result.reason))
                }
            }
        }
    }

    private fun sanitizeDocumentName(rawName: String?): String? {
        if (rawName.isNullOrBlank()) return null
        val base = File(rawName.replace('\\', '/')).name.trim()
        if (base.isEmpty() || base == "." || base == "..") return null
        return base
    }

    private fun copyDocumentTreeToDir(tree: DocumentFile, destDir: File): Int {
        destDir.mkdirs()
        var count = 0
        for (child in tree.listFiles()) {
            val name = sanitizeDocumentName(child.name) ?: continue
            if (child.isDirectory) {
                count += copyDocumentTreeToDir(child, File(destDir, name))
            } else if (child.isFile) {
                runCatching {
                    val stream = contentResolver.openInputStream(child.uri) ?: return@runCatching
                    stream.use { input -> FileOutputStream(File(destDir, name)).use { output -> input.copyTo(output, bufferSize = 65536) } }
                    count++
                }.onFailure { Log.e("Claysong", "could not copy ${child.name}: $it", it) }
            }
        }
        return count
    }

    // --- Saves, caches and diagnostics ---

    private fun performBackupSaves() {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val result = runCatching { saveManager.createTimestampedBackup("manual") }
            val updated = if (result.isSuccess) runCatching { saveManager.listBackups() }.getOrDefault(cachedBackups) else cachedBackups
            withContext(Dispatchers.Main) {
                cachedBackups = updated
                if (isFinishing || isDestroyed) return@withContext
                result.onSuccess { entry ->
                    showNotice(StatusTone.OK, resources.getQuantityString(R.plurals.saves_backup_done, entry.fileCount, entry.fileCount))
                }.onFailure { exc ->
                    showNotice(StatusTone.DANGER, getString(R.string.saves_backup_failed, exc.message ?: exc.javaClass.simpleName))
                }
            }
        }
    }

    private fun confirmRestore(entry: SaveManager.BackupEntry) {
        val label = SavesPageBuilder.stampMillis(entry.createdAtIso)?.let { LauncherUiHelpers.formatDateTime(this, it) } ?: entry.createdAtIso
        LauncherUiHelpers.confirm(
            this,
            getString(R.string.saves_restore_title),
            getString(R.string.saves_restore_body, label),
            getString(R.string.saves_restore),
            trackDialog = ::trackDialog
        ) {
            lifecycleScope.launch(io.github.claysong.android.SafeIo) {
                val outcome = runCatching { saveManager.restoreBackup(entry.directory) }
                val updated = runCatching { saveManager.listBackups() }.getOrDefault(cachedBackups)
                withContext(Dispatchers.Main) {
                    cachedBackups = updated
                    if (isFinishing || isDestroyed) return@withContext
                    outcome.onSuccess { showNotice(StatusTone.OK, getString(R.string.saves_restore_done)) }
                        .onFailure { exc -> showNotice(StatusTone.DANGER, getString(R.string.saves_restore_failed, exc.message ?: exc.javaClass.simpleName)) }
                }
            }
        }
    }

    private fun refreshBackupsAsync() {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val loaded = runCatching { saveManager.listBackups() }.getOrDefault(emptyList())
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                if (loaded != cachedBackups) {
                    cachedBackups = loaded
                    if (currentPage == LauncherPage.SAVES || currentPage == LauncherPage.HOME) renderPage()
                }
            }
        }
    }

    /**
     * Writes env.txt from the settings. [guarded]: a change that would move the shader cache key off the prepared cache to
     * a key with no prepared cache of its own asks first ([CacheKeyGuard]); Cancel puts the
     * settings back.
     */
    private fun scheduleWriteEnvTxt(debounceMs: Long = 180L, guarded: Boolean = true) {
        val refreshHz = currentDisplayRefreshHz()
        val innerFold = isInnerFoldScreen()
        val foldable = isFoldableHardware()
        val activeDisplay = runCatching { display }.getOrNull()
        val displaySupportsHdr10 = HdrDisplayHelper.isHdr10Supported(activeDisplay)
        val autoHdrPeakNits = HdrDisplayHelper.autoHdrPeakNits(activeDisplay)
        val changeLabel = pendingChangeLabel ?: getString(R.string.reprepare_confirm_these_settings)
        pendingChangeLabel = null
        envWriteJob?.cancel()
        envWriteJob = lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            if (debounceMs > 0L) delay(debounceMs)
            val decision = if (!guarded) CacheKeyGuard.Decision.APPLY else runCatching {
                val candidate = settings.renderEnvTxt(
                    targetDir = dataDir,
                    displayRefreshHz = refreshHz,
                    isInnerFoldScreen = innerFold,
                    isFoldableDevice = foldable,
                    displaySupportsHdr10 = displaySupportsHdr10,
                    autoHdrPeakNits = autoHdrPeakNits
                )
                CacheKeyGuard.check(dataDir, candidate, internalFilesDir = filesDir)
            }.getOrElse {
                Log.w("Claysong", "cache key check failed, applying: $it")
                CacheKeyGuard.Decision.APPLY
            }
            if (decision != CacheKeyGuard.Decision.APPLY) {
                withContext(Dispatchers.Main) {
                    if (!isFinishing && !isDestroyed) confirmCacheKeyChange(changeLabel, decision)
                }
                return@launch
            }
            confirmedSettings = settings.snapshot()
            runCatching {
                settings.writeEnvTxt(
                    targetDir = dataDir,
                    displayRefreshHz = refreshHz,
                    isInnerFoldScreen = innerFold,
                    isFoldableDevice = foldable,
                    displaySupportsHdr10 = displaySupportsHdr10,
                    autoHdrPeakNits = autoHdrPeakNits
                )
            }.onFailure { exc ->
                Log.e("Claysong", "env.txt could not be written: $exc", exc)
                withContext(Dispatchers.Main) {
                    if (!isFinishing && !isDestroyed) showNotice(StatusTone.DANGER, getString(R.string.err_env, exc.message.orEmpty()))
                }
            }
            withContext(Dispatchers.Main) {
                if (!isFinishing && !isDestroyed) refreshReadinessAsync()
            }
        }
    }

    private fun confirmCacheKeyChange(label: String, decision: CacheKeyGuard.Decision) {
        if (cacheKeyDialogOpen) return
        cacheKeyDialogOpen = true
        LauncherUiHelpers.confirm(
            this,
            getString(R.string.reprepare_confirm_title, label),
            getString(
                if (decision == CacheKeyGuard.Decision.CONFIRM_REPLACE) R.string.reprepare_confirm_body_replace
                else R.string.reprepare_confirm_body
            ),
            getString(R.string.reprepare_confirm_ok),
            getString(R.string.reprepare_confirm_cancel),
            trackDialog = ::trackDialog,
            onCancel = {
                cacheKeyDialogOpen = false
                settings.restore(confirmedSettings)
                renderPage()
            }
        ) {
            cacheKeyDialogOpen = false
            // (the current cache's finished prepare is recorded as setup-<key>.json before the new prepare rewrites its status)
            io.github.claysong.android.prepare.PreparedSetups.recordFinished(EngineConfigWriter.resolveCacheDir(dataDir))
            scheduleWriteEnvTxt(debounceMs = 0L, guarded = false)
            startShaderPrepare()
        }
    }

    private fun confirmClearCaches() {
        LauncherUiHelpers.confirm(
            this,
            getString(R.string.about_clear_title),
            getString(R.string.about_clear_body),
            getString(R.string.about_clear_confirm),
            trackDialog = ::trackDialog
        ) { clearShaderAndMesaCaches() }
    }

    private fun clearShaderAndMesaCaches() {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            ShaderCacheManager.clearCache(dataDir, filesDir)
            runCatching {
                val legacyCache = File(cacheDir, "mesa_shader_cache")
                if (legacyCache.exists()) legacyCache.deleteRecursively()
            }
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                refreshReadinessAsync()
                showNotice(StatusTone.OK, getString(R.string.about_cleared))
            }
        }
    }

    private fun reclaimShaderSeedStorage() {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val reclaimed = ShaderCacheManager.reclaimShaderSeedIfPrepared(dataDir)
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                if (reclaimed > 0L) {
                    val mb = ((reclaimed + 524_288L) / 1_048_576L).coerceAtLeast(1L)
                    showNotice(StatusTone.OK, getString(R.string.shader_reclaim_done, mb))
                } else {
                    showNotice(StatusTone.INFO, getString(R.string.shader_reclaim_skipped))
                }
            }
        }
    }

    private fun shareDiagnosticsBundle() {
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val bundleResult = runCatching {
                val (profile, report) = LauncherUiHelpers.probeDeviceReadiness(this@MainLauncherActivity, dataDir)
                val readinessSummary = buildString {
                    appendLine("Claysong v${BuildConfig.VERSION_NAME} (code ${BuildConfig.VERSION_CODE})")
                    appendLine("SoC: ${profile.socName}")
                    appendLine("RAM: ${"%.1f".format(report.ramGb)} GB")
                    appendLine("Free Storage: ${"%.1f".format(report.freeStorageGb)} GB")
                    appendLine("Page Size: ${profile.pageSizeBytes} bytes")
                    appendLine("Status: ${report.overallStatus} (${report.tier})")
                    for (check in report.checks) appendLine("- [${check.severity}] ${check.title}: ${check.message}")
                }
                val diagDir = File(cacheDir, "diagnostics").apply { mkdirs() }
                diagDir.listFiles()?.filter { it.isFile && it.name.endsWith(".zip") }?.forEach { runCatching { it.delete() } }
                val zipFile = File(diagDir, "claysong_diagnostics_${System.currentTimeMillis()}.zip")
                LogScrubber.createDiagnosticsBundle(dataDir = dataDir, outputZip = zipFile, readinessSummary = readinessSummary)
                zipFile
            }
            withContext(Dispatchers.Main) {
                if (isFinishing || isDestroyed) return@withContext
                bundleResult.mapCatching { zipFile ->
                    val uri = FileProvider.getUriForFile(this@MainLauncherActivity, "${BuildConfig.APPLICATION_ID}.fileprovider", zipFile)
                    val share = Intent(Intent.ACTION_SEND).apply {
                        type = "application/zip"
                        putExtra(Intent.EXTRA_SUBJECT, getString(R.string.diag_subject))
                        putExtra(Intent.EXTRA_STREAM, uri)
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    }
                    startActivity(Intent.createChooser(share, getString(R.string.action_share_diagnostics)))
                }.onFailure { exc ->
                    showNotice(StatusTone.DANGER, getString(R.string.diag_failed, exc.message ?: exc.javaClass.simpleName))
                }
            }
        }
    }

    // --- Updates ---

    private fun updatePolicy() = DownloadPolicy(wifiOnly = settings.wifiOnlyUpdates, allowMetered = !settings.wifiOnlyUpdates)

    /** Null when the Wi-Fi only and battery rules allow a request (Claysong updates and Recompia), else the reason to show. */
    private fun updatePolicyBlockReason(): String? {
        val policy = updatePolicy()
        if (mirrorResolver.checkPolicy(policy) is PolicyCheckResult.Allowed) return null
        val state = AndroidDevicePolicyProvider(this).currentState()
        return when {
            !state.isConnected -> getString(R.string.upd_block_no_network)
            policy.wifiOnly && (!state.isWifi || state.isMetered) -> getString(R.string.upd_block_wifi_only)
            else -> getString(R.string.upd_block_battery, policy.minBatteryPct)
        }
    }

    private fun checkForClaysongUpdates() {
        if (updateState == UpdateState.Checking) return
        updateState = UpdateState.Checking
        renderPage()
        lifecycleScope.launch(io.github.claysong.android.SafeIo) {
            val policy = updatePolicy()
            val blocked = updatePolicyBlockReason()
            val result: UpdateState = if (blocked != null) UpdateState.Offline(blocked) else try {
                val (_, rawManifest) = mirrorResolver.fetchTextWithFailover("manifest.json", policy)
                val (_, rawEnvelope) = mirrorResolver.fetchTextWithFailover("manifest.minisig.json", policy)
                val verification = manifestVerifier.verify(
                    rawManifestJson = rawManifest,
                    rawEnvelopeJson = rawEnvelope,
                    installedVersionCode = BuildConfig.VERSION_CODE,
                    installedAppVersion = BuildConfig.VERSION_NAME,
                    installedPackFormatVersion = 1,
                    currentMirrorListVersion = mirrorResolver.mirrorListVersion,
                    allowSameVersion = true
                )
                if (verification.ok) {
                    val manifest = ManifestJson.parseManifest(rawManifest)
                    if (verification.mirrorListUpdated) mirrorResolver.applyVerifiedMirrorList(manifest)
                    if (manifest.versionCode > BuildConfig.VERSION_CODE) UpdateState.Available(manifest.releaseVersion) else UpdateState.Current
                } else {
                    UpdateState.Blocked(verification.reason.orEmpty())
                }
            } catch (exc: Exception) {
                Log.e("Claysong", "update check failed: $exc", exc)
                UpdateState.Offline(exc.message ?: exc.javaClass.simpleName)
            }
            withContext(Dispatchers.Main) {
                updateState = result
                if (!isFinishing && !isDestroyed) renderPage()
            }
        }
    }

    // --- Helpers ---

    private fun applyPreset(tier: PresetCatalog.PresetTier) {
        val (profile, _) = LauncherUiHelpers.probeDeviceReadiness(this, dataDir)
        settings.applyPresetTier(tier, LauncherUiHelpers.detectDeviceClass(profile.socName), currentDisplayRefreshHz())
        pendingChangeLabel = SettingsTabBuilder.presetLabel(this, tier)
        scheduleWriteEnvTxt(debounceMs = 0L)
    }

    private fun currentDisplayRefreshHz(): Int {
        val rate = runCatching { display?.mode?.refreshRate ?: 60f }.getOrDefault(60f)
        return rate.roundToInt().coerceAtLeast(60)
    }

    private fun supportedDisplayRefreshRatesHz(): List<Int> {
        val rates = runCatching {
            val activeDisplay = display ?: return@runCatching emptyList()
            val activeMode = activeDisplay.mode
            (activeDisplay.supportedModes ?: emptyArray())
                .filter { mode ->
                    activeMode == null ||
                        (mode.physicalWidth == activeMode.physicalWidth && mode.physicalHeight == activeMode.physicalHeight)
                }
                .map { it.refreshRate.roundToInt() }
                .filter { it >= 24 }
                .distinct()
                .sorted()
        }.getOrDefault(emptyList())
        return rates.ifEmpty { listOf(currentDisplayRefreshHz()) }
    }

    private fun isFoldableHardware(): Boolean {
        if (packageManager.hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE)) return true
        val builtInDisplays = getSystemService(DisplayManager::class.java)?.displays?.count {
            it.displayId == Display.DEFAULT_DISPLAY || it.name.contains("Built-in", ignoreCase = true)
        } ?: 1
        return builtInDisplays > 1
    }

    private fun isInnerFoldScreen(): Boolean {
        val density = resources.displayMetrics.density.coerceAtLeast(1f)
        val bounds = windowManager.currentWindowMetrics.bounds
        return minOf(bounds.width(), bounds.height()) / density >= 600f
    }

    private fun defaultReleaseMirrors(): List<MirrorEndpoint> = listOf(
        MirrorEndpoint(
            type = MirrorType.GITHUB,
            baseUrl = "https://github.com/Copexit/claysong/releases/latest/download",
            name = "Primary GitHub Releases"
        ),
        MirrorEndpoint(
            type = MirrorType.FORGEJO,
            baseUrl = "https://codeberg.org/claysong/claysong/releases/download/latest",
            name = "Codeberg Mirror"
        )
    )

    private fun defaultPinnedUpdaterKeys(): List<PinnedPublicKey> = listOf(
        PinnedPublicKey(
            keyId = "0000000000000000",
            publicKeyB64 = UPDATER_RELEASE_KEY_B64,
            role = "release",
            revoked = false
        )
    )

    companion object {
        /** The pinned release key; still the all-zero placeholder, so no manifest can verify. */
        private const val UPDATER_RELEASE_KEY_B64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="

        /** False while [UPDATER_RELEASE_KEY_B64] is the placeholder: About hides the Updates section that could never offer one. */
        val updaterKeyPinned: Boolean get() = UPDATER_RELEASE_KEY_B64.trimEnd('=').any { it != 'A' }

        private const val STATE_STACK = "state_page_stack"
        private const val STATE_WIZARD_STEP = "state_wizard_step"
        private const val STATE_SETUP_ENTRY = "state_setup_entry"
        private const val STATE_UPDATE = "state_update"
        private const val STATE_RECOMPIA_DIALOG_OPEN = "state_recompia_dialog_open"

        private const val GAME_ACTIVITY_CLASS = "io.github.claysong.android.game.ClaysongGameActivity"

        internal fun isLauncherIconIntent(intent: Intent?): Boolean =
            intent?.action == Intent.ACTION_MAIN && intent.hasCategory(Intent.CATEGORY_LAUNCHER)

        /** The task of a running game (not a finished one left in Recents), or null. */
        internal fun runningGameTask(am: ActivityManager?): ActivityManager.AppTask? =
            am?.appTasks?.firstOrNull { task ->
                runCatching { task.taskInfo.let { it.isRunning && it.baseActivity?.className == GAME_ACTIVITY_CLASS } }
                    .getOrDefault(false)
            }
        private const val LIVENESS_POLL_INTERVAL_MS = 2_000L
        private val LIVE_PROGRESS_TAGS: Set<Any?> = setOf(HomeTabBuilder.TAG_PREPARE_CARD, HomeTabBuilder.TAG_STATUS_PILLS_GROUP)
        const val EXTRA_DATA_DIR = "extra_data_dir"
        const val EXTRA_REFRESH_HZ = "extra_refresh_hz"
        const val EXTRA_IS_INNER_FOLD = "extra_is_inner_fold"

        private const val EXTERNAL_STORAGE_AUTHORITY = "com.android.externalstorage.documents"

        internal fun buildManageAllFilesAccessIntent(packageName: String): Intent =
            Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:$packageName"))

        internal fun buildManageAllFilesAccessFallbackIntent(): Intent =
            Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)

        internal fun defaultPrimaryStorageRoots(): List<File> = buildList {
            add(File("/storage/emulated/0"))
            runCatching { Environment.getExternalStorageDirectory() }.getOrNull()?.let { root ->
                if (root.absolutePath != "/storage/emulated/0") add(root)
            }
        }

        internal fun resolveExternalStorageDocumentCandidates(
            context: Context,
            uri: Uri,
            primaryStorageRoots: List<File> = defaultPrimaryStorageRoots(),
        ): List<File> {
            if (uri.authority != EXTERNAL_STORAGE_AUTHORITY) return emptyList()
            val docId = runCatching {
                if (DocumentsContract.isDocumentUri(context, uri)) {
                    DocumentsContract.getDocumentId(uri)
                } else {
                    val segs = uri.pathSegments
                    when {
                        segs.size >= 2 && segs[0] == "document" -> segs.drop(1).joinToString("/")
                        segs.size >= 4 && segs[0] == "tree" && segs[2] == "document" -> segs.drop(3).joinToString("/")
                        else -> null
                    }
                }
            }.getOrNull() ?: return emptyList()
            val parts = docId.split(":", limit = 2)
            if (parts.size < 2) return emptyList()
            val type = parts[0].trim()
            val relPath = parts[1].trimStart('/')
            if (relPath.isEmpty()) return emptyList()
            return if (type.equals("primary", ignoreCase = true)) {
                primaryStorageRoots.map { File(it, relPath) }
            } else if (type.isNotBlank()) {
                listOf(File("/storage/$type", relPath))
            } else {
                emptyList()
            }
        }

        /**
         * Resolves a picked `.nup` document [uri] to a directly readable on-device [File] so
         * 25 GB dumps can be verified and used in-place without copying them into app storage.
         */
        fun resolveDirectReadableFileFromUri(
            context: Context,
            uri: Uri,
            primaryStorageRoots: List<File> = defaultPrimaryStorageRoots(),
        ): File? {
            if (uri.scheme.equals("file", ignoreCase = true)) {
                return uri.path?.let(::File)?.takeIf { it.isFile && it.canRead() }
            }
            val externalCandidates = resolveExternalStorageDocumentCandidates(context, uri, primaryStorageRoots)
            externalCandidates.firstOrNull { it.isFile && it.canRead() }?.let { return it }

            return runCatching {
                context.contentResolver.openFileDescriptor(uri, "r")?.use { pfd ->
                    val resolved = Os.readlink("/proc/self/fd/${pfd.fd}")
                    if (resolved.startsWith("/storage/") || resolved.startsWith("/sdcard/")) {
                        File(resolved).takeIf { it.isFile && it.canRead() }
                    } else {
                        null
                    }
                }
            }.getOrNull()
        }
    }
}
