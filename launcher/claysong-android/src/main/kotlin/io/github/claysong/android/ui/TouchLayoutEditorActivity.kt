// SPDX-License-Identifier: GPL-3.0-or-later
// Touch overlay vector assets and default geometry adapted from Eden Emulator Project / yuzu Emulator Project.
package io.github.claysong.android.ui

import android.content.Context
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Bundle
import android.view.Display
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.annotation.DrawableRes
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.android.material.button.MaterialButton
import com.google.android.material.materialswitch.MaterialSwitch
import com.google.android.material.slider.Slider
import io.github.claysong.android.R
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.launchercore.ThemeEngine
import io.github.claysong.launchercore.TouchControllerModel
import org.json.JSONObject
import java.util.Calendar
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.round
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Interactive full-screen Eden-style on-screen gamepad layout editor.
 * Allows selecting Cover / Inner / Candybar profiles, dragging controls with
 * optional snap-to-grid, adjusting global scale and opacity, resetting defaults,
 * and persisting layouts to [ClaysongSettingsStore].
 */
class TouchLayoutEditorActivity : AppCompatActivity() {

    private lateinit var settings: ClaysongSettingsStore
    private lateinit var canvasView: TouchEditorCanvasView
    private lateinit var profileButtons: Map<TouchControllerModel.ScreenProfile, MaterialButton>
    private lateinit var snapSwitch: MaterialSwitch
    private lateinit var scaleSlider: Slider
    private lateinit var opacitySlider: Slider
    private lateinit var scaleValueLabel: TextView
    private lateinit var opacityValueLabel: TextView
    private var activePalette: ClaysongUiPalette = ClaysongDesignTokens.current

    private var activeProfile: TouchControllerModel.ScreenProfile =
        TouchControllerModel.ScreenProfile.CANDYBAR
    private val workingLayouts = mutableMapOf<TouchControllerModel.ScreenProfile, TouchControllerModel.TouchLayout>()
    private var hasUnsavedChanges: Boolean = false
    private var isBindingProfile: Boolean = false
    private var discardDialog: AlertDialog? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        settings = ClaysongSettingsStore(this)
        applyConfiguredTheme()
        super.onCreate(savedInstanceState)
        QaHooks.apply(this)

        for (profile in TouchControllerModel.ScreenProfile.entries) {
            val loaded = settings.loadTouchLayout(profile)
            val savedJson = savedInstanceState?.getString(STATE_LAYOUT_PREFIX + profile.name)
            workingLayouts[profile] = if (!savedJson.isNullOrBlank()) {
                runCatching { deserializeLayoutJson(savedJson, profile, loaded) }.getOrDefault(loaded)
            } else {
                loaded
            }
        }

