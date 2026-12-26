// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.animation.ValueAnimator
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.text.InputType
import android.text.SpannableString
import android.text.Spanned
import android.text.style.RelativeSizeSpan
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.animation.OvershootInterpolator
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.core.view.ViewCompat
import androidx.core.widget.NestedScrollView
import com.google.android.material.bottomsheet.BottomSheetBehavior
import com.google.android.material.bottomsheet.BottomSheetDialog
import com.google.android.material.button.MaterialButton
import com.google.android.material.chip.Chip
import com.google.android.material.chip.ChipDrawable
import com.google.android.material.chip.ChipGroup
import com.google.android.material.color.MaterialColors
import com.google.android.material.textfield.TextInputEditText
import com.google.android.material.textfield.TextInputLayout
import io.github.claysong.android.BuildConfig
import io.github.claysong.android.R
import io.github.claysong.android.settings.ClaysongSettingsStore
import java.lang.ref.WeakReference
import java.math.BigDecimal
import java.net.URLEncoder
import java.text.NumberFormat
import java.util.Currency
import java.util.Locale

/**
 * The "buy the dev a coffee" sheet (release/donation.json at build time): one bottom sheet in the launcher, never in the
 * game. Amount chips on top, payment methods below; a tap on a method opens the payment with that amount (two taps).
 * Shown when the player returns from a play session of 10+ minutes once the 5th, 10th, 15th... launcher open is due
 * (carried to the next such return), at most once a day; anytime from About > Support the project. No network call and
 * no tracking: pages open in the system browser or a wallet app; the last amount and method stay on the phone.
 */
object DonationPrompt {
    const val EVERY_N_OPENS = 5
    const val MIN_SESSION_MS = 10 * 60_000L
    const val DAY_MS = 24 * 3_600_000L
    private const val THANKS_MS = 1_800L
    private const val MAX_AMOUNT = 100_000

    /**
     * Trocador AnonPay "ticker_from"/"network_from" per coin (the coin preselected for the donor). From the AnonPay docs
     * and URL generator; USDT on Solana has no documented network spelling, so the donor picks it on the page.
     */
    enum class Method(val label: Int, val sub: Int, val icon: Int, val tickerFrom: String?, val networkFrom: String?) {
        LIGHTNING(R.string.donate_lightning, R.string.donate_lightning_sub, R.drawable.ic_cs_bolt, null, null),
        BITCOIN(R.string.donate_bitcoin, R.string.donate_bitcoin_sub, R.drawable.ic_cs_coin, null, null),
        USDT_TRC20(R.string.donate_net_trc20, 0, R.drawable.ic_cs_dollar, "usdt", "TRC20"),
        USDT_ERC20(R.string.donate_net_erc20, 0, R.drawable.ic_cs_dollar, "usdt", "ERC20"),
        USDT_SOLANA(R.string.donate_net_solana, 0, R.drawable.ic_cs_dollar, null, null),
        ETH(R.string.donate_eth, R.string.donate_eth_sub, R.drawable.ic_cs_diamond, "eth", "Mainnet"),
        SOL(R.string.donate_sol, R.string.donate_sol_sub, R.drawable.ic_cs_sun, "sol", "Mainnet"),
        XMR(R.string.donate_xmr, R.string.donate_xmr_sub, R.drawable.ic_cs_shield, "xmr", "Mainnet"),
        OTHER(R.string.donate_other, R.string.donate_other_sub, R.drawable.ic_cs_swap, null, null);

        val viaAnonpay: Boolean get() = this != LIGHTNING && this != BITCOIN
        val isUsdt: Boolean get() = name.startsWith("USDT_")
    }

    /** Tests may set these; empty url and anonpay address: no sheet and no About row. */
    internal var url: String = BuildConfig.DONATION_URL
    internal var lightningAddress: String = BuildConfig.DONATION_LIGHTNING_ADDRESS
    /** The XMR receive address of the AnonPay page (empty: no coin rows); never invented, filled in donation.json. */
    internal var anonpayAddress: String = BuildConfig.DONATION_ANONPAY_ADDRESS
    internal var anonpayName: String = BuildConfig.DONATION_ANONPAY_NAME
    internal var amounts: Map<String, List<Int>> = mapOf(
        "USD" to BuildConfig.DONATION_AMOUNTS_USD.split(",").map { it.toInt() },
        "EUR" to BuildConfig.DONATION_AMOUNTS_EUR.split(",").map { it.toInt() })
    internal var defaultIndex: Int = BuildConfig.DONATION_DEFAULT_INDEX

