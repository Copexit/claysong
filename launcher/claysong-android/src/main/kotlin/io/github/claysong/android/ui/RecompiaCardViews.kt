// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.app.Dialog
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import io.github.claysong.android.R
import io.github.claysong.family.CrossInstallSnapshot
import io.github.claysong.family.CrossInstallState
import io.github.claysong.family.FamilyCatalog

/**
 * Live handle for an open Recompia dialog so status and download progress from
 * [io.github.claysong.family.RecompiaCrossInstallManager] refresh it in place.
 */
class RecompiaDetailDialogHandle(
    val dialog: Dialog,
    private val updater: (CrossInstallSnapshot) -> Unit
) {
    val isShowing: Boolean
        get() = dialog.isShowing

    fun update(snapshot: CrossInstallSnapshot) {
        if (dialog.isShowing) updater(snapshot)
    }

    fun refreshWindowWidth(context: Context) {
        if (dialog.isShowing) {
            dialog.window?.setLayout(RecompiaCardViews.computeDialogWidth(context), ViewGroup.LayoutParams.WRAP_CONTENT)
        }
    }

    fun dismiss() {
        if (dialog.isShowing) dialog.dismiss()
    }
}

/**
 * The compact Recompia card (Home and About) and the Recompia dialog (logo, status, one main button, project and Discord links).
 */
object RecompiaCardViews {

    const val COMPACT_CARD_TAG = "recompia_compact_card"
    const val DIALOG_FULL_LOGO_TAG = "recompia_dialog_full_logo"

    private val H = LauncherUiHelpers