        val initialProfileName = savedInstanceState?.getString(STATE_ACTIVE_PROFILE)
            ?: intent.getStringExtra(EXTRA_PROFILE)
        activeProfile = TouchControllerModel.ScreenProfile.entries.firstOrNull {
            it.name.equals(initialProfileName, ignoreCase = true)
        } ?: TouchControllerModel.ScreenProfile.CANDYBAR
        hasUnsavedChanges = savedInstanceState?.getBoolean(STATE_IS_DIRTY, false) ?: false

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (!hasUnsavedChanges) {
                    finish()
                    return
                }
                discardDialog?.dismiss()
                discardDialog = com.google.android.material.dialog.MaterialAlertDialogBuilder(this@TouchLayoutEditorActivity)
                    .setTitle(R.string.editor_discard_title)
                    .setMessage(R.string.editor_discard_body)
                    .setPositiveButton(R.string.action_discard) { _, _ -> finish() }
                    .setNegativeButton(R.string.editor_keep, null)
                    .show()
            }
        })

        configureFullscreen()
        setContentView(buildContentView())
        bindProfile(activeProfile)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(STATE_ACTIVE_PROFILE, activeProfile.name)
        outState.putBoolean(STATE_IS_DIRTY, hasUnsavedChanges)
        for ((profile, layout) in workingLayouts) {
            outState.putString(STATE_LAYOUT_PREFIX + profile.name, serializeLayoutJson(layout))
        }
    }

    override fun onDestroy() {
        discardDialog?.dismiss()
        discardDialog = null
        super.onDestroy()
    }

    private fun applyConfiguredTheme() {
        val hour = Calendar.getInstance().get(Calendar.HOUR_OF_DAY)
        val effectiveMode = if (settings.themeMode == ThemeEngine.ThemeMode.AUTO) {
            ThemeEngine.resolveForHour(hour)
        } else {
            settings.themeMode
        }
        activePalette = ClaysongDesignTokens.forMode(effectiveMode, hour)
        ClaysongDesignTokens.current = activePalette
        val styleRes = when (effectiveMode) {
            ThemeEngine.ThemeMode.TERRACOTTA -> R.style.Theme_Claysong_Terracotta
            ThemeEngine.ThemeMode.SUNRISE -> R.style.Theme_Claysong_Sunrise
            ThemeEngine.ThemeMode.MEADOW -> R.style.Theme_Claysong_Meadow
            ThemeEngine.ThemeMode.DUSK -> R.style.Theme_Claysong_Dusk
            ThemeEngine.ThemeMode.AUTO -> R.style.Theme_Claysong_Terracotta
        }
        setTheme(styleRes)
    }

    private fun configureFullscreen() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }

    private fun buildContentView(): View {
        val palette = activePalette
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(palette.bg)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        val toolbarRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(palette.glassTintStrong)
            setPadding(dp(10), dp(6), dp(10), dp(6))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        }

        val toolbarScroll = HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            isHorizontalFadingEdgeEnabled = true
            setFadingEdgeLength(dp(16))
            layoutParams = LinearLayout.LayoutParams(
                0,
                LinearLayout.LayoutParams.WRAP_CONTENT,
                1f
            )
        }

        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        bar.addView(android.widget.ImageView(this).apply {
            setImageResource(R.drawable.ic_cs_back)
            imageTintList = ColorStateList.valueOf(palette.textPrimary)
            contentDescription = getString(R.string.action_back)
            scaleType = android.widget.ImageView.ScaleType.CENTER
            isFocusable = true
            isClickable = true
            background = android.graphics.drawable.RippleDrawable(ColorStateList.valueOf(0x24FFFFFF), null,
                android.graphics.drawable.GradientDrawable().apply { shape = android.graphics.drawable.GradientDrawable.OVAL; setColor(0xFFFFFFFF.toInt()) })
            foreground = LauncherUiHelpers.focusRingDrawable(this@TouchLayoutEditorActivity, 24, palette)
            setOnClickListener { onBackPressedDispatcher.onBackPressed() }
        }, LinearLayout.LayoutParams(dp(48), dp(48)).apply { marginEnd = dp(4) })
        val title = LauncherUiHelpers.text(this, getString(R.string.editor_title), TextStyle.TITLE, palette.textPrimary).apply {
            setPadding(0, 0, dp(14), 0)
            androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
        }
        bar.addView(title)

        val btnMap = linkedMapOf<TouchControllerModel.ScreenProfile, MaterialButton>()
        val foldable = isFoldableHardware()
        for (profile in TouchControllerModel.ScreenProfile.entries) {
            if (!foldable &&
                (profile == TouchControllerModel.ScreenProfile.COVER ||
                    profile == TouchControllerModel.ScreenProfile.INNER)
            ) {
                continue
            }
            val label = when (profile) {
                TouchControllerModel.ScreenProfile.COVER -> getString(R.string.profile_cover)
                TouchControllerModel.ScreenProfile.INNER -> getString(R.string.profile_inner)
                TouchControllerModel.ScreenProfile.CANDYBAR -> getString(R.string.profile_phone)
            }
            val btn = MaterialButton(
                this,
                null,
                com.google.android.material.R.attr.materialButtonOutlinedStyle
            ).apply {
                text = label
                textSize = 12f
                isAllCaps = false
                minHeight = dp(44)
                minimumHeight = dp(44)
                minWidth = 0
                minimumWidth = 0
                insetTop = 0
                insetBottom = 0
                cornerRadius = dp(18)
                strokeWidth = dp(1)
                setPadding(dp(10), 0, dp(10), 0)
                setOnClickListener { bindProfile(profile) }
            }
            if (foldable) bar.addView(btn, LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { marginEnd = dp(6) })
            btnMap[profile] = btn
        }
        profileButtons = btnMap

        val switchStates = arrayOf(
            intArrayOf(android.R.attr.state_checked),
            intArrayOf()
        )
        snapSwitch = MaterialSwitch(this).apply {
            text = getString(R.string.editor_snap)
            setTextColor(palette.textPrimary)
            textSize = 14f
            setPadding(dp(8), 0, dp(6), 0)
            thumbTintList = ColorStateList(switchStates, intArrayOf(palette.onAccent, palette.textSecondary))
            trackTintList = ColorStateList(switchStates, intArrayOf(palette.accent, 0x29FFFFFF))
            trackDecorationTintList = ColorStateList(switchStates, intArrayOf(palette.accent, palette.hairline))
            setOnCheckedChangeListener { _, isChecked ->
                if (isBindingProfile) return@setOnCheckedChangeListener
                val cur = currentLayout().copy(snapToGrid = isChecked)
                workingLayouts[activeProfile] = cur
                hasUnsavedChanges = true
                canvasView.setLayout(cur)
            }
        }
        bar.addView(snapSwitch)

        bar.addView(LauncherUiHelpers.text(this, getString(R.string.editor_size), TextStyle.BODY_SMALL, palette.textSecondary).apply {
            setPadding(dp(16), 0, 0, 0)
        })
        scaleValueLabel = valueLabel(palette)

        scaleSlider = Slider(this).apply {
            contentDescription = getString(R.string.editor_size)
            isTickVisible = false
            trackStopIndicatorSize = 0
            valueFrom = 0.5f
            valueTo = 2.0f
            stepSize = 0.05f
            value = 1.0f
            trackActiveTintList = ColorStateList.valueOf(palette.accent)
            trackInactiveTintList = ColorStateList.valueOf(0x33FFFFFF)
            thumbTintList = ColorStateList.valueOf(palette.accent)
            haloTintList = ColorStateList.valueOf(ClaysongDesignTokens.withAlpha(palette.accent, 0.24f))
            addOnChangeListener { _, value, fromUser ->
                scaleValueLabel.text = getString(R.string.unit_percent, (value * 100).roundToInt())
                if (fromUser) {
                    val cur = currentLayout()
                    val updatedControls = cur.controls.mapValues { (_, c) -> c.copy(scale = value) }
                    val next = cur.copy(globalScale = value, controls = updatedControls)
                    workingLayouts[activeProfile] = next
                    hasUnsavedChanges = true
                    canvasView.setLayout(next)
                }
            }
        }
        bar.addView(scaleSlider, LinearLayout.LayoutParams(dp(120), LinearLayout.LayoutParams.WRAP_CONTENT))
        bar.addView(scaleValueLabel)

        bar.addView(LauncherUiHelpers.text(this, getString(R.string.editor_opacity), TextStyle.BODY_SMALL, palette.textSecondary).apply {
            setPadding(dp(12), 0, 0, 0)
        })
        opacityValueLabel = valueLabel(palette)

        opacitySlider = Slider(this).apply {
            contentDescription = getString(R.string.editor_opacity)
            isTickVisible = false
            trackStopIndicatorSize = 0
            valueFrom = 0.15f
            valueTo = 1.0f
            stepSize = 0.05f
            value = 0.65f
            trackActiveTintList = ColorStateList.valueOf(palette.accent)
            trackInactiveTintList = ColorStateList.valueOf(0x33FFFFFF)
            thumbTintList = ColorStateList.valueOf(palette.accent)
            haloTintList = ColorStateList.valueOf(ClaysongDesignTokens.withAlpha(palette.accent, 0.24f))
            addOnChangeListener { _, value, fromUser ->
                opacityValueLabel.text = getString(R.string.unit_percent, (value * 100).roundToInt())
                if (fromUser) {
                    val cur = currentLayout()
                    val updatedControls = cur.controls.mapValues { (_, c) -> c.copy(opacity = value) }
                    val next = cur.copy(globalOpacity = value, controls = updatedControls)
                    workingLayouts[activeProfile] = next
                    hasUnsavedChanges = true
                    canvasView.setLayout(next)
                }
            }
        }
        bar.addView(opacitySlider, LinearLayout.LayoutParams(dp(120), LinearLayout.LayoutParams.WRAP_CONTENT))
        bar.addView(opacityValueLabel)

        toolbarScroll.addView(bar)
        toolbarRow.addView(toolbarScroll)

        // Pinned right-side actions so Reset and Save are never clipped on any screen width
        val actionGroup = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply {
                marginStart = dp(8)
            }
        }

        val actionDivider = View(this).apply {
            setBackgroundColor(palette.hairline)
            layoutParams = LinearLayout.LayoutParams(dp(1).coerceAtLeast(1), dp(24)).apply {
                marginEnd = dp(8)
            }
        }
        actionGroup.addView(actionDivider)

        val resetBtn = LauncherUiHelpers.button(this, getString(R.string.action_reset), ButtonKind.QUIET, palette, R.drawable.ic_cs_restore) {
            LauncherUiHelpers.confirm(
                this,
                getString(R.string.editor_reset_title),
                getString(R.string.editor_reset_body),
                getString(R.string.action_reset)
            ) {
                val reset = if (canvasView.width > 0 && canvasView.height > 0) {
                    TouchControllerModel.defaultLayout(activeProfile, canvasView.width, canvasView.height, resources.displayMetrics.density)
                } else {
                    TouchControllerModel.defaultLayout(activeProfile)
                }
                workingLayouts[activeProfile] = reset
                hasUnsavedChanges = true
                bindProfile(activeProfile)
            }
        }.apply { compactToolbarButton(this) }
        actionGroup.addView(resetBtn, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { marginEnd = dp(6) })

        val saveBtn = LauncherUiHelpers.button(this, getString(R.string.action_save), ButtonKind.PRIMARY, palette, R.drawable.ic_cs_check) {
            for ((_, layout) in workingLayouts) {
                settings.saveTouchLayout(layout)
            }
            hasUnsavedChanges = false
            Toast.makeText(this, R.string.editor_saved, Toast.LENGTH_SHORT).show()
            setResult(RESULT_OK)
            finish()
        }.apply { compactToolbarButton(this) }
        actionGroup.addView(saveBtn)
        toolbarRow.addView(actionGroup)

        root.addView(toolbarRow)

        val toolbarBottomDivider = View(this).apply {
            setBackgroundColor(palette.hairline)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(1).coerceAtLeast(1)
            )
        }
        root.addView(toolbarBottomDivider)

        canvasView = TouchEditorCanvasView(this, palette) { updated ->
            workingLayouts[activeProfile] = updated
            hasUnsavedChanges = true
        }.apply {
            hintText = getString(R.string.editor_hint)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        }
        root.addView(canvasView)

        val basePadH = dp(10)
        val basePadV = dp(6)
        ViewCompat.setOnApplyWindowInsetsListener(root) { _, insets ->
            val barsAndCutout = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
            )
            toolbarRow.setPadding(
                basePadH + barsAndCutout.left,
                basePadV + barsAndCutout.top,
                basePadH + barsAndCutout.right,
                basePadV
            )
            insets
        }

        return root
    }

    private fun valueLabel(palette: ClaysongUiPalette): TextView =
        LauncherUiHelpers.text(this, "", TextStyle.LABEL, palette.textPrimary).apply {
            fontFeatureSettings = "tnum"
            minWidth = dp(52)
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
        }

    private fun compactToolbarButton(button: MaterialButton) {
        button.minHeight = dp(44)
        button.minimumHeight = dp(44)
        button.setPadding(dp(14), 0, dp(16), 0)
    }

    private fun currentLayout(): TouchControllerModel.TouchLayout =
        workingLayouts.getValue(activeProfile)

    private fun bindProfile(profile: TouchControllerModel.ScreenProfile) {
        activeProfile = profile
        val palette = activePalette
        val layout = currentLayout()
        isBindingProfile = true
        try {
            canvasView.setLayout(layout)
            snapSwitch.isChecked = layout.snapToGrid
            scaleSlider.value = LauncherUiHelpers.snapSliderValue(
                layout.globalScale,
                scaleSlider.valueFrom,
                scaleSlider.valueTo,
                scaleSlider.stepSize
            )
            scaleValueLabel.text = getString(R.string.unit_percent, (scaleSlider.value * 100).roundToInt())
            opacitySlider.value = LauncherUiHelpers.snapSliderValue(
                layout.globalOpacity,
                opacitySlider.valueFrom,
                opacitySlider.valueTo,
                opacitySlider.stepSize
            )
            opacityValueLabel.text = getString(R.string.unit_percent, (opacitySlider.value * 100).roundToInt())
        } finally {
            isBindingProfile = false
        }

        for ((p, btn) in profileButtons) {
            val selected = p == profile
            btn.backgroundTintList = ColorStateList.valueOf(
                if (selected) palette.accent else 0x16FFFFFF
            )
            btn.setTextColor(if (selected) palette.onAccent else palette.textSecondary)
            btn.strokeColor = ColorStateList.valueOf(
                if (selected) palette.accent else palette.hairline
            )
            btn.setTypeface(Typeface.DEFAULT, if (selected) Typeface.BOLD else Typeface.NORMAL)
        }
    }

    private fun serializeLayoutJson(layout: TouchControllerModel.TouchLayout): String {
        val root = JSONObject()
        root.put("profile", layout.profile.name)
        root.put("globalScale", layout.globalScale.toDouble())
        root.put("globalOpacity", layout.globalOpacity.toDouble())
        root.put("snapToGrid", layout.snapToGrid)
        root.put("gridStep", layout.gridStep.toDouble())
        val controlsObj = JSONObject()
        for ((id, placement) in layout.controls) {
            val c = JSONObject()
            c.put("normX", placement.normX.toDouble())
            c.put("normY", placement.normY.toDouble())
            c.put("radiusNorm", placement.radiusNorm.toDouble())
            c.put("scale", placement.scale.toDouble())
            c.put("opacity", placement.opacity.toDouble())
            c.put("visible", placement.visible)
            controlsObj.put(id.name, c)
        }
        root.put("controls", controlsObj)
        return root.toString()
    }

    private fun deserializeLayoutJson(
        raw: String,
        profile: TouchControllerModel.ScreenProfile,
        fallback: TouchControllerModel.TouchLayout
    ): TouchControllerModel.TouchLayout {
        val root = JSONObject(raw)
        val globalScale = root.optDouble("globalScale", fallback.globalScale.toDouble()).toFloat().coerceIn(0.5f, 2.0f)
        val globalOpacity = root.optDouble("globalOpacity", fallback.globalOpacity.toDouble()).toFloat().coerceIn(0.15f, 1.0f)
        val snapToGrid = root.optBoolean("snapToGrid", fallback.snapToGrid)
        val gridStep = root.optDouble("gridStep", fallback.gridStep.toDouble()).toFloat().coerceIn(0.01f, 0.1f)
        val controlsObj = root.optJSONObject("controls") ?: return fallback
        val merged = fallback.controls.toMutableMap()
        for (id in TouchControllerModel.ControlId.entries) {
            val c = controlsObj.optJSONObject(id.name) ?: continue
            val def = merged[id] ?: continue
            merged[id] = def.copy(
                normX = c.optDouble("normX", def.normX.toDouble()).toFloat().coerceIn(0.03f, 0.97f),
                normY = c.optDouble("normY", def.normY.toDouble()).toFloat().coerceIn(0.03f, 0.97f),
                radiusNorm = c.optDouble("radiusNorm", def.radiusNorm.toDouble()).toFloat().coerceIn(0.025f, 0.25f),
                scale = c.optDouble("scale", def.scale.toDouble()).toFloat().coerceIn(0.5f, 2.0f),
                opacity = c.optDouble("opacity", def.opacity.toDouble()).toFloat().coerceIn(0.15f, 1.0f),
                visible = c.optBoolean("visible", def.visible)
            )
        }
        return TouchControllerModel.TouchLayout(
            profile = profile,
            globalScale = globalScale,
            globalOpacity = globalOpacity,
            snapToGrid = snapToGrid,
            gridStep = gridStep,
            controls = merged
        )
    }

    private fun isFoldableHardware(): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            packageManager.hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE)
        ) {
            return true
        }
        val dm = getSystemService(DisplayManager::class.java)
        val builtInDisplays = dm?.displays?.count {
            it.displayId == Display.DEFAULT_DISPLAY || it.name.contains("Built-in", ignoreCase = true)
        } ?: 1
        return builtInDisplays > 1
    }

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

    companion object {
        const val EXTRA_PROFILE = "extra_screen_profile"
        private const val STATE_ACTIVE_PROFILE = "state_active_profile"
        private const val STATE_IS_DIRTY = "state_is_dirty"
        private const val STATE_LAYOUT_PREFIX = "state_layout_"
    }
}