    /** A payment page was opened: the next launcher resume says thank you, once. */
    internal var awaitingReturn = false
    private var openSheet: WeakReference<BottomSheetDialog>? = null
    private var openSheetHost: WeakReference<Context>? = null

    val hasPage: Boolean get() = url.isNotBlank() || anonpayAddress.isNotBlank()

    fun visibleMethods(): List<Method> = Method.values().filter {
        when {
            it == Method.LIGHTNING -> lightningAddress.isNotBlank()
            it == Method.BITCOIN -> url.isNotBlank()
            else -> anonpayAddress.isNotBlank()
        }
    }

    // Eurozone (2026, with Bulgaria) and the countries that use the euro without being in the EU.
    private val EURO_COUNTRIES = setOf("AT", "BE", "BG", "HR", "CY", "EE", "FI", "FR", "DE", "GR", "IE", "IT", "LV", "LT",
        "LU", "MT", "NL", "PT", "SK", "SI", "ES", "AD", "MC", "SM", "VA", "ME", "XK")

    fun currencyFor(locale: Locale): String = if (locale.country.uppercase(Locale.ROOT) in EURO_COUNTRIES) "EUR" else "USD"

    fun formatAmount(amount: BigDecimal, currency: String, locale: Locale): String =
        NumberFormat.getCurrencyInstance(locale).apply {
            this.currency = Currency.getInstance(currency)
            val digits = if (amount.stripTrailingZeros().scale() <= 0) 0 else 2
            minimumFractionDigits = digits
            maximumFractionDigits = digits
        }.format(amount)

    /** The "Other" field's text as an amount; null when empty, not a number, zero or over the cap. */
    fun parseAmount(text: String): BigDecimal? =
        text.trim().replace(',', '.').toBigDecimalOrNull()?.takeIf { it.signum() > 0 && it <= BigDecimal(MAX_AMOUNT) }

    /** The Trocador AnonPay donation page for [method], the amount denominated in [currency] (USD or EUR). */
    fun anonpayUrl(method: Method, amount: BigDecimal, currency: String): String {
        fun enc(v: String) = URLEncoder.encode(v, "UTF-8").replace("+", "%20")
        val query = listOf("ticker_to" to "xmr", "network_to" to "Mainnet", "address" to anonpayAddress,
            "donation" to "True", "amount" to amount.stripTrailingZeros().toPlainString(), "fiat_equiv" to currency,
            "name" to anonpayName, "description" to "Support $anonpayName", "simple_mode" to "True", "editable" to "True") +
            listOfNotNull(method.tickerFrom?.let { "ticker_from" to it }, method.networkFrom?.let { "network_from" to it })
        return "https://trocador.app/anonpay/?" + query.joinToString("&") { (k, v) -> "$k=${enc(v)}" }
    }

    // --- When ---

    /**
     * Due on a return to the launcher: a 5th, 10th, 15th... open reached since the last trigger (a missed one carries
     * over), a play session of 10+ minutes, not shown in the last 24 h, never after "Don't show again" or while the game
     * runs, never without a page.
     */
    fun isDueOnReturn(opens: Int, shownAtOpens: Int, lastShownMs: Long, nowMs: Long, sessionMs: Long,
                      neverAgain: Boolean, gameRunning: Boolean): Boolean =
        hasPage && !neverAgain && !gameRunning && sessionMs >= MIN_SESSION_MS &&
            opens / EVERY_N_OPENS > shownAtOpens / EVERY_N_OPENS && nowMs - lastShownMs !in 0 until DAY_MS

    /** Counts a launcher open (a new activity, not a rotation); a cold start never shows the sheet. */
    fun countOpen(settings: ClaysongSettingsStore) {
        settings.launcherOpens = settings.launcherOpens + 1
    }

    /** The game was launched from the launcher: the play session starts (wall clock, the game runs in another process). */
    fun onGameLaunched(settings: ClaysongSettingsStore, nowMs: Long = System.currentTimeMillis()) {
        settings.donationSessionStartMs = nowMs
    }

    /** Launcher onResume: the thank-you after a payment page, else the sheet when a play session ended and it is due. */
    fun onLauncherResume(context: Context, settings: ClaysongSettingsStore, gameRunning: Boolean,
                         nowMs: Long = System.currentTimeMillis()): Boolean {
        if (awaitingReturn) {
            awaitingReturn = false
            showThanks(context)
            return false
        }
        val start = settings.donationSessionStartMs
        if (start <= 0L || gameRunning) return false
        settings.donationSessionStartMs = 0L
        if (!isDueOnReturn(settings.launcherOpens, settings.donationShownAtOpens, settings.donationLastShownMs, nowMs,
                nowMs - start, settings.donationPromptOff, gameRunning = false)) return false
        settings.donationLastShownMs = nowMs
        settings.donationShownAtOpens = settings.launcherOpens
        show(context, settings, fromTrigger = true)
        return true
    }

