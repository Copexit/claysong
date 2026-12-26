// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.content.Context
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.R
import io.github.claysong.android.prepare.GameBuild
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.family.CrossInstallSnapshot
import io.github.claysong.launchercore.DeviceReadinessChecker
import io.github.claysong.launchercore.SaveManager
import io.github.claysong.updater.RollbackState
import java.io.File
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.TimeZone

/** Result of the last update check, kept as data so the page can word it in the player's language. */
sealed class UpdateState {
    object Idle : UpdateState()
    object Checking : UpdateState()
    data class Available(val version: String) : UpdateState()
    object Current : UpdateState()
    data class Blocked(val reason: String) : UpdateState()
    data class Offline(val reason: String) : UpdateState()

    fun encode(): String = when (this) {
        Idle -> "idle|"
        Checking -> "idle|"
        is Available -> "available|$version"
        Current -> "current|"
        is Blocked -> "blocked|$reason"
        is Offline -> "offline|$reason"
    }

    companion object {
        fun decode(raw: String?): UpdateState {
            val kind = raw?.substringBefore('|') ?: return Idle
            val arg = raw.substringAfter('|', "")
            return when (kind) {
                "available" -> Available(arg)
                "current" -> Current
                "blocked" -> Blocked(arg)
                "offline" -> Offline(arg)
                else -> Idle
            }
        }
    }
}

/** Callbacks from the About and updates page. */
interface AboutCallbacks {
    fun onCheckClaysongUpdates()
    fun onWifiOnlyChanged(wifiOnly: Boolean)
    fun onRecompiaOptOutChanged(optedOut: Boolean)
    fun onCheckRecompiaRelease()
    fun onInstallOrUpdateRecompia()
    fun onLaunchRecompia()
    fun onOpenRecompiaCardClicked()
    fun onShareDiagnostics()
    fun onClearCaches()
    fun onOpenPhoneCheck()
    fun onBack()
}

/** Callbacks from the Saves page. */
interface SavesCallbacks {
    fun onBackupSaves()
    fun onImportPcSave()
    fun onRestoreBackup(entry: SaveManager.BackupEntry)
    fun onBack()
}

/** About and updates (ROADMAP 4.6). */
object AboutPageBuilder {
    private val H = LauncherUiHelpers

