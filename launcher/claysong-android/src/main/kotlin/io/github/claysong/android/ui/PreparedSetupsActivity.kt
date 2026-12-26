// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.net.Uri
import android.os.Bundle
import android.text.format.Formatter
import android.view.View
import android.widget.LinearLayout
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.documentfile.provider.DocumentFile
import androidx.lifecycle.lifecycleScope
import io.github.claysong.android.EngineApiBridge
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.SafeIo
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.PreparedSetups
import io.github.claysong.android.prepare.PreparedSetups.State
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/** Settings > Prepared setups: every prepared shader cache, its size and state, delete / finish / import. */
class PreparedSetupsActivity : AppCompatActivity() {
    private val H = LauncherUiHelpers
    private lateinit var dataDir: File
    private val setupsDir get() = PreparedSetups.cacheDir(dataDir)
    private var live: EngineApiBridge.LiveCacheKey? = null
    private var presetKeys: Map<String, PresetCatalog.PresetTier> = emptyMap()

    private val pickFolder = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) importFrom(uri)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        dataDir = getExternalFilesDir(null) ?: filesDir
        window.decorView.setBackgroundColor(ClaysongDesignTokens.current.bg)
        reload()
    }

    private fun size(bytes: Long) = Formatter.formatShortFileSize(this, bytes)

    private fun io(work: () -> Unit) {
        lifecycleScope.launch(SafeIo) {
            work()
            live = PreparedSetups.liveKey(dataDir, filesDir)
            presetKeys = PreparedSetups.presetKeys(dataDir, filesDir)
            val setups = PreparedSetups.scan(setupsDir, live, presetKeys)
            withContext(Dispatchers.Main) { if (!isFinishing && !isDestroyed) render(setups) }
        }
    }

    private fun reload() = io {}

    private fun render(setups: List<PreparedSetups.Setup>) {
        val palette = ClaysongDesignTokens.current
        val header = H.pageHeader(this, getString(R.string.setups_title), palette) { finish() }
        setContentView(H.page(this, header) {
            addView(H.text(this@PreparedSetupsActivity,
                getString(R.string.setups_used, size(setups.sumOf { it.bytes }), size(dataDir.usableSpace)),
                TextStyle.BODY_SMALL, palette.textSecondary))
            val junk = PreparedSetups.cleanupCandidates(setups)
            if (junk.isNotEmpty()) {
                addView(H.fullWidth(H.button(this@PreparedSetupsActivity, getString(R.string.setups_cleanup), ButtonKind.SECONDARY,
                    palette, R.drawable.ic_cs_trash) {
                    confirm(getString(R.string.setups_cleanup_confirm, junk.size, size(junk.sumOf { it.bytes })),
                        getString(R.string.setups_cleanup)) {
                        io { PreparedSetups.cleanup(setupsDir, setups) }
                    }
                }, topMarginDp = 8))
            }
            if (setups.isEmpty()) addView(H.note(this@PreparedSetupsActivity, getString(R.string.setups_empty), palette))
            setups.forEach {
                addView(H.spacer(this@PreparedSetupsActivity, 8))
                addView(row(it))
            }
            addView(H.fullWidth(H.button(this@PreparedSetupsActivity, getString(R.string.setups_import), ButtonKind.QUIET,
                palette, R.drawable.ic_cs_folder) { pickFolder.launch(null) }, topMarginDp = 12))
        })
    }

    private fun row(s: PreparedSetups.Setup): View {
        val palette = ClaysongDesignTokens.current
        val state = getString(when (s.state) {
            State.READY -> R.string.setups_ready
            State.PARTIAL -> R.string.setups_partial
            State.STALE -> R.string.setups_stale
        })
        val title = PreparedSetups.label(this, s.tier) + if (s.current) " · " + getString(R.string.setups_current) else ""
        return H.glassCard(this, palette) {
            addView(H.text(this@PreparedSetupsActivity, title, TextStyle.TITLE, palette.textPrimary))
            addView(H.note(this@PreparedSetupsActivity,
                getString(R.string.setups_detail, state, size(s.bytes), H.formatAgo(s.lastUsedMs)), palette))
            addView(LinearLayout(this@PreparedSetupsActivity).apply {
                orientation = LinearLayout.HORIZONTAL
                val canPrepare = s.state == State.PARTIAL && (s.current || s.tier != null) &&
                    ShaderCacheManager.hasShaderSeed(dataDir)
                if (canPrepare) {
                    addView(H.button(this@PreparedSetupsActivity, getString(R.string.setups_finish), ButtonKind.PRIMARY, palette) {
                        finishPrepare(s)
                    })
                }
                addView(H.button(this@PreparedSetupsActivity, getString(R.string.setups_delete), ButtonKind.QUIET, palette,
                    R.drawable.ic_cs_trash) {
                    val msg = if (s.current) getString(R.string.setups_delete_current_confirm)
                    else getString(R.string.setups_delete_confirm, size(s.bytes))
                    confirm(msg, getString(R.string.setups_delete)) { io { PreparedSetups.delete(setupsDir, s.key) } }
                })
            })
        }
    }

    private fun confirm(message: String, verb: String, onYes: () -> Unit) =
        H.confirm(this, getString(R.string.setups_title), message, verb, onConfirm = onYes)

    /** Starts the normal prepare; for another preset's setup it switches to that preset first. */
    private fun finishPrepare(s: PreparedSetups.Setup) {
        val settings = ClaysongSettingsStore(this)
        if (!s.current) s.tier?.let {
            // (this phone's class, as choosing the preset in Settings does: Optimized is 45 / 50 / 55% by class)
            val (profile, _) = LauncherUiHelpers.probeDeviceReadiness(this, dataDir)
            settings.applyPresetTier(it, LauncherUiHelpers.detectDeviceClass(profile.socName))
        }
        val err = PrepareJobService.startShaderPrecompile(
            context = this,
            driverName = ShaderCacheManager.resolveActiveDriver(settings.customTurnipDriverPath),
            dataDir = dataDir,
        )
        if (err != null) Toast.makeText(this, err.message ?: err.javaClass.simpleName, Toast.LENGTH_LONG).show() else finish()
    }

    private fun importFrom(uri: Uri) {
        val tree = DocumentFile.fromTreeUri(this, uri) ?: return
        io {
            val files = tree.listFiles().filter { it.isFile && it.name != null }.associate { doc ->
                doc.name!! to { contentResolver.openInputStream(doc.uri) ?: error("unreadable ${doc.name}") }
            }
            val outcome = runCatching { PreparedSetups.import(files, setupsDir, PreparedSetups.liveKey(dataDir, filesDir),
                PreparedSetups.presetKeys(dataDir, filesDir)) }
                .getOrElse { PreparedSetups.ImportOutcome.NotFound }
            val message = getString(when (outcome) {
                is PreparedSetups.ImportOutcome.Imported -> R.string.setups_imported
                PreparedSetups.ImportOutcome.NotFound -> R.string.setups_import_missing
                PreparedSetups.ImportOutcome.BadKey -> R.string.setups_import_bad_key
                PreparedSetups.ImportOutcome.BadDriver -> R.string.setups_import_bad_driver
            })
            lifecycleScope.launch(Dispatchers.Main) { Toast.makeText(this@PreparedSetupsActivity, message, Toast.LENGTH_LONG).show() }
        }
    }
}