    // --- Paying ---

    private fun openPage(context: Context, page: String): Boolean =
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(page)))
            true
        } catch (e: ActivityNotFoundException) {
            false
        } catch (e: SecurityException) {
            false
        }

    /** Opens the payment; Lightning tries an installed wallet first, then the tip page. False when nothing opened. */
    fun pay(context: Context, method: Method, amount: BigDecimal, currency: String): Boolean = when (method) {
        Method.LIGHTNING -> openPage(context, "lightning:$lightningAddress") || (url.isNotBlank() && openPage(context, url))
        Method.BITCOIN -> openPage(context, url)
        else -> openPage(context, anonpayUrl(method, amount, currency))
    }

    // --- The sheet ---

    fun show(context: Context, settings: ClaysongSettingsStore, fromTrigger: Boolean = false): BottomSheetDialog {
        val dialog = BottomSheetDialog(context)
        val dp = { v: Int -> LauncherUiHelpers.dp(context, v) }
        val pad = dp(20)
        val locale = context.resources.configuration.locales[0]
        val currency = currencyFor(locale)
        val choices = amounts.getValue(currency)
        val onSurface = MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0)
        val onSurfaceVariant = MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, onSurface)
        val primary = MaterialColors.getColor(context, com.google.android.material.R.attr.colorPrimary, onSurface)
        val onPrimary = MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnPrimary, 0)

        fun text(s: CharSequence, size: Float, color: Int = onSurface, bold: Boolean = false) = TextView(context).apply {
            text = s
            textSize = size
            setTextColor(color)
            if (bold) typeface = Typeface.DEFAULT_BOLD
            setPadding(0, dp(4), 0, dp(4))
        }
        fun heading(res: Int) = text(context.getString(res), 14f, onSurfaceVariant, bold = true).apply {
            setPadding(0, dp(14), 0, dp(6))
            ViewCompat.setAccessibilityHeading(this, true)
        }
        fun wide(v: View, top: Int = 0) = v.apply {
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
                .apply { topMargin = top }
        }

        // Amount: the remembered pick, else the configured default.
        var amountIndex = settings.donationAmountIndex.takeIf { it in -1..2 } ?: defaultIndex
        val otherField = TextInputEditText(context).apply {
            inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL
            setText(settings.donationOtherAmount)
        }
        val otherLayout = TextInputLayout(context).apply {
            hint = context.getString(R.string.donate_amount_other_hint, Currency.getInstance(currency).getSymbol(locale))
            addView(otherField)
            visibility = if (amountIndex == -1) View.VISIBLE else View.GONE
        }
        fun chosenAmount(): BigDecimal? =
            if (amountIndex >= 0) BigDecimal(choices[amountIndex]) else parseAmount(otherField.text?.toString().orEmpty())
        val chips = ChipGroup(context).apply {
            isSingleSelection = true
            isSelectionRequired = true
            chipSpacingHorizontal = dp(8)
        }
        (choices.mapIndexed { i, v -> i to formatAmount(BigDecimal(v), currency, locale) } +
            (-1 to context.getString(R.string.donate_amount_other))).forEach { (i, label) ->
            chips.addView(Chip(context).apply {
                setChipDrawable(ChipDrawable.createFromAttributes(context, null, 0,
                    com.google.android.material.R.style.Widget_Material3_Chip_Filter))
                id = View.generateViewId()
                text = label
                textSize = 18f
                chipMinHeight = dp(48).toFloat()
                isCheckable = true
                isChecked = i == amountIndex
                setOnCheckedChangeListener { _, checked ->
                    if (!checked) return@setOnCheckedChangeListener
                    amountIndex = i
                    otherLayout.visibility = if (i == -1) View.VISIBLE else View.GONE
                    otherLayout.error = null
                    if (i == -1) otherField.requestFocus()
                }
            })
        }

        // Methods: the remembered one (else the first, Lightning) is the one filled button.
        val methods = visibleMethods()
        val remembered = methods.firstOrNull { it.name == settings.donationMethod } ?: methods.firstOrNull()
        fun payWith(method: Method) {
            val amount = chosenAmount()
            if (amount == null) {
                otherLayout.error = context.getString(R.string.donate_amount_invalid)
                otherField.requestFocus()
                return
            }
            settings.donationAmountIndex = amountIndex
            if (amountIndex == -1) settings.donationOtherAmount = otherField.text?.toString().orEmpty().trim()
            settings.donationMethod = method.name
            if (pay(context, method, amount, currency)) awaitingReturn = true   // (the sheet stays: the thank-you replaces it)
        }
        fun payLabel(label: String): String =
            context.getString(R.string.donate_pay_cd, chosenAmount()?.let { formatAmount(it, currency, locale) }.orEmpty(), label)
        fun methodButton(label: String, sub: String?, icon: Int, filled: Boolean, onClick: () -> Unit): MaterialButton {
            val attr = if (filled) com.google.android.material.R.attr.materialButtonStyle
            else com.google.android.material.R.attr.materialButtonOutlinedStyle
            return MaterialButton(context, null, attr).apply {
                text = if (sub.isNullOrEmpty()) label else SpannableString("$label\n$sub").apply {
                    setSpan(RelativeSizeSpan(0.8f), label.length + 1, length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                }
                setIconResource(icon)
                iconGravity = MaterialButton.ICON_GRAVITY_START
                gravity = Gravity.START or Gravity.CENTER_VERTICAL
                isAllCaps = false
                minHeight = dp(64)
                setOnClickListener { onClick() }
                // (TalkBack reads the amount too: "Pay $10 with Lightning")
                accessibilityDelegate = object : View.AccessibilityDelegate() {
                    override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
                        super.onInitializeAccessibilityNodeInfo(host, info)
                        info.contentDescription = payLabel(label.replace('\n', ' ')) + (sub?.let { ". $it" } ?: "")
                    }
                }
            }
        }
        fun iconButton(icon: Int, description: String, onClick: () -> Unit) =
            MaterialButton(context, null, com.google.android.material.R.attr.materialIconButtonStyle).apply {
                setIconResource(icon)
                contentDescription = description
                minWidth = dp(48)
                minHeight = dp(48)
                setOnClickListener { onClick() }
            }

        val methodList = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
        var collapseUsdt: (() -> Unit)? = null
        val backCallback = object : OnBackPressedCallback(false) {
            override fun handleOnBackPressed() { collapseUsdt?.invoke() }
        }
        for (m in methods.filterNot { it.isUsdt && it != Method.USDT_TRC20 }) {
            val row: View = when {
                m == Method.LIGHTNING -> LinearLayout(context).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    addView(methodButton(context.getString(m.label), context.getString(m.sub), m.icon, remembered == m) { payWith(m) },
                        LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
                    addView(iconButton(R.drawable.ic_cs_copy, context.getString(R.string.donate_copy)) {
                        context.getSystemService(ClipboardManager::class.java)
                            ?.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.donate_lightning), lightningAddress))
                        Toast.makeText(context, R.string.donate_copied, Toast.LENGTH_SHORT).show()
                    })
                }
                m.isUsdt -> FrameLayout(context).apply {
                    // (the networks replace the USDT button in place, same height: nothing below moves)
                    val usdt = methodButton(context.getString(R.string.donate_usdt), context.getString(R.string.donate_usdt_sub),
                        m.icon, remembered?.isUsdt == true) {}
                    val networks = LinearLayout(context).apply {
                        orientation = LinearLayout.HORIZONTAL
                        gravity = Gravity.CENTER_VERTICAL
                        visibility = View.GONE
                        for (n in methods.filter { it.isUsdt }) {
                            addView(methodButton(context.getString(n.label), null, 0, remembered == n) { payWith(n) }.apply {
                                icon = null
                                gravity = Gravity.CENTER
                                textSize = 12f
                                accessibilityDelegate = object : View.AccessibilityDelegate() {
                                    override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
                                        super.onInitializeAccessibilityNodeInfo(host, info)
                                        info.contentDescription = payLabel("USDT " + context.getString(n.label).replace('\n', ' '))
                                    }
                                }
                            }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
                        }
                        addView(iconButton(R.drawable.ic_cs_close, context.getString(R.string.donate_networks_back_cd)) {
                            collapseUsdt?.invoke()
                        })
                    }
                    addView(usdt)
                    addView(networks)
                    collapseUsdt = {
                        networks.visibility = View.GONE
                        usdt.visibility = View.VISIBLE
                        backCallback.isEnabled = false
                        usdt.requestFocus()
                    }
                    usdt.setOnClickListener {
                        usdt.visibility = View.INVISIBLE   // (keeps the row height)
                        networks.visibility = View.VISIBLE
                        backCallback.isEnabled = true
                        networks.getChildAt(0)?.requestFocus()
                    }
                }
                else -> methodButton(context.getString(m.label), context.getString(m.sub), m.icon, remembered == m) { payWith(m) }
            }
            methodList.addView(wide(row, dp(6)))
        }

        val avatar = TextView(context).apply {
            text = context.getString(R.string.donate_dev_name).take(1)
            textSize = 20f
            typeface = Typeface.DEFAULT_BOLD
            gravity = Gravity.CENTER
            setTextColor(onPrimary)
            background = GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(primary) }
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        val devRow = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            contentDescription = context.getString(R.string.donate_avatar_cd)
            addView(avatar, LinearLayout.LayoutParams(dp(44), dp(44)).apply { marginEnd = dp(12) })
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(text(context.getString(R.string.donate_dev_name), 14f, bold = true).apply {
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                })
                addView(text(context.getString(R.string.donate_personal), 14f))
            }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        }

        val footer = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(MaterialButton(context, null, com.google.android.material.R.attr.borderlessButtonStyle).apply {
                setText(R.string.donate_maybe_later)
                isAllCaps = false
                minHeight = dp(48)
                setOnClickListener { dialog.dismiss() }
            })
            addView(View(context), LinearLayout.LayoutParams(0, 1, 1f))
            if (fromTrigger) addView(text(context.getString(R.string.donate_never), 12f, onSurfaceVariant).apply {
                paintFlags = paintFlags or Paint.UNDERLINE_TEXT_FLAG
                minHeight = dp(48)
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(12), 0, dp(4), 0)
                isClickable = true
                isFocusable = true
                setOnClickListener {
                    settings.donationPromptOff = true
                    dialog.dismiss()
                }
            })
        }

        val body = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, dp(8), pad, pad)
            addView(wide(text(context.getString(R.string.donate_title), 22f, bold = true).apply {
                ViewCompat.setAccessibilityHeading(this, true)
            }))
            addView(wide(devRow, dp(8)))
            addView(wide(text(context.getString(R.string.donate_funds), 13f, onSurfaceVariant)))
            addView(heading(R.string.donate_amount_heading))
            addView(wide(chips))
            addView(wide(otherLayout, dp(4)))
            if (methods.isNotEmpty()) addView(heading(R.string.donate_method_heading))
            addView(wide(methodList))
            addView(wide(footer, dp(8)))
        }
        dialog.setContentView(NestedScrollView(context).apply { addView(body) })
        dialog.onBackPressedDispatcher.addCallback(backCallback)
        // (landscape, cover screen: the whole sheet, scrollable; swipe down dismisses)
        dialog.behavior.skipCollapsed = true
        dialog.behavior.state = BottomSheetBehavior.STATE_EXPANDED
        dialog.show()
        openSheet = WeakReference(dialog)
        openSheetHost = WeakReference(context)
        return dialog
    }

    /** "Thanks for supporting Claysong!" in the open sheet (or a new one), a small pop unless animations are off, then closed. */
    fun showThanks(context: Context): BottomSheetDialog {
        val dialog = openSheet?.get()?.takeIf { it.isShowing && openSheetHost?.get() === context } ?: BottomSheetDialog(context)
        val dp = { v: Int -> LauncherUiHelpers.dp(context, v) }
        val primary = MaterialColors.getColor(context, com.google.android.material.R.attr.colorPrimary, 0)
        val onSurface = MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0)
        val heart = ImageView(context).apply {
            setImageResource(R.drawable.ic_cs_heart)
            imageTintList = ColorStateList.valueOf(primary)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        val line = TextView(context).apply {
            setText(R.string.donate_thanks)
            textSize = 20f
            typeface = Typeface.DEFAULT_BOLD
            gravity = Gravity.CENTER
            setTextColor(onSurface)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        val body = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setPadding(dp(24), dp(32), dp(24), dp(40))
            addView(heart, LinearLayout.LayoutParams(dp(56), dp(56)))
            addView(line, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT)
                .apply { topMargin = dp(12) })
        }
        dialog.setContentView(body)
        dialog.behavior.state = BottomSheetBehavior.STATE_EXPANDED
        dialog.show()
        if (ValueAnimator.areAnimatorsEnabled()) {   // (reduced motion: animator scale 0 turns this off)
            heart.scaleX = 0.4f; heart.scaleY = 0.4f; heart.alpha = 0f
            heart.animate().scaleX(1f).scaleY(1f).alpha(1f).setDuration(450).setInterpolator(OvershootInterpolator()).start()
        }
        body.postDelayed({ if (dialog.isShowing) runCatching { dialog.dismiss() } }, THANKS_MS)
        return dialog
    }
}
