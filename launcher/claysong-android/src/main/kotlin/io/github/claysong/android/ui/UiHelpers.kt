// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.animation.ValueAnimator
import android.app.ActivityManager
import android.app.Dialog
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.os.Build
import android.os.PowerManager
import android.os.StatFs
import android.system.Os
import android.system.OsConstants
import android.text.TextUtils
import android.text.format.DateUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.animation.DecelerateInterpolator
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.appcompat.app.AlertDialog
import androidx.core.view.ViewCompat
import androidx.core.widget.TextViewCompat
import com.google.android.material.button.MaterialButton
import com.google.android.material.chip.Chip
import com.google.android.material.chip.ChipGroup
import com.google.android.material.materialswitch.MaterialSwitch
import com.google.android.material.slider.Slider
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.PresetCatalog
import io.github.claysong.android.R
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.launchercore.DeviceReadinessChecker
import java.io.File
import java.util.Locale

/** Text styles of the Claysong type scale (ux-revamp/ROADMAP.md 2.2): serif display and headlines, sans for everything else. */
enum class TextStyle(val sizeSp: Float, val serif: Boolean, val weight: Int, val lineMult: Float = 1.4f, val tracking: Float = 0f) {
    DISPLAY(30f, true, 700, 1.0f, -0.01f),
    HEADLINE(24f, true, 700, 1.0f, -0.005f),
    TITLE(18f, false, 600, 1.05f),
    ROW_TITLE(16f, false, 500, 1.05f),
    BODY(16f, false, 400, 1.15f),
    BODY_SMALL(14f, false, 400, 1.12f),
    LABEL(15f, false, 600, 1.0f),
    OVERLINE(12f, false, 700, 1.0f, 0.08f),
    BIG_NUMBER(34f, false, 700, 1.0f, -0.01f)
}

/** Button weights (ROADMAP 2.6). */
enum class ButtonKind { PRIMARY, SECONDARY, QUIET, DANGER }

/** A vertical column that never grows wider than [maxWidthPx], so long lines stay readable on landscape and unfolded screens. */
class MaxWidthColumn(context: Context, private val maxWidthPx: Int) : LinearLayout(context) {
    init { orientation = VERTICAL }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        val spec = if (maxWidthPx in 1 until w) MeasureSpec.makeMeasureSpec(maxWidthPx, MeasureSpec.EXACTLY) else widthMeasureSpec
        super.onMeasure(spec, heightMeasureSpec)
    }
}

/**
 * Claysong's programmatic design system: tokens, the type scale and every launcher component, plus the live hardware
 * readiness probe shared by Home, Setup and About.
 */
object LauncherUiHelpers {

    const val PAGE_COLUMN_TAG = "claysong_page_column"
    const val PAGE_SCROLL_TAG = "claysong_page_scroll"
    const val CONTENT_MAX_WIDTH_DP = 720

    fun dp(context: Context, value: Int): Int =
        (value * context.resources.displayMetrics.density).toInt()

    private fun white(alpha: Float) = ClaysongDesignTokens.withAlpha(Color.WHITE, alpha)
    fun surface1(): Int = white(0.05f)
    fun surface2(): Int = white(0.09f)
    fun lineStrong(): Int = white(0.18f)
    fun tint(color: Int): Int = ClaysongDesignTokens.withAlpha(color, 0.14f)

    // --- Type ---

    private val faceCache = HashMap<Pair<Boolean, Int>, Typeface>()

    fun typeface(serif: Boolean, weight: Int): Typeface = faceCache.getOrPut(serif to weight) {
        val family = if (serif) Typeface.create("serif", Typeface.NORMAL) else Typeface.SANS_SERIF
        Typeface.create(family, weight, false)
    }

    fun style(view: TextView, style: TextStyle) {
        view.textSize = style.sizeSp
        view.typeface = typeface(style.serif, style.weight)
        view.letterSpacing = style.tracking
        view.setLineSpacing(0f, style.lineMult)
        view.includeFontPadding = style != TextStyle.OVERLINE
    }

    fun text(
        context: Context,
        value: CharSequence,
        style: TextStyle,
        color: Int,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): TextView = TextView(context).apply {
        text = value
        style(this, style)
        setTextColor(color)
    }

    fun headline(context: Context, title: String, palette: ClaysongUiPalette = ClaysongDesignTokens.current, big: Boolean = false): TextView =
        text(context, title, if (big) TextStyle.DISPLAY else TextStyle.HEADLINE, palette.textPrimary).apply {
            ViewCompat.setAccessibilityHeading(this, true)
        }

    // --- Basic building blocks (names kept from the earlier helpers) ---