    fun buildCompactRecompiaCard(
        context: Context,
        snapshot: CrossInstallSnapshot,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        onCardClick: () -> Unit
    ): View {
        val radius = H.dp(context, 20).toFloat()
        val (detail, _) = statusFor(context, snapshot)
        val action = actionLabel(context, snapshot)
        return LinearLayout(context).apply {
            tag = COMPACT_CARD_TAG
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = H.dp(context, 64)
            background = RippleDrawable(
                ColorStateList.valueOf(ClaysongDesignTokens.withAlpha(Color.WHITE, 0.10f)),
                GradientDrawable().apply { cornerRadius = radius; setColor(palette.glassTint); setStroke(H.dp(context, 1).coerceAtLeast(1), palette.hairline) },
                GradientDrawable().apply { cornerRadius = radius; setColor(Color.WHITE) }
            )
            foreground = H.focusRingDrawable(context, 20, palette)
            isClickable = true
            isFocusable = true
            contentDescription = context.getString(R.string.family_card_cd, detail, action)
            setPadding(H.dp(context, 14), H.dp(context, 12), H.dp(context, 14), H.dp(context, 12))
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                .apply { bottomMargin = H.dp(context, 12) }
            setOnClickListener { onCardClick() }

            addView(ImageView(context).apply {
                setImageResource(R.drawable.recompia_r_logo)
                scaleType = ImageView.ScaleType.FIT_CENTER
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                layoutParams = LinearLayout.LayoutParams(H.dp(context, 40), H.dp(context, 40)).apply { marginEnd = H.dp(context, 14) }
            })
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = H.dp(context, 10) }
                addView(H.text(context, FamilyCatalog.RECOMPIA.displayName, TextStyle.ROW_TITLE, palette.textPrimary).apply { maxLines = 1 })
                addView(H.text(context, detail, TextStyle.BODY_SMALL, palette.textMuted).apply {
                    maxLines = 2
                    ellipsize = TextUtils.TruncateAt.END
                })
            })
            addView(H.text(context, action, TextStyle.LABEL, palette.accent).apply {
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                maxLines = 1
            })
            addView(H.icon(context, R.drawable.ic_cs_chevron, palette.accent, 18).apply {
                if (layoutDirection == View.LAYOUT_DIRECTION_RTL) scaleX = -1f
            })
        }
    }

    fun showRecompiaDetailDialog(
        context: Context,
        initialSnapshot: CrossInstallSnapshot,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        onOneTapInstall: () -> Unit,
        onOpenInstalled: () -> Unit,
        onOpenProject: () -> Unit,
        onOpenDiscord: () -> Unit,
        onDismiss: () -> Unit = {}
    ): RecompiaDetailDialogHandle {
        val dialog = Dialog(context)
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
        dialog.window?.setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
        dialog.setCanceledOnTouchOutside(true)

        val card = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            background = GradientDrawable().apply {
                cornerRadius = H.dp(context, 28).toFloat()
                setColor(palette.glassTintStrong)
                setStroke(H.dp(context, 1).coerceAtLeast(1), palette.hairline)
            }
            clipToOutline = true
            val pad = H.dp(context, 24)
            setPadding(pad, pad, pad, H.dp(context, 12))
            layoutParams = FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        card.addView(ImageView(context).apply {
            tag = DIALOG_FULL_LOGO_TAG
            setImageResource(R.drawable.recompia_full_logo)
            adjustViewBounds = true
            maxHeight = H.dp(context, 60)
            scaleType = ImageView.ScaleType.FIT_CENTER
            contentDescription = context.getString(R.string.family_logo_cd)
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
        })
        card.addView(H.spacer(context, 14))
        val badgeHost = FrameLayout(context).apply {
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                .apply { gravity = Gravity.CENTER_HORIZONTAL }
        }
        card.addView(badgeHost)
        card.addView(H.spacer(context, 12))
        card.addView(H.text(context, context.getString(R.string.family_description), TextStyle.BODY_SMALL, palette.textSecondary).apply {
            gravity = Gravity.CENTER_HORIZONTAL
        })
        val errorView = H.text(context, "", TextStyle.BODY_SMALL, palette.danger).apply {
            gravity = Gravity.CENTER_HORIZONTAL
            visibility = View.GONE
            setPadding(0, H.dp(context, 8), 0, 0)
        }
        card.addView(errorView)
        card.addView(H.spacer(context, 18))

        var active = initialSnapshot
        val primary = H.primaryButton(context, context.getString(R.string.family_install_app), palette) {
            if (active.state == CrossInstallState.INSTALLED_UP_TO_DATE) onOpenInstalled() else onOneTapInstall()
        }
        card.addView(H.fullWidth(primary))
        val links = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                .apply { topMargin = H.dp(context, 10) }
        }
        links.addView(H.outlinedButton(context, context.getString(R.string.family_project), palette) { onOpenProject() }.apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = H.dp(context, 6) }
        })
        links.addView(H.outlinedButton(context, context.getString(R.string.family_discord), palette) { onOpenDiscord() }.apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginStart = H.dp(context, 6) }
        })
        card.addView(links)
        card.addView(H.button(context, context.getString(R.string.action_close), ButtonKind.QUIET, palette) { dialog.dismiss() }.apply {
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                .apply { gravity = Gravity.CENTER_HORIZONTAL; topMargin = H.dp(context, 4) }
        })

        dialog.setContentView(ScrollView(context).apply { isVerticalScrollBarEnabled = false; addView(card) })
        dialog.setOnDismissListener { onDismiss() }

        val apply: (CrossInstallSnapshot) -> Unit = { snap ->
            active = snap
            val (label, tone) = statusFor(context, snap)
            badgeHost.removeAllViews()
            badgeHost.addView(H.statusPill(context, label, tone, palette))
            val error = snap.errorMessage
            if (snap.state == CrossInstallState.ERROR && !error.isNullOrBlank()) {
                errorView.text = error
                errorView.visibility = View.VISIBLE
            } else {
                errorView.visibility = View.GONE
            }
            val (text, enabled) = when (snap.state) {
                CrossInstallState.INSTALLED_UP_TO_DATE -> context.getString(R.string.family_open) to true
                CrossInstallState.UPDATE_AVAILABLE -> context.getString(R.string.family_update_app) to true
                CrossInstallState.DOWNLOADING -> context.getString(R.string.family_downloading, snap.downloadProgressPercent) to false
                CrossInstallState.VERIFYING_CERT -> context.getString(R.string.family_verifying) to false
                CrossInstallState.INSTALLING -> context.getString(R.string.family_installing) to false
                else -> context.getString(if (snap.installedPackage != null) R.string.family_open else R.string.family_install_app) to true
            }
            primary.text = text
            primary.isEnabled = enabled
        }
        apply(initialSnapshot)
        dialog.show()
        dialog.window?.setLayout(computeDialogWidth(context), ViewGroup.LayoutParams.WRAP_CONTENT)
        return RecompiaDetailDialogHandle(dialog, apply)
    }

    internal fun computeDialogWidth(context: Context): Int {
        val dm = context.resources.displayMetrics
        return minOf(dm.widthPixels - H.dp(context, 32), H.dp(context, 440)).coerceAtLeast(H.dp(context, 280))
    }

    private fun actionLabel(context: Context, snapshot: CrossInstallSnapshot): String = when (snapshot.state) {
        CrossInstallState.INSTALLED_UP_TO_DATE -> context.getString(R.string.family_action_open)
        CrossInstallState.UPDATE_AVAILABLE -> context.getString(R.string.family_action_update)
        CrossInstallState.DOWNLOADING -> context.getString(R.string.unit_percent, snapshot.downloadProgressPercent)
        CrossInstallState.VERIFYING_CERT, CrossInstallState.INSTALLING -> context.getString(R.string.family_action_working)
        else -> context.getString(if (snapshot.installedPackage != null) R.string.family_action_open else R.string.family_action_install)
    }

    private fun statusFor(context: Context, snapshot: CrossInstallSnapshot): Pair<String, StatusTone> = when (snapshot.state) {
        CrossInstallState.INSTALLED_UP_TO_DATE -> {
            val v = snapshot.installedPackage?.versionName
            (if (v.isNullOrBlank()) context.getString(R.string.family_action_open) else context.getString(R.string.family_installed, v)) to StatusTone.OK
        }
        CrossInstallState.UPDATE_AVAILABLE -> {
            val next = snapshot.latestRelease?.versionName
            (if (next.isNullOrBlank()) context.getString(R.string.family_update) else context.getString(R.string.family_update_version, next)) to StatusTone.WARN
        }
        CrossInstallState.DOWNLOADING -> context.getString(R.string.family_downloading, snapshot.downloadProgressPercent) to StatusTone.INFO
        CrossInstallState.VERIFYING_CERT -> context.getString(R.string.family_verifying) to StatusTone.INFO
        CrossInstallState.INSTALLING -> context.getString(R.string.family_installing) to StatusTone.INFO
        CrossInstallState.ERROR -> context.getString(R.string.family_error) to StatusTone.DANGER
        CrossInstallState.OPTED_OUT -> context.getString(R.string.family_hidden) to StatusTone.INFO
        CrossInstallState.NOT_INSTALLED -> {
            val v = snapshot.installedPackage?.versionName
            (if (v != null) context.getString(R.string.family_installed, v) else context.getString(R.string.family_not_installed)) to
                if (v != null) StatusTone.OK else StatusTone.INFO
        }
    }
}
