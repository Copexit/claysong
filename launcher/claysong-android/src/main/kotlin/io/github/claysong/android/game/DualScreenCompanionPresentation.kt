// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.app.Presentation
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.view.Display
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import io.github.claysong.android.DualScreenCompanion
import io.github.claysong.android.R
import io.github.claysong.android.FluteOverlayController

/**
 * Secondary-display companion Presentation (android.app.Presentation) for
 * external monitors or dual-screen setups. Displays original-icon song
 * shortcuts, quick loadout reference, and field notes backed by
 * DualScreenCompanion without using any game-extracted assets.
 */
class DualScreenCompanionPresentation(
    outerContext: Context,
    display: Display,
    private val companion: DualScreenCompanion,
    private val onSongSelected: (String, List<FluteOverlayController.PlaybackStep>) -> Unit
) : Presentation(outerContext, display) {

    companion object {
        private const val COLOR_BG = 0xFF171311.toInt()
        private const val COLOR_CARD = 0xFF261F1C.toInt()
        private const val COLOR_TERRACOTTA = 0xFFD46A46.toInt()
        private const val COLOR_TEXT_PRIMARY = 0xFFF7EFE8.toInt()
        private const val COLOR_TEXT_SUB = 0xFFCDBCB0.toInt()
    }

    private lateinit var contentContainer: LinearLayout
    private lateinit var statusView: TextView

    private fun dp(value: Int): Int = (value * context.resources.displayMetrics.density).toInt()

    private fun dpF(value: Int): Float = value * context.resources.displayMetrics.density

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(COLOR_BG)
            setPadding(dp(16), dp(14), dp(16), dp(14))
        }

        val header = TextView(context).apply {
            text = context.getString(R.string.companion_title)
            textSize = 22f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(COLOR_TEXT_PRIMARY)
        }
        root.addView(header)

        statusView = TextView(context).apply {
            text = context.getString(R.string.companion_active)
            textSize = 13f
            setTextColor(COLOR_TEXT_SUB)
            setPadding(0, dp(4), 0, dp(10))
        }
        root.addView(statusView)

        val tabRow = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
        }
        for (tab in DualScreenCompanion.CompanionTab.entries) {
            val tabBtn = Button(context).apply {
                text = when (tab) {
                    DualScreenCompanion.CompanionTab.SONG_BOOK -> context.getString(R.string.companion_songs)
                    DualScreenCompanion.CompanionTab.ITEM_LOADOUT -> context.getString(R.string.companion_items)
                    DualScreenCompanion.CompanionTab.MAP_SKETCH -> context.getString(R.string.companion_notes)
                }
                isAllCaps = false
                setTextColor(Color.WHITE)
                minHeight = dp(44)
                background = GradientDrawable().apply {
                    setColor(COLOR_TERRACOTTA)
                    cornerRadius = dpF(10)
                }
                setPadding(dp(14), dp(8), dp(14), dp(8))
                setOnClickListener {
                    companion.selectTab(tab)
                    renderCompanionContent()
                }
            }
            tabRow.addView(
                tabBtn,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply {
                    marginEnd = dp(8)
                }
            )
        }
        root.addView(
            tabRow,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply {
                bottomMargin = dp(12)
            }
        )

        contentContainer = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
        }
        val scroll = ScrollView(context).apply {
            addView(contentContainer)
        }
        root.addView(
            scroll,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        )

        setContentView(root)
        companion.setCompanionActive(true)
        renderCompanionContent()
    }

    fun updateSessionStatus(message: String) {
        if (::statusView.isInitialized) {
            statusView.text = message
        }
    }

    override fun onStop() {
        companion.setCompanionActive(false)
        super.onStop()
    }

    private fun renderCompanionContent() {
        if (!::contentContainer.isInitialized) return
        contentContainer.removeAllViews()
        val state = companion.currentState()

        when (state.activeTab) {
            DualScreenCompanion.CompanionTab.SONG_BOOK -> {
                for (song in state.songs) {
                    val noteSummary = song.notes.joinToString(" ") { it.label }
                    val row = createCardRow(
                        badge = "FL",
                        title = song.displayName,
                        subtitle = noteSummary
                    ) {
                        val steps = companion.triggerSongFromCompanion(song.id)
                        onSongSelected(song.id, steps)
                    }
                    contentContainer.addView(row)
                }
            }

            DualScreenCompanion.CompanionTab.ITEM_LOADOUT -> {
                for (slot in state.loadoutSlots) {
                    val badge = slot.label.take(2).uppercase()
                    val row = createCardRow(
                        badge = badge,
                        title = slot.label,
                        subtitle = ""
                    )
                    contentContainer.addView(row)
                }
            }

            DualScreenCompanion.CompanionTab.MAP_SKETCH -> {
                val noteCard = createCardRow(
                    badge = "MP",
                    title = context.getString(R.string.companion_note),
                    subtitle = context.getString(R.string.companion_map_note)
                )
                contentContainer.addView(noteCard)
            }
        }
    }

    private fun createCardRow(
        badge: String,
        title: String,
        subtitle: String,
        onClick: (() -> Unit)? = null
    ): LinearLayout {
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = GradientDrawable().apply {
                setColor(COLOR_CARD)
                cornerRadius = dpF(10)
                setStroke(dp(1).coerceAtLeast(1), 0x55D46A46)
            }
            if (onClick != null) {
                isClickable = true
                setOnClickListener { onClick() }
            }
        }

        val badgeView = TextView(context).apply {
            text = badge
            textSize = 14f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            minWidth = dp(40)
            minHeight = dp(40)
            setPadding(dp(8), dp(4), dp(8), dp(4))
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_TERRACOTTA)
            }
        }
        row.addView(
            badgeView,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply {
                marginEnd = dp(12)
            }
        )

        val textCol = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
        }
        textCol.addView(
            TextView(context).apply {
                text = title
                textSize = 16f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(COLOR_TEXT_PRIMARY)
            }
        )
        textCol.addView(
            TextView(context).apply {
                text = subtitle
                visibility = if (subtitle.isBlank()) android.view.View.GONE else android.view.View.VISIBLE
                textSize = 13f
                setTextColor(COLOR_TEXT_SUB)
            }
        )
        row.addView(textCol)

        row.layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply {
            bottomMargin = dp(8)
        }
        return row
    }
}