    fun build(
        context: Context,
        settings: ClaysongSettingsStore,
        dataDir: File,
        updateState: UpdateState,
        rollbackState: RollbackState,
        recompiaSnapshot: CrossInstallSnapshot,
        callbacks: AboutCallbacks,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): View {
        val header = H.pageHeader(context, context.getString(R.string.about_title), palette) { callbacks.onBack() }
        return H.page(context, header) {
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(H.dp(context, 4), H.dp(context, 8), H.dp(context, 4), H.dp(context, 4))
                addView(ImageView(context).apply {
                    setImageResource(R.drawable.claysong_c_icon)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                    layoutParams = LinearLayout.LayoutParams(H.dp(context, 56), H.dp(context, 56)).apply { marginEnd = H.dp(context, 14) }
                })
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                    addView(H.headline(context, context.getString(R.string.app_name), palette))
                    addView(H.text(context, context.getString(R.string.about_version, BuildConfig.VERSION_NAME), TextStyle.BODY_SMALL, palette.textSecondary))
                    GameBuild.optimizationNote(context, dataDir)?.let {
                        addView(H.text(context, it, TextStyle.BODY_SMALL, palette.textSecondary))
                    }
                })
            })
            addView(H.spacer(context, 4))
            addView(H.text(context, context.getString(R.string.app_description), TextStyle.BODY_SMALL, palette.textSecondary).apply {
                setPadding(H.dp(context, 4), 0, H.dp(context, 4), 0)
            })

            // Updates (hidden until a real release key is pinned: "Check for updates" could never offer one)
            if (MainLauncherActivity.updaterKeyPinned) {
                addView(H.sectionHeader(context, context.getString(R.string.about_section_updates), palette))
                addView(H.glassCard(context, palette) {
                    val (tone, line) = when (updateState) {
                        UpdateState.Idle -> StatusTone.INFO to context.getString(R.string.upd_idle)
                        UpdateState.Checking -> StatusTone.INFO to context.getString(R.string.upd_checking)
                        is UpdateState.Available -> StatusTone.WARN to context.getString(R.string.upd_available, updateState.version)
                        UpdateState.Current -> StatusTone.OK to context.getString(R.string.upd_current)
                        is UpdateState.Blocked -> StatusTone.DANGER to context.getString(R.string.upd_blocked)
                        is UpdateState.Offline -> StatusTone.WARN to context.getString(R.string.upd_offline)
                    }
                    addView(H.spacer(context, 4))
                    addView(H.banner(context, tone, line, palette, detail = when (updateState) {
                        is UpdateState.Blocked -> context.getString(R.string.details_prefix, updateState.reason)
                        is UpdateState.Offline -> context.getString(R.string.details_prefix, updateState.reason)
                        else -> null
                    }))
                    addView(H.fullWidth(H.primaryButton(context, context.getString(R.string.upd_check), palette, R.drawable.ic_cs_refresh) {
                        callbacks.onCheckClaysongUpdates()
                    }.apply { isEnabled = updateState != UpdateState.Checking }))
                    addView(H.spacer(context, 4))
                    addView(H.switchRow(context, context.getString(R.string.upd_wifi), context.getString(R.string.upd_wifi_note),
                        settings.wifiOnlyUpdates, palette) { checked -> callbacks.onWifiOnlyChanged(checked) })
                    addView(H.note(context, context.getString(R.string.upd_details), palette))
                    rollbackState.previousRelease?.let { prev ->
                        addView(H.note(context, context.getString(R.string.upd_rollback, prev.releaseVersion), palette))
                    }
                })
            }

            // This phone
            val (profile, report) = H.probeDeviceReadiness(context, dataDir)
            addView(H.sectionHeader(context, context.getString(R.string.about_section_phone), palette))
            addView(H.navRow(
                context, R.drawable.ic_cs_phone,
                when (report.overallStatus) {
                    DeviceReadinessChecker.OverallStatus.READY -> context.getString(R.string.setup_phone_ready_title)
                    DeviceReadinessChecker.OverallStatus.READY_WITH_WARNINGS -> context.getString(R.string.setup_phone_warn_title)
                    DeviceReadinessChecker.OverallStatus.BLOCKED -> context.getString(R.string.setup_phone_blocked_title)
                },
                context.getString(R.string.about_phone_summary, profile.socName, H.gb(report.ramGb), H.gb(report.freeStorageGb)),
                palette,
                tone = when (report.overallStatus) {
                    DeviceReadinessChecker.OverallStatus.READY -> palette.ok
                    DeviceReadinessChecker.OverallStatus.READY_WITH_WARNINGS -> palette.warn
                    DeviceReadinessChecker.OverallStatus.BLOCKED -> palette.danger
                }
            ) { callbacks.onOpenPhoneCheck() })

            // Help
            addView(H.sectionHeader(context, context.getString(R.string.about_section_help), palette))
            addView(H.navRow(context, R.drawable.ic_cs_share, context.getString(R.string.about_diag),
                context.getString(R.string.about_diag_detail), palette) { callbacks.onShareDiagnostics() })
            addView(H.navRow(context, R.drawable.ic_cs_trash, context.getString(R.string.about_clear_cache),
                context.getString(R.string.about_clear_cache_detail), palette) { callbacks.onClearCaches() })
            addView(H.navRow(context, R.drawable.ic_cs_folder, context.getString(R.string.setups_title), context.getString(R.string.setups_row_detail), palette) { context.startActivity(android.content.Intent(context, PreparedSetupsActivity::class.java)) })
            addView(H.navRow(context, R.drawable.ic_cs_file, context.getString(R.string.about_licenses),
                context.getString(R.string.about_licenses_detail), palette) { showLicenses(context) })
            // (the tip sheet, always here when a page is configured; the app itself makes no call)
            if (DonationPrompt.hasPage) {
                addView(H.navRow(context, R.drawable.ic_cs_info, context.getString(R.string.about_support),
                    context.getString(R.string.about_support_detail), palette) { DonationPrompt.show(context, settings) })
            }

            // Recompia
            addView(H.sectionHeader(context, context.getString(R.string.about_section_family), palette))
            addView(H.glassCard(context, palette) {
                val optedOut = recompiaSnapshot.optedOut || settings.recompiaOptOut
                addView(H.switchRow(context, context.getString(R.string.family_show), context.getString(R.string.family_show_note),
                    !optedOut, palette) { show -> callbacks.onRecompiaOptOutChanged(!show) })
                if (recompiaSnapshot.isFamilyCardVisible) {
                    addView(H.spacer(context, 8))
                    addView(RecompiaCardViews.buildCompactRecompiaCard(context, recompiaSnapshot, palette) {
                        callbacks.onOpenRecompiaCardClicked()
                    })
                    addView(H.fullWidth(H.button(context, context.getString(R.string.family_check), ButtonKind.QUIET, palette, R.drawable.ic_cs_refresh) {
                        callbacks.onCheckRecompiaRelease()
                    }))
                }
            })

            addView(H.spacer(context, 16))
            addView(H.text(context, context.getString(R.string.about_privacy), TextStyle.BODY_SMALL, palette.textMuted).apply {
                gravity = Gravity.CENTER_HORIZONTAL
                setPadding(H.dp(context, 16), 0, H.dp(context, 16), 0)
            })
            addView(H.spacer(context, 8))
            addView(H.text(context, context.getString(R.string.about_not_affiliated), TextStyle.BODY_SMALL, palette.textMuted).apply {
                gravity = Gravity.CENTER_HORIZONTAL
                setPadding(H.dp(context, 16), 0, H.dp(context, 16), 0)
            })
        }
    }

    /** About > Licenses: THIRD_PARTY_NOTICES.md, LICENSE and licenses/ from the repo, packaged as assets/licenses/ by Gradle. */
    private fun showLicenses(context: Context) {
        val files = context.assets.list(LICENSES_DIR).orEmpty().sortedWith(
            compareBy<String> { it != "THIRD_PARTY_NOTICES.md" }.thenBy { it != "LICENSE" }.thenBy { it.lowercase() }
        )
        com.google.android.material.dialog.MaterialAlertDialogBuilder(context)
            .setTitle(R.string.about_licenses)
            .setItems(files.toTypedArray()) { _, which ->
                val name = files[which]
                val body = context.assets.open("$LICENSES_DIR/$name").bufferedReader().use { it.readText() }
                val pad = H.dp(context, 20)
                com.google.android.material.dialog.MaterialAlertDialogBuilder(context)
                    .setTitle(name)
                    .setView(android.widget.ScrollView(context).apply {
                        addView(android.widget.TextView(context).apply {
                            text = body
                            textSize = 12f
                            setTextIsSelectable(true)
                            setPadding(pad, pad / 2, pad, pad / 2)
                        })
                    })
                    .setPositiveButton(R.string.action_close, null)
                    .show()
            }
            .setPositiveButton(R.string.action_close, null)
            .show()
    }

    private const val LICENSES_DIR = "licenses"
}

