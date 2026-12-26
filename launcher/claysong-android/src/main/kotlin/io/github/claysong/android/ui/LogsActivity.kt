// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.text.format.Formatter
import android.view.View
import android.widget.LinearLayout
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.FileProvider
import androidx.lifecycle.lifecycleScope
import com.google.android.material.button.MaterialButton
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.R
import io.github.claysong.android.SafeIo
import io.github.claysong.android.SessionLogs
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** Settings > Advanced > Logs: every game session's log, newest first, with Share and Delete, and Export all as one zip. */
class LogsActivity : AppCompatActivity() {
    private val H = LauncherUiHelpers
    private lateinit var dataDir: File
    private var exportButton: MaterialButton? = null
    private var exporting = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        dataDir = getExternalFilesDir(null) ?: filesDir
        window.decorView.setBackgroundColor(ClaysongDesignTokens.current.bg)
        reload()
    }

    private fun reload() {
        lifecycleScope.launch(SafeIo) {
            val sessions = SessionLogs.list(dataDir, SessionLogs.systemEnds(this@LogsActivity))
            withContext(Dispatchers.Main) { if (!isFinishing && !isDestroyed) render(sessions) }
        }
    }

    private fun render(sessions: List<SessionLogs.Session>) {
        val palette = ClaysongDesignTokens.current
        val header = H.pageHeader(this, getString(R.string.logs_title), palette) { finish() }
        setContentView(H.page(this, header) {
            addView(H.note(this@LogsActivity, getString(R.string.logs_note), palette))
            addView(H.fullWidth(H.primaryButton(this@LogsActivity, getString(R.string.logs_export_all), palette, R.drawable.ic_cs_share) {
                exportAll()
            }.also {
                exportButton = it
                it.isEnabled = sessions.isNotEmpty() && !exporting
            }, topMarginDp = 8))
            if (sessions.isEmpty()) addView(H.note(this@LogsActivity, getString(R.string.logs_empty), palette))
            sessions.forEach {
                addView(H.spacer(this@LogsActivity, 8))
                addView(row(it))
            }
        })
    }

    private fun row(s: SessionLogs.Session): View {
        val palette = ClaysongDesignTokens.current
        val title = H.formatDateTime(this, s.timeMs) +
            if (s.file.name == SessionLogs.CURRENT) " · " + getString(R.string.logs_latest) else ""
        return H.glassCard(this, palette) {
            addView(H.text(this@LogsActivity, title, TextStyle.TITLE, palette.textPrimary))
            addView(H.note(this@LogsActivity, Formatter.formatShortFileSize(this@LogsActivity, s.bytes), palette))
            s.end?.let { end ->
                addView(H.statusPill(this@LogsActivity, getString(when (end) {
                    SessionLogs.End.CRASH -> R.string.logs_end_crash
                    SessionLogs.End.DEVICE_LOST -> R.string.logs_end_device_lost
                    SessionLogs.End.LOW_MEMORY -> R.string.logs_end_low_memory
                }), if (end == SessionLogs.End.LOW_MEMORY) StatusTone.WARN else StatusTone.DANGER, palette))
            }
            addView(LinearLayout(this@LogsActivity).apply {
                orientation = LinearLayout.HORIZONTAL
                addView(H.button(this@LogsActivity, getString(R.string.logs_share), ButtonKind.SECONDARY, palette, R.drawable.ic_cs_share) {
                    share(s.file, "text/plain")
                }.apply { contentDescription = "${getString(R.string.logs_share)}. $title" })
                addView(H.button(this@LogsActivity, getString(R.string.logs_delete), ButtonKind.QUIET, palette, R.drawable.ic_cs_trash) {
                    H.confirm(this@LogsActivity, getString(R.string.logs_title), getString(R.string.logs_delete_confirm, title),
                        getString(R.string.logs_delete)) {
                        lifecycleScope.launch(SafeIo) { s.file.delete(); withContext(Dispatchers.Main) { reload() } }
                    }
                }.apply { contentDescription = "${getString(R.string.logs_delete)}. $title" })
            })
        }
    }

    private fun share(file: File, mime: String) {
        runCatching {
            val uri: Uri = FileProvider.getUriForFile(this, "${BuildConfig.APPLICATION_ID}.fileprovider", file)
            val send = Intent(Intent.ACTION_SEND).apply {
                type = mime
                putExtra(Intent.EXTRA_SUBJECT, file.name)
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            startActivity(Intent.createChooser(send, getString(R.string.logs_share)))
        }.onFailure { Toast.makeText(this, getString(R.string.logs_failed, it.message ?: it.javaClass.simpleName), Toast.LENGTH_LONG).show() }
    }

    /** One zip of every session log plus the setup and prepare files, packed in the background, the button showing the count. */
    private fun exportAll() {
        if (exporting) return
        exporting = true
        exportButton?.isEnabled = false
        lifecycleScope.launch(SafeIo) {
            val result = runCatching {
                val dir = File(cacheDir, "diagnostics").apply { mkdirs() }
                dir.listFiles { f -> f.name.startsWith("claysong-logs-") }?.forEach { it.delete() }
                val stamp = SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())
                SessionLogs.zip(SessionLogs.exportFiles(dataDir), File(dir, "claysong-logs-$stamp.zip")) { done, total ->
                    lifecycleScope.launch(Dispatchers.Main) { exportButton?.text = getString(R.string.logs_export_progress, done, total) }
                }
            }
            withContext(Dispatchers.Main) {
                exporting = false
                exportButton?.apply { text = getString(R.string.logs_export_all); isEnabled = true }
                if (isFinishing || isDestroyed) return@withContext
                result.onSuccess { share(it, "application/zip") }
                    .onFailure { Toast.makeText(this@LogsActivity, getString(R.string.logs_failed, it.message ?: it.javaClass.simpleName), Toast.LENGTH_LONG).show() }
            }
        }
    }
}
