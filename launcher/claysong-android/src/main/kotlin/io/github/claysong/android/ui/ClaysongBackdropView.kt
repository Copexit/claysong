// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Shader
import android.util.AttributeSet
import android.view.View
import io.github.claysong.android.R
import kotlin.math.max

/**
 * Full-bleed atmospheric backdrop for the Claysong Android launcher.
 *
 * Renders the illustrated Claysong twilight valley artwork with distortion-free
 * center-crop scaling across portrait, landscape, Cover, and Inner screens,
 * layered with a subtle theme tint, deterministic floating golden firefly motes,
 * and an adaptive dark-glass reading scrim for hero vs. card tabs.
 * Performs zero allocations in [onDraw].
 */
class ClaysongBackdropView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0
) : View(context, attrs, defStyleAttr) {

    private var palette: ClaysongUiPalette = ClaysongDesignTokens.current
    private var heroMode: Boolean = true

    private val backdropBitmap: Bitmap? = runCatching {
        BitmapFactory.decodeResource(resources, R.drawable.claysong_backdrop)
    }.getOrNull()

    private val drawMatrix = Matrix()
    private val bitmapPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val fallbackSkyPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val themeWashPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val moteGlowPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val moteCorePaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val heroVerticalScrimPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val heroSideScrimPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val cardScrimPaint = Paint(Paint.ANTI_ALIAS_FLAG)

    // Deterministic seeded motes: (normX, normY, radiusDp, alphaFraction)
    private val moteCount = 24
    private val moteX = FloatArray(moteCount)
    private val moteY = FloatArray(moteCount)
    private val moteRadiusDp = FloatArray(moteCount)
    private val moteAlpha = FloatArray(moteCount)

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        initDeterministicMotes()
    }

    fun setPalette(newPalette: ClaysongUiPalette) {
        if (palette == newPalette) return
        palette = newPalette
        if (width > 0 && height > 0) {
            rebuildGeometryAndShaders(width, height)
        }
        invalidate()
    }

    fun setHeroMode(hero: Boolean) {
        if (heroMode == hero) return
        heroMode = hero
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (w > 0 && h > 0) {
            rebuildGeometryAndShaders(w, h)
        }
    }

    private fun initDeterministicMotes() {
        var seed = 0x5EED1234L
        fun nextUnit(): Float {
            seed = (seed * 6364136223846793005L + 1442695040888963407L)
            val bits = ((seed ushr 33) and 0x7FFFFFFFL).toFloat()
            return bits / 0x7FFFFFFFL.toFloat()
        }
        for (i in 0 until moteCount) {
            moteX[i] = 0.05f + nextUnit() * 0.90f
            moteY[i] = 0.08f + nextUnit() * 0.68f
            moteRadiusDp[i] = 1.1f + nextUnit() * 2.0f
            moteAlpha[i] = 0.16f + nextUnit() * 0.34f
        }
    }

    private fun rebuildGeometryAndShaders(w: Int, h: Int) {
        val wf = w.toFloat()
        val hf = h.toFloat()

        // 1. Center-crop matrix for the valley artwork (slightly upper-biased to showcase moon & arches)
        val bmp = backdropBitmap
        if (bmp != null && bmp.width > 0 && bmp.height > 0) {
            val bw = bmp.width.toFloat()
            val bh = bmp.height.toFloat()
            val scale = max(wf / bw, hf / bh)
            val dx = (wf - bw * scale) * 0.5f
            val dy = (hf - bh * scale) * 0.42f
            drawMatrix.reset()
            drawMatrix.setScale(scale, scale)
            drawMatrix.postTranslate(dx, dy)
        }

        // 2. Fallback sky gradient (used only if bitmap could not be decoded)
        fallbackSkyPaint.shader = LinearGradient(
            0f, 0f, 0f, hf,
            intArrayOf(palette.skyTop, palette.skyMid, palette.skyHorizon, palette.bg),
            floatArrayOf(0f, 0.38f, 0.68f, 1f),
            Shader.TileMode.CLAMP
        )

        // 3. Subtle theme tint wash for non-Terracotta themes
        val washAlpha = if (palette.name == ClaysongDesignTokens.TERRACOTTA.name) 0.0f else 0.22f
        themeWashPaint.color = ClaysongDesignTokens.withAlpha(palette.skyMid, washAlpha)

        // 4. Adaptive dark-glass scrims
        // Home hero: lighter in the upper-middle so moon, mossy arches, and golden valley shine through
        heroVerticalScrimPaint.shader = LinearGradient(
            0f, 0f, 0f, hf,
            intArrayOf(
                ClaysongDesignTokens.withAlpha(palette.bg, 0.20f),
                ClaysongDesignTokens.withAlpha(palette.bg, 0.06f),
                ClaysongDesignTokens.withAlpha(palette.bg, 0.58f),
                ClaysongDesignTokens.withAlpha(palette.bg, 0.92f)
            ),
            floatArrayOf(0f, 0.28f, 0.58f, 0.94f),
            Shader.TileMode.CLAMP
        )

        heroSideScrimPaint.shader = LinearGradient(
            0f, 0f, wf * 0.72f, 0f,
            intArrayOf(
                ClaysongDesignTokens.withAlpha(palette.bg, 0.40f),
                ClaysongDesignTokens.withAlpha(palette.bg, 0.12f),
                0x00000000
            ),
            floatArrayOf(0f, 0.50f, 1f),
            Shader.TileMode.CLAMP
        )

        // Card tabs (Settings, Setup, Updates): richer espresso scrim for crisp glass card legibility
        cardScrimPaint.shader = LinearGradient(
            0f, 0f, 0f, hf,
            intArrayOf(
                ClaysongDesignTokens.withAlpha(palette.bg, 0.58f),
                ClaysongDesignTokens.withAlpha(palette.bg, 0.68f),
                ClaysongDesignTokens.withAlpha(palette.bg, 0.80f)
            ),
            floatArrayOf(0f, 0.45f, 1f),
            Shader.TileMode.CLAMP
        )
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return
        val density = resources.displayMetrics.density

        // Valley artwork (or fallback gradient)
        val bmp = backdropBitmap
        if (bmp != null && !bmp.isRecycled) {
            canvas.drawBitmap(bmp, drawMatrix, bitmapPaint)
        } else {
            canvas.drawRect(0f, 0f, w, h, fallbackSkyPaint)
        }

        // Subtle theme tint wash when Sunrise / Meadow / Dusk is active
        if (themeWashPaint.alpha > 0) {
            canvas.drawRect(0f, 0f, w, h, themeWashPaint)
        }

        // Subtle floating golden firefly motes
        for (i in 0 until moteCount) {
            val mx = moteX[i] * w
            val my = moteY[i] * h
            val r = moteRadiusDp[i] * density
            val a = moteAlpha[i]
            moteGlowPaint.color = ClaysongDesignTokens.withAlpha(palette.accentSoft, a * 0.42f)
            canvas.drawCircle(mx, my, r * 2.6f, moteGlowPaint)
            moteCorePaint.color = ClaysongDesignTokens.withAlpha(palette.orbCore, a)
            canvas.drawCircle(mx, my, r, moteCorePaint)
        }

        // Adaptive dark-glass reading scrim
        if (heroMode) {
            canvas.drawRect(0f, 0f, w, h, heroVerticalScrimPaint)
            canvas.drawRect(0f, 0f, w, h, heroSideScrimPaint)
        } else {
            canvas.drawRect(0f, 0f, w, h, cardScrimPaint)
        }
    }
}