/** Saves (ROADMAP 4.5). */
object SavesPageBuilder {
    private val H = LauncherUiHelpers

    fun build(
        context: Context,
        backups: List<SaveManager.BackupEntry>,
        callbacks: SavesCallbacks,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): View {
        val header = H.pageHeader(context, context.getString(R.string.saves_title), palette) { callbacks.onBack() }
        return H.page(context, header) {
            addView(H.spacer(context, 8))
            addView(H.glassCard(context, palette) {
                setPadding(H.dp(context, 16), H.dp(context, 16), H.dp(context, 16), H.dp(context, 16))
                val summary = if (backups.isEmpty()) context.getString(R.string.saves_summary_none)
                else context.resources.getQuantityString(R.plurals.saves_count, backups.size, backups.size)
                addView(H.titleText(context, summary, palette = palette))
                backups.firstOrNull()?.let { latest ->
                    addView(H.text(context, context.getString(R.string.saves_latest, when(val t = stampMillis(latest.createdAtIso)) {
                        null -> latest.createdAtIso
                        else -> H.formatAgo(t)
                    }), TextStyle.BODY_SMALL, palette.textSecondary))
                }
                addView(H.spacer(context, 12))
                addView(H.fullWidth(H.primaryButton(context, context.getString(R.string.saves_backup_now), palette, R.drawable.ic_cs_save) {
                    callbacks.onBackupSaves()
                }.apply {
                    contentDescription = context.getString(R.string.cd_backup_saves)
                    id = R.id.page_main_action
                }))
                addView(H.spacer(context, 8))
                addView(H.note(context, context.getString(R.string.saves_backup_note), palette))
            })

            if (backups.isNotEmpty()) {
                addView(H.sectionHeader(context, context.getString(R.string.saves_list_title), palette))
                addView(H.glassCard(context, palette) {
                    backups.take(5).forEachIndexed { i, entry ->
                        if (i > 0) addView(H.divider(context, palette))
                        val label = stampMillis(entry.createdAtIso)?.let { H.formatDateTime(context, it) } ?: entry.createdAtIso
                        val files = context.resources.getQuantityString(R.plurals.saves_files, entry.fileCount, entry.fileCount)
                        addView(LinearLayout(context).apply {
                            orientation = LinearLayout.HORIZONTAL
                            gravity = Gravity.CENTER_VERTICAL
                            minimumHeight = H.dp(context, 56)
                            addView(LinearLayout(context).apply {
                                orientation = LinearLayout.VERTICAL
                                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                                setPadding(H.dp(context, 4), 0, 0, 0)
                                addView(H.text(context, label, TextStyle.ROW_TITLE, palette.textPrimary))
                                addView(H.text(context, files, TextStyle.BODY_SMALL, palette.textMuted))
                            })
                            addView(H.button(context, context.getString(R.string.saves_restore), ButtonKind.SECONDARY, palette, R.drawable.ic_cs_restore) {
                                callbacks.onRestoreBackup(entry)
                            }.apply { contentDescription = "${context.getString(R.string.saves_restore)}. $label" })
                        })
                    }
                })
            }

            addView(H.sectionHeader(context, context.getString(R.string.saves_import_title), palette))
            addView(H.glassCard(context, palette) {
                setPadding(H.dp(context, 16), H.dp(context, 16), H.dp(context, 16), H.dp(context, 16))
                addView(H.text(context, context.getString(R.string.saves_import_body), TextStyle.BODY_SMALL, palette.textSecondary))
                addView(H.spacer(context, 12))
                addView(H.fullWidth(H.outlinedButton(context, context.getString(R.string.saves_import_choose), palette, R.drawable.ic_cs_laptop) {
                    callbacks.onImportPcSave()
                }))
            })
        }
    }

    /** Backup ids carry a UTC stamp such as 20261204T112032Z. */
    fun stampMillis(stamp: String): Long? = runCatching {
        SimpleDateFormat("yyyyMMdd'T'HHmmss'Z'", Locale.US).apply { timeZone = TimeZone.getTimeZone("UTC") }.parse(stamp)?.time
    }.getOrNull()
}