    fun focusRingDrawable(
        context: Context,
        cornerRadiusDp: Int,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): StateListDrawable {
        val radiusPx = dp(context, cornerRadiusDp).toFloat()
        // state_focused only happens outside touch mode (keys and gamepads), so the ring never shows under a finger.
        val focused = GradientDrawable().apply {
            cornerRadius = radiusPx
            setColor(Color.TRANSPARENT)
            setStroke(dp(context, 3), palette.textPrimary)
        }
        return StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_focused), focused)
            addState(intArrayOf(), GradientDrawable().apply { cornerRadius = radiusPx; setColor(Color.TRANSPARENT) })
        }
    }

    fun resolveAttrColor(context: Context, attrRes: Int, fallback: Int): Int {
        val tv = TypedValue()
        return if (context.theme.resolveAttribute(attrRes, tv, true)) tv.data else fallback
    }

    /** Small caps section title; the string stays sentence case for translators and screen readers. */
    fun sectionHeader(
        context: Context,
        title: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): TextView = text(context, title.uppercase(Locale.getDefault()), TextStyle.OVERLINE, palette.textMuted).apply {
        contentDescription = title
        ViewCompat.setAccessibilityHeading(this, true)
        setPadding(dp(context, 4), dp(context, 20), dp(context, 4), dp(context, 8))
    }

    fun glassCard(
        context: Context,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        strong: Boolean = false,
        content: LinearLayout.() -> Unit
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        background = GradientDrawable().apply {
            cornerRadius = dp(context, 20).toFloat()
            setColor(if (strong) palette.glassTintStrong else palette.glassTint)
            setStroke(dp(context, 1).coerceAtLeast(1), palette.hairline)
        }
        val pad = dp(context, 16)
        setPadding(pad, dp(context, 12), pad, dp(context, 12))
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = dp(context, 12) }
        content()
    }

    fun card(
        context: Context,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        content: LinearLayout.() -> Unit
    ): LinearLayout = glassCard(context, palette = palette, strong = false, content = content)

    fun insetBox(
        context: Context,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        content: LinearLayout.() -> Unit
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        background = GradientDrawable().apply {
            cornerRadius = dp(context, 14).toFloat()
            setColor(surface1())
        }
        setPadding(dp(context, 14), dp(context, 10), dp(context, 14), dp(context, 10))
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        )
        content()
    }

    fun divider(
        context: Context,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): View = View(context).apply {
        setBackgroundColor(palette.hairline)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            dp(context, 1).coerceAtLeast(1)
        ).apply {
            topMargin = dp(context, 8)
            bottomMargin = dp(context, 8)
        }
    }

    fun bodyText(
        context: Context,
        message: String,
        secondary: Boolean = false,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): TextView = text(
        context,
        message,
        if (secondary) TextStyle.BODY_SMALL else TextStyle.BODY,
        if (secondary) palette.textSecondary else palette.textPrimary
    )

    fun mutedText(
        context: Context,
        message: String,
        sizeSp: Float = 14f,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): TextView = text(context, message, TextStyle.BODY_SMALL, palette.textMuted).apply { textSize = sizeSp }

    /** A one-line note under a setting, aligned with the setting's label. */
    fun note(context: Context, message: String, palette: ClaysongUiPalette = ClaysongDesignTokens.current): TextView =
        text(context, message, TextStyle.BODY_SMALL, palette.textMuted).apply {
            setPadding(dp(context, 4), 0, dp(context, 4), dp(context, 8))
        }

    fun titleText(
        context: Context,
        title: String,
        sizeSp: Float = 18f,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): TextView = text(context, title, TextStyle.TITLE, palette.textPrimary).apply { textSize = sizeSp }

    fun statusPill(
        context: Context,
        label: String,
        tone: StatusTone,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): LinearLayout {
        val toneColor = palette.toneColor(tone)
        return LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = GradientDrawable().apply {
                cornerRadius = dp(context, 999).toFloat()
                setColor(tint(toneColor))
            }
            setPadding(dp(context, 12), dp(context, 6), dp(context, 14), dp(context, 6))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
            addView(View(context).apply {
                background = GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(toneColor) }
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                val sz = dp(context, 8)
                layoutParams = LinearLayout.LayoutParams(sz, sz).apply { marginEnd = dp(context, 8) }
            })
            addView(text(context, label, TextStyle.LABEL, toneColor).apply { textSize = 13f; maxLines = 2 })
        }
    }

    fun stepProgressBar(
        context: Context,
        progressFraction: Float,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        heightDp: Int = 6
    ): FrameLayout {
        val target = progressFraction.coerceIn(0f, 1f)
        val radius = dp(context, 999).toFloat()
        val fill = View(context).apply {
            background = GradientDrawable().apply { cornerRadius = radius; setColor(palette.accent) }
            pivotX = 0f
            scaleX = target
            layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        }
        return FrameLayout(context).apply {
            background = GradientDrawable().apply { cornerRadius = radius; setColor(surface2()) }
            clipToOutline = true
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(context, heightDp))
            addView(fill)
            if (animationsOn()) {
                fill.scaleX = 0f
                fill.animate().scaleX(target).setDuration(300).setInterpolator(DecelerateInterpolator()).start()
            }
        }
    }

    /** Segmented control for 2 or 3 short options. Single line with uniform auto-size so 200% font scale never wraps mid-word. */
    fun <T> segmentedChips(
        context: Context,
        options: List<Pair<T, String>>,
        selected: T,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        onSelected: (T) -> Unit
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        background = GradientDrawable().apply {
            cornerRadius = dp(context, 999).toFloat()
            setColor(surface1())
            setStroke(dp(context, 1).coerceAtLeast(1), palette.hairline)
        }
        val pad = dp(context, 4)
        setPadding(pad, pad, pad, pad)
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = dp(context, 4) }
        val selectedText = context.getString(R.string.cd_selected)
        val notSelectedText = context.getString(R.string.cd_not_selected)
        for ((value, label) in options) {
            val isOn = value == selected
            val bg = StateListDrawable().apply {
                addState(intArrayOf(android.R.attr.state_focused), GradientDrawable().apply {
                    cornerRadius = dp(context, 999).toFloat()
                    setColor(if (isOn) palette.accent else Color.TRANSPARENT)
                    setStroke(dp(context, 3), palette.textPrimary)
                })
                addState(intArrayOf(), GradientDrawable().apply {
                    cornerRadius = dp(context, 999).toFloat()
                    setColor(if (isOn) palette.accent else Color.TRANSPARENT)
                })
            }
            addView(TextView(context).apply {
                text = label
                style(this, TextStyle.LABEL)
                gravity = Gravity.CENTER
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
                setTextColor(if (isOn) palette.onAccent else palette.textSecondary)
                background = bg
                isFocusable = true
                isClickable = true
                this.isSelected = isOn
                ViewCompat.setStateDescription(this, if (isOn) selectedText else notSelectedText)
                minimumHeight = dp(context, 44)
                setPadding(dp(context, 8), dp(context, 8), dp(context, 8), dp(context, 8))
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                TextViewCompat.setAutoSizeTextTypeUniformWithConfiguration(this, 10, 15, 1, TypedValue.COMPLEX_UNIT_SP)
                setOnClickListener { if (!isOn) onSelected(value) }
            })
        }
    }

    /** Wrapping chips for 4 to 8 options (frame-rate limits, themes, languages). */
    fun <T> chipRow(
        context: Context,
        options: List<Pair<T, String>>,
        selected: T,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        onSelected: (T) -> Unit
    ): ChipGroup = ChipGroup(context).apply {
        isSingleSelection = true
        isSelectionRequired = true
        chipSpacingHorizontal = dp(context, 8)
        chipSpacingVertical = dp(context, 8)
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = dp(context, 4) }
        val states = arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf())
        val selectedText = context.getString(R.string.cd_selected)
        val notSelectedText = context.getString(R.string.cd_not_selected)
        for ((value, label) in options) {
            val isOn = value == selected
            addView(Chip(context).apply {
                id = View.generateViewId()
                text = label
                style(this, TextStyle.LABEL)
                isCheckable = true
                isChecked = isOn
                isCheckedIconVisible = false
                chipBackgroundColor = ColorStateList(states, intArrayOf(palette.accent, surface2()))
                setTextColor(ColorStateList(states, intArrayOf(palette.onAccent, palette.textPrimary)))
                chipStrokeWidth = 0f
                chipCornerRadius = dp(context, 999).toFloat()
                chipMinHeight = dp(context, 44).toFloat()
                chipStartPadding = dp(context, 6).toFloat()
                chipEndPadding = dp(context, 6).toFloat()
                ViewCompat.setStateDescription(this, if (isOn) selectedText else notSelectedText)
                setOnClickListener {
                    if (isOn) isChecked = true else onSelected(value)
                }
            })
        }
    }

    /** Title + note + control, used by choices that are not switches or sliders. */
    fun labeledControl(
        context: Context,
        title: String,
        control: View,
        note: Any? = null,   // (a String note, or a View such as expandableNote)
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, dp(context, 8), 0, dp(context, 4))
        if (title.isNotBlank()) addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary).apply {
            setPadding(dp(context, 4), 0, dp(context, 4), dp(context, 8))
        })
        addView(control)
        if (note is View) {
            addView(spacer(context, 4))
            addView(note)
        } else if (note is String && note.isNotBlank()) {
            addView(spacer(context, 4))
            addView(note(context, note, palette))
        }
    }

    /** The details shown expanded, by their text: a rebuilt page (a progress tick, a theme change) keeps them open. */
    private val expandedDetails = HashSet<String>()

    /**
     * One short line, then a "Read more" text button that opens [detail] inline (animated unless animations are off,
     * the reduced-motion setting) and closes it again with "Show less". TalkBack reads the button's state as expanded or
     * collapsed. No [detail]: the short line alone.
     */
    fun expandableNote(
        context: Context,
        short: String,
        detail: String?,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        addView(note(context, short, palette))
        if (detail.isNullOrBlank()) return@apply
        val body = note(context, detail, palette)
        val toggle = button(context, "", ButtonKind.QUIET, palette) {}
        fun show(open: Boolean) {
            body.visibility = if (open) View.VISIBLE else View.GONE
            toggle.text = context.getString(if (open) R.string.action_show_less else R.string.action_read_more)
            ViewCompat.setStateDescription(toggle, context.getString(if (open) R.string.cd_expanded else R.string.cd_collapsed))
        }
        toggle.apply {
            setTextColor(palette.accent)
            minimumHeight = dp(context, 48)
            minHeight = dp(context, 48)
            setPadding(dp(context, 4), 0, dp(context, 4), 0)
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT)
            setOnClickListener {
                val open = body.visibility != View.VISIBLE
                if (open) expandedDetails.add(detail) else expandedDetails.remove(detail)
                if (animationsOn()) (rootView as? ViewGroup)?.let { android.transition.TransitionManager.beginDelayedTransition(it) }
                show(open)
            }
        }
        show(detail in expandedDetails)
        addView(body)
        addView(toggle)
    }

    fun switchRow(
        context: Context,
        title: String,
        subtitle: String? = null,
        checked: Boolean,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        onChanged: (Boolean) -> Unit
    ): LinearLayout {
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isFocusable = true
            isClickable = true
            minimumHeight = dp(context, 56)
            background = focusRingDrawable(context, 14, palette)
            setPadding(dp(context, 4), dp(context, 8), dp(context, 4), dp(context, 8))
        }
        val labels = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(context, 12)
            }
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        }
        labels.addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary))
        if (!subtitle.isNullOrBlank()) {
            labels.addView(spacer(context, 2))
            labels.addView(text(context, subtitle, TextStyle.BODY_SMALL, palette.textMuted))
        }
        val states = arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf())
        val sw = MaterialSwitch(context).apply {
            isChecked = checked
            contentDescription = if (subtitle.isNullOrBlank()) title else "$title. $subtitle"
            thumbTintList = ColorStateList(states, intArrayOf(palette.onAccent, palette.textSecondary))
            trackTintList = ColorStateList(states, intArrayOf(palette.accent, white(0.16f)))
            trackDecorationTintList = ColorStateList(states, intArrayOf(palette.accent, Color.TRANSPARENT))
            setOnCheckedChangeListener { _, isChecked -> onChanged(isChecked) }
        }
        row.setOnClickListener { sw.toggle() }
        row.addView(labels)
        row.addView(sw)
        return row
    }

    fun snapSliderValue(
        value: Float,
        valueFrom: Float,
        valueTo: Float,
        stepSize: Float
    ): Float {
        val clamped = value.coerceIn(valueFrom, valueTo)
        if (stepSize <= 0f) return clamped
        val snapped = valueFrom + kotlin.math.round((clamped - valueFrom) / stepSize) * stepSize
        return snapped.coerceIn(valueFrom, valueTo)
    }

    fun sliderRow(
        context: Context,
        title: String,
        valueFrom: Float,
        valueTo: Float,
        stepSize: Float,
        initialValue: Float,
        formatter: (Float) -> String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        note: String? = null,
        onChanged: (Float) -> Unit
    ): LinearLayout {
        val snappedInitial = snapSliderValue(initialValue, valueFrom, valueTo, stepSize)
        val container = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(context, 8), 0, dp(context, 2))
        }
        val header = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(context, 4), 0, dp(context, 4), 0)
        }
        header.addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary).apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(context, 8)
            }
        })
        val valueView = text(context, formatter(snappedInitial), TextStyle.LABEL, palette.textPrimary).apply {
            fontFeatureSettings = "tnum"
        }
        header.addView(valueView)
        container.addView(header)
        container.addView(Slider(context).apply {
            contentDescription = title
            this.valueFrom = valueFrom
            this.valueTo = valueTo
            this.stepSize = stepSize
            this.value = snappedInitial
            isTickVisible = false
            trackStopIndicatorSize = 0
            setLabelFormatter { formatter(it) }
            trackActiveTintList = ColorStateList.valueOf(palette.accent)
            trackInactiveTintList = ColorStateList.valueOf(surface2())
            thumbTintList = ColorStateList.valueOf(palette.accent)
            haloTintList = ColorStateList.valueOf(ClaysongDesignTokens.withAlpha(palette.accent, 0.24f))
            addOnChangeListener { _, v, fromUser ->
                valueView.text = formatter(v)
                ViewCompat.setStateDescription(this, formatter(v))
                if (fromUser) onChanged(v)
            }
            ViewCompat.setStateDescription(this, formatter(snappedInitial))
        })
        if (!note.isNullOrBlank()) container.addView(note(context, note, palette))
        return container
    }

    // --- Buttons ---

    fun button(
        context: Context,
        label: String,
        kind: ButtonKind = ButtonKind.SECONDARY,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        iconRes: Int? = null,
        big: Boolean = false,
        onClick: () -> Unit
    ): MaterialButton = MaterialButton(context).apply {
        text = label
        isAllCaps = false
        style(this, if (big) TextStyle.TITLE else TextStyle.LABEL)
        val (bg, fg) = when (kind) {
            ButtonKind.PRIMARY -> palette.accent to palette.onAccent
            ButtonKind.SECONDARY -> surface2() to palette.textPrimary
            ButtonKind.QUIET -> Color.TRANSPARENT to palette.textSecondary
            ButtonKind.DANGER -> palette.danger to palette.onAccent
        }
        val disabled = arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf())
        backgroundTintList = ColorStateList(disabled, intArrayOf(surface1(), bg))
        setTextColor(ColorStateList(disabled, intArrayOf(palette.textMuted, fg)))
        rippleColor = ColorStateList.valueOf(ClaysongDesignTokens.withAlpha(if (kind == ButtonKind.PRIMARY) palette.onAccent else Color.WHITE, 0.16f))
        if (kind == ButtonKind.SECONDARY) {
            strokeColor = ColorStateList.valueOf(palette.hairline)
            strokeWidth = dp(context, 1).coerceAtLeast(1)
        }
        val radius = if (big) 22 else 16
        cornerRadius = dp(context, radius)
        val h = if (big) 64 else 52
        minimumHeight = dp(context, h)
        minHeight = dp(context, h)
        insetTop = 0
        insetBottom = 0
        elevation = 0f
        stateListAnimator = null
        setPadding(dp(context, if (big) 24 else 18), 0, dp(context, if (big) 24 else 18), 0)
        maxLines = 2
        if (iconRes != null) {
            setIconResource(iconRes)
            iconTint = ColorStateList(disabled, intArrayOf(palette.textMuted, fg))
            iconSize = dp(context, if (big) 24 else 20)
            iconPadding = dp(context, 10)
            iconGravity = MaterialButton.ICON_GRAVITY_TEXT_START
        }
        foreground = focusRingDrawable(context, radius, palette)
        setOnClickListener { onClick() }
    }

    fun heroPlayButton(
        context: Context,
        label: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        iconRes: Int = R.drawable.ic_cs_play,
        onClick: () -> Unit
    ): MaterialButton = button(context, label, ButtonKind.PRIMARY, palette, iconRes, big = true, onClick = onClick)

    fun primaryButton(
        context: Context,
        label: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        iconRes: Int? = null,
        onClick: () -> Unit
    ): MaterialButton = button(context, label, ButtonKind.PRIMARY, palette, iconRes, onClick = onClick)

    fun outlinedButton(
        context: Context,
        label: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        iconRes: Int? = null,
        onClick: () -> Unit
    ): MaterialButton = button(context, label, ButtonKind.SECONDARY, palette, iconRes, onClick = onClick)

    fun fullWidth(view: View, topMarginDp: Int = 0): View = view.apply {
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { topMargin = dp(context, topMarginDp) }
    }

    fun spacer(context: Context, heightDp: Int): View = View(context).apply {
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(context, heightDp))
    }

    // --- Icons, rows, banners ---

    fun icon(context: Context, res: Int, color: Int, sizeDp: Int = 24): ImageView = ImageView(context).apply {
        setImageResource(res)
        imageTintList = ColorStateList.valueOf(color)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        layoutParams = LinearLayout.LayoutParams(dp(context, sizeDp), dp(context, sizeDp))
    }

    fun iconTile(context: Context, res: Int, color: Int, sizeDp: Int = 40): FrameLayout = FrameLayout(context).apply {
        background = GradientDrawable().apply { cornerRadius = dp(context, 12).toFloat(); setColor(tint(color)) }
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        layoutParams = LinearLayout.LayoutParams(dp(context, sizeDp), dp(context, sizeDp))
        addView(icon(context, res, color, 22).apply {
            layoutParams = FrameLayout.LayoutParams(dp(context, 22), dp(context, 22), Gravity.CENTER)
        })
    }

    /** A tappable row: icon tile, title, one-line detail, optional trailing value, chevron. The whole row is one target. */
    fun navRow(
        context: Context,
        iconRes: Int,
        title: String,
        detail: String? = null,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        trailing: String? = null,
        tone: Int = palette.accent,
        onClick: () -> Unit
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = dp(context, 64)
        isFocusable = true
        isClickable = true
        val radius = dp(context, 20).toFloat()
        background = android.graphics.drawable.RippleDrawable(
            ColorStateList.valueOf(white(0.10f)),
            GradientDrawable().apply { cornerRadius = radius; setColor(palette.glassTint); setStroke(dp(context, 1).coerceAtLeast(1), palette.hairline) },
            null
        )
        foreground = focusRingDrawable(context, 20, palette)
        setPadding(dp(context, 14), dp(context, 12), dp(context, 12), dp(context, 12))
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = dp(context, 10) }
        contentDescription = listOfNotNull(title, detail, trailing).joinToString(". ")
        addView(iconTile(context, iconRes, tone).apply {
            (layoutParams as LinearLayout.LayoutParams).marginEnd = dp(context, 14)
        })
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary))
            if (!detail.isNullOrBlank()) {
                addView(text(context, detail, TextStyle.BODY_SMALL, palette.textMuted).apply {
                    maxLines = 2
                    ellipsize = TextUtils.TruncateAt.END
                })
            }
        })
        if (!trailing.isNullOrBlank()) {
            addView(text(context, trailing, TextStyle.LABEL, palette.textSecondary).apply {
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                setPadding(dp(context, 8), 0, dp(context, 4), 0)
            })
        }
        addView(icon(context, R.drawable.ic_cs_chevron, palette.textMuted, 20).apply {
            if (layoutDirection == View.LAYOUT_DIRECTION_RTL) scaleX = -1f
        })
        setOnClickListener { onClick() }
    }

    /** A tappable setting row: title on the left, current value and a chevron on the right. */
    fun valueRow(
        context: Context,
        title: String,
        value: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        onClick: () -> Unit
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = dp(context, 56)
        isFocusable = true
        isClickable = true
        contentDescription = "$title. $value"
        background = android.graphics.drawable.RippleDrawable(ColorStateList.valueOf(white(0.10f)), null,
            GradientDrawable().apply { cornerRadius = dp(context, 14).toFloat(); setColor(Color.WHITE) })
        foreground = focusRingDrawable(context, 14, palette)
        setPadding(dp(context, 4), dp(context, 8), dp(context, 4), dp(context, 8))
        addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary).apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        addView(text(context, value, TextStyle.BODY_SMALL, palette.textSecondary).apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            setPadding(dp(context, 8), 0, dp(context, 4), 0)
        })
        addView(icon(context, R.drawable.ic_cs_chevron, palette.textMuted, 20).apply {
            if (layoutDirection == View.LAYOUT_DIRECTION_RTL) scaleX = -1f
        })
        setOnClickListener { onClick() }
    }

    fun toneIcon(tone: StatusTone): Int = when (tone) {
        StatusTone.OK -> R.drawable.ic_cs_check
        StatusTone.WARN -> R.drawable.ic_cs_warning
        StatusTone.DANGER -> R.drawable.ic_cs_error
        StatusTone.INFO -> R.drawable.ic_cs_info
    }

    /** Inline message on a tinted panel; replaces toasts for anything the player must read. Announced politely by TalkBack. */
    fun banner(
        context: Context,
        tone: StatusTone,
        message: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        title: String? = null,
        detail: String? = null,
        actionLabel: String? = null,
        onAction: (() -> Unit)? = null
    ): LinearLayout {
        val color = palette.toneColor(tone)
        return LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            background = GradientDrawable().apply { cornerRadius = dp(context, 16).toFloat(); setColor(tint(color)) }
            setPadding(dp(context, 14), dp(context, 14), dp(context, 14), dp(context, 14))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = dp(context, 12) }
            ViewCompat.setAccessibilityLiveRegion(this, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE)
            addView(icon(context, toneIcon(tone), color, 22).apply {
                (layoutParams as LinearLayout.LayoutParams).marginEnd = dp(context, 12)
            })
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                if (!title.isNullOrBlank()) {
                    addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary))
                    addView(spacer(context, 2))
                }
                addView(text(context, message, TextStyle.BODY_SMALL, palette.textSecondary))
                if (!detail.isNullOrBlank()) {
                    addView(spacer(context, 4))
                    addView(text(context, detail, TextStyle.BODY_SMALL, palette.textMuted).apply { textSize = 12f })
                }
                if (actionLabel != null && onAction != null) {
                    addView(button(context, actionLabel, ButtonKind.SECONDARY, palette) { onAction() }.apply {
                        layoutParams = LinearLayout.LayoutParams(
                            LinearLayout.LayoutParams.WRAP_CONTENT,
                            LinearLayout.LayoutParams.WRAP_CONTENT
                        ).apply { topMargin = dp(context, 10) }
                    })
                }
            })
        }
    }

    /** Icon + title + body, for short explanatory lists (Welcome facts, failing phone checks). */
    fun factRow(
        context: Context,
        iconRes: Int,
        title: String,
        body: String,
        color: Int,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        setPadding(0, dp(context, 8), 0, dp(context, 8))
        isFocusable = true
        contentDescription = "$title. $body"
        addView(iconTile(context, iconRes, color, 36).apply {
            (layoutParams as LinearLayout.LayoutParams).marginEnd = dp(context, 14)
        })
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            addView(text(context, title, TextStyle.ROW_TITLE, palette.textPrimary))
            addView(spacer(context, 2))
            addView(text(context, body, TextStyle.BODY_SMALL, palette.textSecondary))
        })
    }

    /** Progress: big percentage, time left on the right, a step line and an animated bar. */
    fun meter(
        context: Context,
        percent: Int,
        eta: String,
        step: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        isFocusable = true
        contentDescription = "${context.getString(R.string.unit_percent, percent)}. $step. $eta"
        ViewCompat.setAccessibilityLiveRegion(this, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE)
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.BOTTOM
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            addView(text(context, context.getString(R.string.unit_percent, percent), TextStyle.BIG_NUMBER, palette.textPrimary).apply {
                fontFeatureSettings = "tnum"
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            })
            addView(text(context, eta, TextStyle.BODY_SMALL, palette.textSecondary).apply { setPadding(0, 0, 0, dp(context, 6)) })
        })
        addView(spacer(context, 8))
        addView(stepProgressBar(context, percent / 100f, palette, heightDp = 10))
        addView(spacer(context, 8))
        addView(text(context, step, TextStyle.BODY_SMALL, palette.textSecondary).apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        })
    }

    // --- Pages ---

    /** Back arrow + title, with an optional overline above the title (Setup's "Step 2 of 4"). */
    fun pageHeader(
        context: Context,
        title: String,
        palette: ClaysongUiPalette = ClaysongDesignTokens.current,
        overline: String? = null,
        trailing: View? = null,
        onBack: () -> Unit
    ): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(context, 4), dp(context, 4), dp(context, 12), dp(context, 4))
        addView(ImageView(context).apply {
            setImageResource(R.drawable.ic_cs_back)
            imageTintList = ColorStateList.valueOf(palette.textPrimary)
            contentDescription = context.getString(R.string.action_back)
            scaleType = ImageView.ScaleType.CENTER
            if (layoutDirection == View.LAYOUT_DIRECTION_RTL) scaleX = -1f
            isFocusable = true
            isClickable = true
            background = android.graphics.drawable.RippleDrawable(ColorStateList.valueOf(white(0.14f)), null,
                GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(Color.WHITE) })
            foreground = focusRingDrawable(context, 28, palette)
            layoutParams = LinearLayout.LayoutParams(dp(context, 56), dp(context, 56)).apply { marginEnd = dp(context, 4) }
            setOnClickListener { onBack() }
        })
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            if (!overline.isNullOrBlank()) addView(text(context, overline.uppercase(Locale.getDefault()), TextStyle.OVERLINE, palette.textMuted).apply {
                contentDescription = overline
            })
            if (title.isNotBlank()) addView(headline(context, title, palette).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
        })
        if (trailing != null) addView(trailing)
    }

    /**
     * A sub-page: fixed [header] above a scrolling, centred content column capped at [maxWidthDp]. The column carries
     * [PAGE_COLUMN_TAG] so the activity can put an inline notice at its top.
     */
    fun page(
        context: Context,
        header: View?,
        maxWidthDp: Int = CONTENT_MAX_WIDTH_DP,
        content: LinearLayout.() -> Unit
    ): LinearLayout {
        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        }
        if (header != null) {
            root.addView(FrameLayout(context).apply {
                addView(MaxWidthColumn(context, dp(context, maxWidthDp + 32)).apply { addView(header) },
                    FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.CENTER_HORIZONTAL))
            })
        }
        val column = MaxWidthColumn(context, dp(context, maxWidthDp)).apply {
            tag = PAGE_COLUMN_TAG
            setPadding(dp(context, 16), dp(context, 4), dp(context, 16), dp(context, 32))
            content()
        }
        root.addView(ScrollView(context).apply {
            tag = PAGE_SCROLL_TAG
            isFillViewport = true
            isVerticalScrollBarEnabled = false
            clipToPadding = false
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f)
            addView(FrameLayout(context).apply {
                addView(column, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.CENTER_HORIZONTAL))
            })
        })
        return root
    }

    /**
     * Progress ticks without a rebuild: when [new] (a fresh build of the same page) has [old]'s exact view tree and the same
     * texts everywhere outside the subtrees tagged with one of [liveTags], copies the live subtrees' texts, colours,
     * tags, visibility and bars into [old] and returns true. No view is removed or added, so the scroll position and
     * every height stay put. False (nothing touched): the caller rebuilds.
     */
    fun syncInPlace(old: View, new: View, liveTags: Set<Any?>): Boolean {
        if (!sameShape(old, new, false, liveTags)) return false
        copyLive(old, new, false, liveTags)
        return true
    }

    private fun sameShape(a: View, b: View, live: Boolean, liveTags: Set<Any?>): Boolean {
        if (a.javaClass != b.javaClass) return false
        val inLive = live || b.tag in liveTags
        if (!inLive) {
            if (a.visibility != b.visibility || a.tag != b.tag) return false
            if (a is TextView && a.text.toString() != (b as TextView).text.toString()) return false
            // (a choice's selection is part of the shape: segmentedChips only shows a tap through the rebuild, so a page
            // kept in place left the old chip lit and the settings page looked frozen)
            if (a.isSelected != b.isSelected) return false
            if (a is android.widget.Checkable && a.isChecked != (b as android.widget.Checkable).isChecked) return false
        }
        if (a is ViewGroup) {
            b as ViewGroup
            if (a.childCount != b.childCount) return false
            for (i in 0 until a.childCount) if (!sameShape(a.getChildAt(i), b.getChildAt(i), inLive, liveTags)) return false
        }
        return true
    }

    private fun copyLive(a: View, b: View, live: Boolean, liveTags: Set<Any?>) {
        val inLive = live || b.tag in liveTags
        if (inLive) {
            if (a.visibility != b.visibility) a.visibility = b.visibility
            a.tag = b.tag
            a.contentDescription = b.contentDescription
            if (a is TextView) {
                b as TextView
                if (a.text.toString() != b.text.toString()) a.text = b.text
                a.setTextColor(b.textColors)
            }
            if (a is android.widget.ProgressBar) {
                b as android.widget.ProgressBar
                if (a.isIndeterminate != b.isIndeterminate) a.isIndeterminate = b.isIndeterminate
                if (a.progress != b.progress) a.progress = b.progress
            }
        }
        if (a is ViewGroup) for (i in 0 until a.childCount) copyLive(a.getChildAt(i), (b as ViewGroup).getChildAt(i), inLive, liveTags)
    }

    fun isWide(context: Context): Boolean = context.resources.configuration.screenWidthDp >= 600

    fun animationsOn(): Boolean = ValueAnimator.areAnimatorsEnabled()

    /** Page change motion: fade in and slide 24 dp from the direction of travel (ROADMAP 2.4). */
    fun animateEnter(view: View, forward: Boolean) {
        if (!animationsOn()) return
        val shift = dp(view.context, 24).toFloat() * if (forward) 1f else -1f
        val rtl = view.layoutDirection == View.LAYOUT_DIRECTION_RTL
        view.alpha = 0f
        view.translationX = if (rtl) -shift else shift
        view.animate().alpha(1f).translationX(0f).setDuration(220).setInterpolator(DecelerateInterpolator(1.6f)).start()
    }

    /** Confirmation dialog with a verb on the confirm button. */
    fun confirm(
        context: Context,
        title: String,
        message: String,
        confirmLabel: String,
        cancelLabel: String = context.getString(R.string.action_cancel),
        trackDialog: (Dialog) -> Unit = {},
        onCancel: () -> Unit = {},
        onConfirm: () -> Unit
    ) {
        val dialog = com.google.android.material.dialog.MaterialAlertDialogBuilder(context)
            .setTitle(title)
            .setMessage(message)
            .setPositiveButton(confirmLabel) { _, _ -> onConfirm() }
            .setNegativeButton(cancelLabel) { _, _ -> onCancel() }
            .setOnCancelListener { onCancel() }
            .create()
        trackDialog(dialog)
        dialog.show()
    }

    // --- Formatting ---

    fun gb(value: Double): String = String.format(Locale.getDefault(), "%.1f", value)

    fun gbWhole(value: Double): String = String.format(Locale.getDefault(), "%.0f", value)

    /** "10" for whole numbers, "6.3" otherwise. */
    fun gbSmart(value: Double): String = if (value == Math.floor(value)) gbWhole(value) else gb(value)

    fun formatDuration(context: Context, seconds: Long): String {
        val totalMin = (seconds / 60L).coerceAtLeast(1L)
        val h = totalMin / 60L
        val m = totalMin % 60L
        return if (h > 0) context.getString(R.string.time_hours_minutes, h.toInt(), m.toInt())
        else context.getString(R.string.time_minutes, m.toInt())
    }

    fun formatPlayTime(context: Context, seconds: Long): String =
        if (seconds <= 0L) context.getString(R.string.home_never_played) else formatDuration(context, seconds)

    fun formatAgo(epochMs: Long, nowMs: Long = System.currentTimeMillis()): String =
        DateUtils.getRelativeTimeSpanString(epochMs, nowMs, DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE).toString()

    fun formatDateTime(context: Context, epochMs: Long): String =
        DateUtils.formatDateTime(context, epochMs, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_MONTH)

    // --- Hardware readiness ---

    /**
     * Collects live device hardware metrics (RAM, free storage, SoC model,
     * thermal headroom, kernel page size, ABI) and evaluates them via
     * [DeviceReadinessChecker].
     */
    fun probeDeviceReadiness(context: Context, dataDir: File): Pair<DeviceReadinessChecker.DeviceProfile, DeviceReadinessChecker.ReadinessReport> {
        val am = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
        val memInfo = ActivityManager.MemoryInfo()
        am?.getMemoryInfo(memInfo)
        val totalRam = memInfo.totalMem.coerceAtLeast(0L)

        val storageTarget = if (dataDir.exists()) dataDir else context.filesDir
        val statFs = runCatching { StatFs(storageTarget.absolutePath) }.getOrNull()
        val freeStorage = statFs?.availableBytes ?: 0L

        val socModel = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Build.SOC_MODEL.orEmpty().ifBlank { Build.HARDWARE.orEmpty() }
        } else {
            Build.HARDWARE.orEmpty()
        }
        val gpuHint = "${Build.BOARD} ${Build.HARDWARE} $socModel"

        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager
        val thermalHeadroom = when (pm?.currentThermalStatus ?: PowerManager.THERMAL_STATUS_NONE) {
            PowerManager.THERMAL_STATUS_NONE -> 0.1f
            PowerManager.THERMAL_STATUS_LIGHT -> 0.45f
            PowerManager.THERMAL_STATUS_MODERATE -> 0.65f
            PowerManager.THERMAL_STATUS_SEVERE -> 0.80f
            PowerManager.THERMAL_STATUS_CRITICAL,
            PowerManager.THERMAL_STATUS_EMERGENCY,
            PowerManager.THERMAL_STATUS_SHUTDOWN -> 0.98f
            else -> 0.2f
        }

        val pageSize = runCatching { Os.sysconf(OsConstants._SC_PAGESIZE).toInt() }
            .getOrDefault(DeviceReadinessChecker.PAGE_SIZE_4KB)

        val isArm64 = Build.SUPPORTED_64_BIT_ABIS.any { it.contains("arm64", ignoreCase = true) }

        val externalOrFiles = context.getExternalFilesDir(null) ?: context.filesDir
        val hasInstalledPack = BuildConfig.IS_LOCAL_DEV_BUNDLED ||
            File(externalOrFiles, "image.bin").exists() ||
            File(dataDir, "image.bin").exists() ||
            PackImporter.resolveInstalledGameLib(dataDir, context.filesDir) != null

        val profile = DeviceReadinessChecker.DeviceProfile(
            socName = socModel.ifBlank { "Unknown SoC" },
            gpuRenderer = gpuHint.trim(),
            totalRamBytes = totalRam,
            freeStorageBytes = freeStorage,
            androidApiLevel = Build.VERSION.SDK_INT,
            thermalHeadroom = thermalHeadroom,
            pageSizeBytes = pageSize,
            isArm64 = isArm64,
            hasInstalledPack = hasInstalledPack
        )
        return profile to DeviceReadinessChecker.evaluate(profile)
    }

    fun detectDeviceClass(socName: String): PresetCatalog.DeviceClass {
        val lower = socName.lowercase(Locale.US)
        return when {
            lower.contains("8850") || lower.contains("elite gen 5") -> PresetCatalog.DeviceClass.SD_8_ELITE_GEN5
            lower.contains("8750") || lower.contains("elite") -> PresetCatalog.DeviceClass.SD_8_ELITE
            lower.contains("8650") || lower.contains("8 gen 3") -> PresetCatalog.DeviceClass.SD_8_GEN3
            else -> PresetCatalog.DeviceClass.SD_8_GEN2
        }
    }
}