/**
 * Self-contained interactive drag-and-drop canvas for editing Eden-style
 * on-screen gamepad layouts using authentic Eden/yuzu vector drawables and
 * corner-anchored base-unit sizing.
 */
class TouchEditorCanvasView(
    context: Context,
    private val palette: ClaysongUiPalette = ClaysongDesignTokens.current,
    private val onLayoutChanged: (TouchControllerModel.TouchLayout) -> Unit
) : View(context) {

    private companion object {
        private const val JOYSTICK_KNOB_RATIO = 0.56f
    }

    private var layout: TouchControllerModel.TouchLayout =
        TouchControllerModel.defaultLayout(TouchControllerModel.ScreenProfile.CANDYBAR)
    private var draggingId: TouchControllerModel.ControlId? = null

    private val drawableCache = mutableMapOf<Int, Drawable?>()
    private val tempRectF = RectF()

    private val gridPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = ClaysongDesignTokens.withAlpha(palette.accent, 0.16f)
        strokeWidth = 1.5f
    }

    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }

    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 3f
    }

    private val selectionRingPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 4.5f
        color = palette.accent
    }

    private val selectionGlowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 9f
        color = ClaysongDesignTokens.withAlpha(palette.accent, 0.28f)
    }

    /** Shown until the first drag, centred in the empty band between the top buttons and the sticks. */
    var hintText: String = ""
    private var showHint = true

    private val hintPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = palette.textPrimary
        textAlign = Paint.Align.CENTER
        textSize = 15f * context.resources.displayMetrics.scaledDensity
    }

    private val hintBgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = ClaysongDesignTokens.withAlpha(palette.bg, 0.78f)
    }

    fun setLayout(newLayout: TouchControllerModel.TouchLayout) {
        layout = newLayout
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat().coerceAtLeast(1f)
        val h = height.toFloat().coerceAtLeast(1f)
        val density = resources.displayMetrics.density

        if (layout.snapToGrid && layout.gridStep > 0f) {
            val step = layout.gridStep.coerceAtLeast(0.02f)
            var gx = step
            while (gx < 1f) {
                canvas.drawLine(gx * w, 0f, gx * w, h, gridPaint)
                gx += step
            }
            var gy = step
            while (gy < 1f) {
                canvas.drawLine(0f, gy * h, w, gy * h, gridPaint)
                gy += step
            }
        }

        if (showHint && hintText.isNotEmpty()) {
            val tw = hintPaint.measureText(hintText)
            val cy = h * 0.3f
            val padX = 18f * density
            val padY = 12f * density
            tempRectF.set(w * 0.5f - tw / 2 - padX, cy - hintPaint.textSize - padY / 2, w * 0.5f + tw / 2 + padX, cy + padY)
            canvas.drawRoundRect(tempRectF, tempRectF.height() / 2, tempRectF.height() / 2, hintBgPaint)
            canvas.drawText(hintText, w * 0.5f, cy - padY / 4, hintPaint)
        }

        for (ctrl in layout.controls.values) {
            if (!ctrl.visible) continue
            val cx = ctrl.normX * w
            val cy = ctrl.normY * h
            val (drawW, drawH) = TouchControllerModel.controlPixelSize(ctrl, w, h, density)
            val isSelected = ctrl.id == draggingId
            val alpha = (ctrl.opacity.coerceIn(0.15f, 1.0f) * 255f).roundToInt().coerceIn(38, 255)

            when (ctrl.id) {
                TouchControllerModel.ControlId.LEFT_STICK,
                TouchControllerModel.ControlId.RIGHT_STICK -> {
                    drawCenteredVector(canvas, R.drawable.overlay_joystick_range, cx, cy, drawW, drawW, alpha)
                    val knobSize = drawW * JOYSTICK_KNOB_RATIO
                    val knobRes = if (isSelected) {
                        R.drawable.overlay_joystick_depressed
                    } else {
                        R.drawable.overlay_joystick
                    }
                    drawCenteredVector(canvas, knobRes, cx, cy, knobSize, knobSize, alpha)
                }

                TouchControllerModel.ControlId.DPAD -> {
                    drawCenteredVector(canvas, R.drawable.overlay_dpad_standard, cx, cy, drawW, drawW, alpha)
                }

                TouchControllerModel.ControlId.FLUTE_TOGGLE -> {
                    drawFluteToggle(canvas, cx, cy, drawW * 0.5f, alpha, isSelected)
                }

                else -> {
                    val resId = drawableResFor(ctrl.id, isSelected)
                    drawCenteredVector(canvas, resId, cx, cy, drawW, drawH, alpha)
                }
            }

            if (isSelected) {
                drawSelectionHighlight(canvas, cx, cy, drawW, drawH)
            }
        }
    }

    private fun drawFluteToggle(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        radius: Float,
        alpha: Int,
        isSelected: Boolean
    ) {
        fillPaint.color = if (isSelected) palette.accent else palette.hillFar
        fillPaint.alpha = if (isSelected) (alpha + 55).coerceAtMost(245) else alpha
        canvas.drawCircle(cx, cy, radius, fillPaint)

        strokePaint.color = if (isSelected) palette.orbCore else palette.textPrimary
        strokePaint.alpha = (alpha + 55).coerceAtMost(255)
        canvas.drawCircle(cx, cy, radius, strokePaint)

        val ringR = radius * 0.48f
        val dotR = (radius * 0.12f).coerceAtLeast(2.5f)
        fillPaint.color = if (isSelected) Color.WHITE else palette.accent
        fillPaint.alpha = (alpha + 70).coerceAtMost(255)
        for (i in 0 until 5) {
            val angle = -PI / 2.0 + i * (2.0 * PI / 5.0)
            val dx = (cos(angle) * ringR).toFloat()
            val dy = (sin(angle) * ringR).toFloat()
            canvas.drawCircle(cx + dx, cy + dy, dotR, fillPaint)
        }
    }

    private fun drawSelectionHighlight(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        drawW: Float,
        drawH: Float
    ) {
        val pad = 5f
        if (drawW > drawH * 1.4f) {
            tempRectF.set(
                cx - drawW * 0.5f - pad,
                cy - drawH * 0.5f - pad,
                cx + drawW * 0.5f + pad,
                cy + drawH * 0.5f + pad
            )
            val corner = (drawH * 0.35f).coerceAtLeast(8f)
            canvas.drawRoundRect(tempRectF, corner, corner, selectionGlowPaint)
            canvas.drawRoundRect(tempRectF, corner, corner, selectionRingPaint)
        } else {
            val radius = maxOf(drawW, drawH) * 0.5f + pad
            canvas.drawCircle(cx, cy, radius, selectionGlowPaint)
            canvas.drawCircle(cx, cy, radius, selectionRingPaint)
        }
    }

    private fun drawCenteredVector(
        canvas: Canvas,
        @DrawableRes resId: Int,
        cx: Float,
        cy: Float,
        widthPx: Float,
        heightPx: Float,
        alpha: Int
    ) {
        val drawable = drawableCache.getOrPut(resId) {
            ContextCompat.getDrawable(context, resId)?.mutate()
        }
        if (drawable == null) {
            fillPaint.color = palette.hillFar
            fillPaint.alpha = alpha
            canvas.drawCircle(cx, cy, minOf(widthPx, heightPx) * 0.5f, fillPaint)
            return
        }
        val halfW = widthPx * 0.5f
        val halfH = heightPx * 0.5f
        drawable.setBounds(
            (cx - halfW).roundToInt(),
            (cy - halfH).roundToInt(),
            (cx + halfW).roundToInt(),
            (cy + halfH).roundToInt()
        )
        drawable.alpha = alpha
        drawable.draw(canvas)
    }

    @DrawableRes
    private fun drawableResFor(id: TouchControllerModel.ControlId, depressed: Boolean): Int = when (id) {
        TouchControllerModel.ControlId.BUTTON_A ->
            if (depressed) R.drawable.overlay_facebutton_a_depressed else R.drawable.overlay_facebutton_a
        TouchControllerModel.ControlId.BUTTON_B ->
            if (depressed) R.drawable.overlay_facebutton_b_depressed else R.drawable.overlay_facebutton_b
        TouchControllerModel.ControlId.BUTTON_X ->
            if (depressed) R.drawable.overlay_facebutton_x_depressed else R.drawable.overlay_facebutton_x
        TouchControllerModel.ControlId.BUTTON_Y ->
            if (depressed) R.drawable.overlay_facebutton_y_depressed else R.drawable.overlay_facebutton_y
        TouchControllerModel.ControlId.BUTTON_PLUS ->
            if (depressed) R.drawable.overlay_facebutton_plus_depressed else R.drawable.overlay_facebutton_plus
        TouchControllerModel.ControlId.BUTTON_MINUS ->
            if (depressed) R.drawable.overlay_facebutton_minus_depressed else R.drawable.overlay_facebutton_minus
        TouchControllerModel.ControlId.BUTTON_L ->
            if (depressed) R.drawable.overlay_l_shoulder_depressed else R.drawable.overlay_l_shoulder
        TouchControllerModel.ControlId.BUTTON_R ->
            if (depressed) R.drawable.overlay_r_shoulder_depressed else R.drawable.overlay_r_shoulder
        TouchControllerModel.ControlId.BUTTON_ZL ->
            if (depressed) R.drawable.overlay_zl_trigger_depressed else R.drawable.overlay_zl_trigger
        TouchControllerModel.ControlId.BUTTON_ZR ->
            if (depressed) R.drawable.overlay_zr_trigger_depressed else R.drawable.overlay_zr_trigger
        TouchControllerModel.ControlId.BUTTON_L3 ->
            if (depressed) R.drawable.overlay_button_l3_depressed else R.drawable.overlay_button_l3
        TouchControllerModel.ControlId.BUTTON_R3 ->
            if (depressed) R.drawable.overlay_button_r3_depressed else R.drawable.overlay_button_r3
        TouchControllerModel.ControlId.PANEL_MENU ->
            if (depressed) R.drawable.overlay_facebutton_home_depressed else R.drawable.overlay_facebutton_home
        else -> R.drawable.overlay_facebutton_home
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val w = width.toFloat().coerceAtLeast(1f)
        val h = height.toFloat().coerceAtLeast(1f)
        val density = resources.displayMetrics.density
        val nx = (event.x / w).coerceIn(0.03f, 0.97f)
        val ny = (event.y / h).coerceIn(0.03f, 0.97f)

        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                draggingId = hitTest(event.x, event.y, w, h, density)
                if (draggingId != null) showHint = false
                invalidate()
                return draggingId != null
            }
            MotionEvent.ACTION_MOVE -> {
                val id = draggingId ?: return false
                val existing = layout.controls[id] ?: return false
                val snappedX = snap(nx)
                val snappedY = snap(ny)
                val updated = layout.copy(
                    controls = layout.controls + (id to existing.copy(normX = snappedX, normY = snappedY))
                )
                layout = updated
                onLayoutChanged(updated)
                invalidate()
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (draggingId != null) {
                    draggingId = null
                    invalidate()
                    return true
                }
            }
        }
        return super.onTouchEvent(event)
    }

    private fun hitTest(
        px: Float,
        py: Float,
        w: Float,
        h: Float,
        density: Float
    ): TouchControllerModel.ControlId? {
        var best: TouchControllerModel.ControlId? = null
        var bestDist = Float.MAX_VALUE
        for (ctrl in layout.controls.values) {
            if (!ctrl.visible) continue
            val cx = ctrl.normX * w
            val cy = ctrl.normY * h
            val (drawW, drawH) = TouchControllerModel.controlPixelSize(ctrl, w, h, density)
            val halfW = (drawW * 0.58f).coerceAtLeast(32f)
            val halfH = (drawH * 0.58f).coerceAtLeast(28f)
            val dx = px - cx
            val dy = py - cy
            val isWidePill = drawW > drawH * 1.4f
            val inside = if (isWidePill) {
                abs(dx) <= halfW && abs(dy) <= halfH
            } else {
                hypot(dx.toDouble(), dy.toDouble()).toFloat() <= halfW
            }
            if (inside) {
                val dist = hypot(dx.toDouble(), dy.toDouble()).toFloat()
                if (dist < bestDist) {
                    bestDist = dist
                    best = ctrl.id
                }
            }
        }
        return best
    }

    private fun snap(value: Float): Float {
        if (!layout.snapToGrid || layout.gridStep <= 0f) return value
        val steps = round(value / layout.gridStep)
        return (steps * layout.gridStep).coerceIn(0.03f, 0.97f)
    }
}
