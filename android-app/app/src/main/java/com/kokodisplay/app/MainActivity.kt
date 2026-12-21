package com.kokodisplay.app

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.app.AlertDialog
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.SurfaceTexture
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.net.wifi.WifiManager
import android.graphics.fonts.Font
import android.graphics.fonts.FontFamily
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.WindowManager
import android.view.animation.PathInterpolator
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.NetworkInterface
import kotlin.math.abs

class MainActivity : AppCompatActivity() {

    companion object {
        private const val DEFAULT_DPI = 150
        private const val DEFAULT_PORT = 29500
        private const val DISCOVERY_PORT = 29501
        private const val DEFAULT_FPS = 60

        private const val PREFS_NAME = "kokodisplay_prefs"
        private const val KEY_CONN_MODE = "conn_mode"
        private const val KEY_WIFI_IP = "wifi_ip"
        private const val KEY_TARGET_FPS = "target_fps"

        // Monochrome Liquid Glass palette (warm smoked quartz + frosted alabaster, zero neon)
        private val COL_GLASS_TOP: Int = 0xCC2A2E25.toInt()
        private val COL_GLASS_BOTTOM: Int = 0xDC171913.toInt()
        private val COL_GLASS_RIM: Int = 0x48F5F5F0
        private val COL_GLASS_SPECULAR: Int = 0x24FFFFFF
        private val COL_IOS_BTN_BG: Int = 0x1AFFFFFA
        private val COL_IOS_BTN_RIM: Int = 0x36FFFFFA
        private val COL_ACTIVE_TOP: Int = 0xF0F5F5F0.toInt()
        private val COL_ACTIVE_BOTTOM: Int = 0xE2E5E6DC.toInt()
        private val COL_ACTIVE_RIM: Int = 0xF5FFFFFF.toInt()
        private val COL_FROSTED_TOP: Int = 0x44FFFFFA
        private val COL_FROSTED_BOTTOM: Int = 0x28FFFFFA
        private val COL_FROSTED_RIM: Int = 0x6EFFFFFA
        private val COL_TEXT_PRIMARY: Int = 0xFFF5F5F0.toInt()
        private val COL_TEXT_ON_LIGHT: Int = 0xFF171913.toInt()
        private val COL_TEXT_MUTED: Int = 0xFFA5A99D.toInt()

        private val SPRING_EASE = PathInterpolator(0.22f, 1.0f, 0.36f, 1.0f)
    }

    private lateinit var outfitRegular: Typeface
    private lateinit var outfitMedium: Typeface
    private lateinit var outfitSemiBold: Typeface

    private var touchEnabled = true
    private var targetFps = DEFAULT_FPS
    private var useWifi = false
    private var wifiIp = ""

    // Independent collapse states:
    // - isControlsCollapsed ONLY folds the main settings controls (Touch, FPS, USB, Wi-Fi, Reconnect)
    //   and flips the collapse button strictly to its inverse Expand icon (never shows app icon).
    // - isNavHidden ONLY hides the dedicated Virtual Navigation buttons when toggled by the user.
    private var isControlsCollapsed = false
    private var isNavHidden = false
    private var isVirtualMediaPlaying = true

    private var capsulePosInitialized = false
    private var pendingRightEdgeAnchor: Float? = null

    private var decoder: VideoDecoderSurface? = null
    private var activeSurface: Surface? = null
    private var surfaceWidth = 1340
    private var surfaceHeight = 800

    private val mainHandler = Handler(Looper.getMainLooper())

    private lateinit var rootLayout: FrameLayout
    private lateinit var statusBadge: TextView
    private lateinit var capsuleContainer: DraggableCapsuleContainer
    private lateinit var dockBar: LinearLayout

    // Main settings group (collapsed by the Collapse/Expand button)
    private lateinit var controlsGroup: LinearLayout
    private lateinit var btnTouch: LinearLayout
    private lateinit var iconTouch: ImageView
    private lateinit var txtTouch: TextView
    private lateinit var btnFps: TextView
    private lateinit var btnUsb: LinearLayout
    private lateinit var txtUsb: TextView
    private lateinit var iconUsb: ImageView
    private lateinit var btnWifi: LinearLayout
    private lateinit var txtWifi: TextView
    private lateinit var iconWifi: ImageView
    private lateinit var btnReconnect: FrameLayout
    private lateinit var btnCollapse: FrameLayout
    private lateinit var iconCollapse: ImageView

    // Dedicated Virtual Display Navigation group (Back, Reload, Play/Pause) + its own visibility toggle
    private lateinit var navDivider: View
    private lateinit var navGroup: LinearLayout
    private lateinit var btnNavBack: FrameLayout
    private lateinit var btnNavReload: FrameLayout
    private lateinit var btnNavPlayPause: FrameLayout
    private lateinit var iconNavPlayPause: ImageView
    private lateinit var btnToggleNav: FrameLayout
    private lateinit var iconToggleNav: ImageView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        enableImmersiveFullscreen()
        loadOutfitFonts()

        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        useWifi = prefs.getString(KEY_CONN_MODE, "usb") == "wifi"
        wifiIp = prefs.getString(KEY_WIFI_IP, "") ?: ""
        targetFps = prefs.getInt(KEY_TARGET_FPS, DEFAULT_FPS).let {
            if (it == 30 || it == 45 || it == 60) it else DEFAULT_FPS
        }

        rootLayout = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
        }

        val textureView = TextureView(this)
        rootLayout.addView(
            textureView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )

        textureView.setOnTouchListener { view, event ->
            if (!touchEnabled) return@setOnTouchListener true
            val w = view.width.coerceAtLeast(1).toFloat()
            val h = view.height.coerceAtLeast(1).toFloat()
            val action = when (event.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> 0
                MotionEvent.ACTION_MOVE -> 1
                MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> 2
                else -> 3
            }
            if (action == 1) {
                for (i in 0 until event.pointerCount) {
                    RustBridge.sendTouch(
                        event.getPointerId(i),
                        1,
                        event.getX(i) / w,
                        event.getY(i) / h
                    )
                }
            } else {
                val idx = event.actionIndex
                RustBridge.sendTouch(
                    event.getPointerId(idx),
                    action,
                    event.getX(idx) / w,
                    event.getY(idx) / h
                )
            }
            true
        }

        // Monochrome Liquid Glass status pill toast
        statusBadge = TextView(this).apply {
            text = "Starting..."
            setTextColor(COL_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = outfitMedium
            letterSpacing = 0.02f
            setPadding(dp(15), dp(7), dp(15), dp(7))
            elevation = dp(8).toFloat()
            background = createCrystalGlassDrawable(dp(20).toFloat())
        }
        rootLayout.addView(
            statusBadge,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.CENTER_HORIZONTAL
            ).apply {
                topMargin = dp(14)
            }
        )

        buildCrystalGlassDock(prefs)
        rootLayout.addView(
            capsuleContainer,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.START
            )
        )

        refreshButtonsUi()
        setContentView(rootLayout)

        capsuleContainer.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ ->
            val anchorRight = pendingRightEdgeAnchor
            if (anchorRight != null && capsuleContainer.width > 0) {
                pendingRightEdgeAnchor = null
                capsuleContainer.x = anchorRight - capsuleContainer.width
            }
            clampCapsuleToBounds()
        }

        rootLayout.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ ->
            if (!capsulePosInitialized && rootLayout.width > 0 && rootLayout.height > 0 && capsuleContainer.width > 0) {
                capsulePosInitialized = true
                val margin = dp(16).toFloat()
                capsuleContainer.x = (rootLayout.width - capsuleContainer.width - margin).coerceAtLeast(dp(12).toFloat())
                capsuleContainer.y = (rootLayout.height - capsuleContainer.height - margin).coerceAtLeast(dp(12).toFloat())
            } else {
                clampCapsuleToBounds()
            }
        }

        textureView.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
                surfaceWidth = width.takeIf { it > 0 } ?: 1340
                surfaceHeight = height.takeIf { it > 0 } ?: 800
                activeSurface = Surface(surface)
                reconnectStream()
            }

            override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) {
                if (width > 0 && height > 0) {
                    surfaceWidth = width
                    surfaceHeight = height
                }
            }

            override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
                RustBridge.disconnect()
                decoder?.release()
                decoder = null
                activeSurface?.release()
                activeSurface = null
                return true
            }

            override fun onSurfaceTextureUpdated(surface: SurfaceTexture) {}
        }
    }

    private fun buildCrystalGlassDock(prefs: android.content.SharedPreferences) {
        capsuleContainer = DraggableCapsuleContainer(this).apply {
            elevation = dp(12).toFloat()
            translationZ = dp(12).toFloat()
        }

        dockBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(7), dp(6), dp(7), dp(6))
            background = createCrystalGlassDrawable(dp(26).toFloat())
            clipChildren = false
        }

        // Minimalist drag grip (native VectorDrawable)
        val gripView = createVectorIconView(R.drawable.ic_grip, COL_TEXT_MUTED).apply {
            contentDescription = "Drag control dock"
            setPadding(dp(2), dp(5), dp(2), dp(5))
        }
        dockBar.addView(gripView, LinearLayout.LayoutParams(dp(18), dp(34)))

        // --- SECTION A: Main settings controls (collapsible via Collapse/Expand button) ---
        controlsGroup = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            clipChildren = true
        }

        controlsGroup.addView(createDivider())

        // Touch toggle
        iconTouch = createVectorIconView(R.drawable.ic_touch_on, COL_TEXT_PRIMARY)
        txtTouch = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = outfitMedium
            letterSpacing = 0.015f
            isSingleLine = true
        }
        btnTouch = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(12), 0, dp(12), 0)
            isClickable = true
            isFocusable = true
            addView(iconTouch, LinearLayout.LayoutParams(dp(18), dp(18)).apply { marginEnd = dp(6) })
            addView(txtTouch)
            attachIosPressFeedback(this)
            setOnClickListener {
                touchEnabled = !touchEnabled
                refreshButtonsUi()
                showTransientStatus(if (touchEnabled) "Touch enabled" else "Touch locked")
            }
        }
        controlsGroup.addView(
            btnTouch,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(36)).apply { marginStart = dp(4) }
        )

        // FPS selector (defaults to 60 FPS)
        btnFps = TextView(this).apply {
            gravity = Gravity.CENTER
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = outfitSemiBold
            letterSpacing = 0.02f
            setPadding(dp(11), 0, dp(11), 0)
            isSingleLine = true
            isClickable = true
            isFocusable = true
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            attachIosPressFeedback(this)
            setOnClickListener {
                targetFps = when (targetFps) {
                    60 -> 30
                    30 -> 45
                    else -> 60
                }
                prefs.edit().putInt(KEY_TARGET_FPS, targetFps).apply()
                RustBridge.sendTargetFps(targetFps)
                refreshButtonsUi()
                showTransientStatus("$targetFps FPS")
            }
        }
        controlsGroup.addView(
            btnFps,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(36)).apply { marginStart = dp(4) }
        )

        // USB transport button
        iconUsb = createVectorIconView(R.drawable.ic_usb, COL_TEXT_ON_LIGHT)
        txtUsb = TextView(this).apply {
            text = "USB"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = outfitMedium
            letterSpacing = 0.015f
            isSingleLine = true
        }
        btnUsb = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(11), 0, dp(11), 0)
            isClickable = true
            isFocusable = true
            addView(iconUsb, LinearLayout.LayoutParams(dp(18), dp(18)).apply { marginEnd = dp(5) })
            addView(txtUsb)
            attachIosPressFeedback(this)
            setOnClickListener {
                useWifi = false
                saveConnectionPrefs()
                refreshButtonsUi()
                reconnectStream()
            }
        }
        controlsGroup.addView(
            btnUsb,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(36)).apply { marginStart = dp(4) }
        )

        // Wi-Fi transport button (crisp 20dp native VectorDrawable, zero pixelation)
        iconWifi = createVectorIconView(R.drawable.ic_wifi, COL_TEXT_MUTED)
        txtWifi = TextView(this).apply {
            text = "Wi-Fi"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = outfitMedium
            letterSpacing = 0.015f
            isSingleLine = true
        }
        btnWifi = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(11), 0, dp(11), 0)
            isClickable = true
            isFocusable = true
            addView(iconWifi, LinearLayout.LayoutParams(dp(20), dp(20)).apply { marginEnd = dp(5) })
            addView(txtWifi)
            attachIosPressFeedback(this)
            setOnClickListener {
                if (!useWifi && wifiIp.isNotBlank()) {
                    useWifi = true
                    saveConnectionPrefs()
                    refreshButtonsUi()
                    reconnectStream()
                } else {
                    openWifiDialog()
                }
            }
        }
        controlsGroup.addView(
            btnWifi,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(36)).apply { marginStart = dp(4) }
        )

        // Reconnect stream icon button (crisp 20dp filled VectorDrawable, zero pixelation)
        btnReconnect = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Reconnect display stream"
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            val icon = createVectorIconView(R.drawable.ic_reconnect, COL_TEXT_PRIMARY)
            addView(icon, FrameLayout.LayoutParams(dp(20), dp(20), Gravity.CENTER))
            attachIosPressFeedback(this)
            setOnClickListener {
                icon.animate().rotationBy(360f).setDuration(420).setInterpolator(SPRING_EASE).start()
                reconnectStream()
            }
        }
        controlsGroup.addView(
            btnReconnect,
            LinearLayout.LayoutParams(dp(36), dp(36)).apply { marginStart = dp(4) }
        )

        dockBar.addView(
            controlsGroup,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        )

        // Collapse / Expand button:
        // Strictly toggles controlsGroup only, switches ONLY to its inverse icon,
        // NEVER shows the app icon, and NEVER hides the virtual navigation buttons.
        iconCollapse = createVectorIconView(R.drawable.ic_collapse, COL_TEXT_PRIMARY)
        btnCollapse = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Collapse controls"
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            addView(iconCollapse, FrameLayout.LayoutParams(dp(18), dp(18), Gravity.CENTER))
            attachIosPressFeedback(this)
            setOnClickListener {
                toggleControlsCollapsed()
            }
        }
        dockBar.addView(
            btnCollapse,
            LinearLayout.LayoutParams(dp(36), dp(36)).apply { marginStart = dp(5) }
        )

        // --- SECTION B: Dedicated Virtual Display Navigation (Back, Reload, Play/Pause) ---
        navDivider = createDivider()
        dockBar.addView(navDivider)

        navGroup = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            clipChildren = true
        }

        btnNavBack = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Virtual display back"
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            addView(
                createVectorIconView(R.drawable.ic_nav_back, COL_TEXT_PRIMARY),
                FrameLayout.LayoutParams(dp(19), dp(19), Gravity.CENTER)
            )
            attachIosPressFeedback(this)
            setOnClickListener {
                RustBridge.sendVirtualNav(RustBridge.NAV_BACK)
                showTransientStatus("Virtual Display · Back")
            }
        }
        navGroup.addView(
            btnNavBack,
            LinearLayout.LayoutParams(dp(36), dp(36)).apply { marginStart = dp(2) }
        )

        btnNavReload = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Virtual display reload"
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            val reloadIcon = createVectorIconView(R.drawable.ic_nav_reload, COL_TEXT_PRIMARY)
            addView(reloadIcon, FrameLayout.LayoutParams(dp(19), dp(19), Gravity.CENTER))
            attachIosPressFeedback(this)
            setOnClickListener {
                reloadIcon.animate().rotationBy(360f).setDuration(360).setInterpolator(SPRING_EASE).start()
                RustBridge.sendVirtualNav(RustBridge.NAV_RELOAD)
                showTransientStatus("Virtual Display · Reload")
            }
        }
        navGroup.addView(
            btnNavReload,
            LinearLayout.LayoutParams(dp(36), dp(36)).apply { marginStart = dp(4) }
        )

        iconNavPlayPause = createVectorIconView(R.drawable.ic_nav_pause, COL_TEXT_PRIMARY)
        btnNavPlayPause = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Virtual display play or pause"
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            addView(iconNavPlayPause, FrameLayout.LayoutParams(dp(18), dp(18), Gravity.CENTER))
            attachIosPressFeedback(this)
            setOnClickListener {
                isVirtualMediaPlaying = !isVirtualMediaPlaying
                iconNavPlayPause.animate()
                    .scaleX(0.7f)
                    .scaleY(0.7f)
                    .alpha(0.35f)
                    .setDuration(90)
                    .withEndAction {
                        iconNavPlayPause.setImageResource(
                            if (isVirtualMediaPlaying) R.drawable.ic_nav_pause else R.drawable.ic_nav_play
                        )
                        iconNavPlayPause.animate()
                            .scaleX(1f)
                            .scaleY(1f)
                            .alpha(1f)
                            .setDuration(140)
                            .setInterpolator(SPRING_EASE)
                            .start()
                    }
                    .start()
                RustBridge.sendVirtualNav(RustBridge.NAV_PLAY_PAUSE)
                showTransientStatus(
                    if (isVirtualMediaPlaying) "Virtual Display · Playing" else "Virtual Display · Paused"
                )
            }
        }
        navGroup.addView(
            btnNavPlayPause,
            LinearLayout.LayoutParams(dp(36), dp(36)).apply { marginStart = dp(4) }
        )

        dockBar.addView(
            navGroup,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        )

        // Dedicated Hide/Show Navigation button (with smooth slide + fade animation)
        iconToggleNav = createVectorIconView(R.drawable.ic_nav_toggle, COL_TEXT_MUTED)
        btnToggleNav = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Hide navigation buttons"
            background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
            addView(iconToggleNav, FrameLayout.LayoutParams(dp(17), dp(17), Gravity.CENTER))
            attachIosPressFeedback(this)
            setOnClickListener {
                toggleNavVisibility()
            }
        }
        dockBar.addView(
            btnToggleNav,
            LinearLayout.LayoutParams(dp(34), dp(36)).apply { marginStart = dp(4) }
        )

        capsuleContainer.addView(dockBar)
    }

    private fun createVectorIconView(drawableRes: Int, tintColor: Int): ImageView {
        return ImageView(this).apply {
            setImageResource(drawableRes)
            scaleType = ImageView.ScaleType.FIT_CENTER
            imageTintList = ColorStateList.valueOf(tintColor)
        }
    }

    private fun toggleControlsCollapsed() {
        isControlsCollapsed = !isControlsCollapsed
        anchorRightIfNeeded()

        btnCollapse.contentDescription =
            if (isControlsCollapsed) "Expand controls" else "Collapse controls"

        // Smooth flip to strictly the inverse icon (Expand <-> Collapse), zero app icon shown
        iconCollapse.animate()
            .scaleX(0.75f)
            .scaleY(0.75f)
            .rotationBy(180f)
            .setDuration(110)
            .setInterpolator(SPRING_EASE)
            .withEndAction {
                iconCollapse.setImageResource(
                    if (isControlsCollapsed) R.drawable.ic_expand else R.drawable.ic_collapse
                )
                iconCollapse.rotation = 0f
                iconCollapse.animate()
                    .scaleX(1f)
                    .scaleY(1f)
                    .setDuration(150)
                    .setInterpolator(SPRING_EASE)
                    .start()
            }
            .start()

        animateHorizontalFold(controlsGroup, show = !isControlsCollapsed)
    }

    private fun toggleNavVisibility() {
        isNavHidden = !isNavHidden
        anchorRightIfNeeded()

        btnToggleNav.contentDescription =
            if (isNavHidden) "Show navigation buttons" else "Hide navigation buttons"

        iconToggleNav.animate()
            .rotation(if (isNavHidden) 180f else 0f)
            .setDuration(220)
            .setInterpolator(SPRING_EASE)
            .start()

        animateHorizontalFold(navGroup, show = !isNavHidden)
    }

    private fun anchorRightIfNeeded() {
        val onRightHalf = (capsuleContainer.x + capsuleContainer.width / 2f) > (rootLayout.width / 2f)
        pendingRightEdgeAnchor = if (onRightHalf && capsuleContainer.width > 0) {
            capsuleContainer.x + capsuleContainer.width
        } else {
            null
        }
    }

    private fun animateHorizontalFold(target: View, show: Boolean) {
        target.animate().cancel()
        if (show) {
            target.visibility = View.VISIBLE
            target.measure(
                View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
                View.MeasureSpec.makeMeasureSpec(dp(36), View.MeasureSpec.EXACTLY)
            )
            val targetWidth = target.measuredWidth.coerceAtLeast(1)
            val lp = target.layoutParams
            lp.width = 0
            target.layoutParams = lp
            target.alpha = 0f
            target.scaleX = 0.92f

            ValueAnimator.ofInt(0, targetWidth).apply {
                duration = 240
                interpolator = SPRING_EASE
                addUpdateListener { anim ->
                    val cur = anim.animatedValue as Int
                    val p = target.layoutParams
                    p.width = cur
                    target.layoutParams = p
                    val frac = anim.animatedFraction
                    target.alpha = frac
                    target.scaleX = 0.92f + 0.08f * frac
                }
                addListener(object : AnimatorListenerAdapter() {
                    override fun onAnimationEnd(animation: Animator) {
                        val p = target.layoutParams
                        p.width = ViewGroup.LayoutParams.WRAP_CONTENT
                        target.layoutParams = p
                        target.alpha = 1f
                        target.scaleX = 1f
                        clampCapsuleToBounds()
                    }
                })
                start()
            }
        } else {
            val startWidth = target.width.coerceAtLeast(1)
            ValueAnimator.ofInt(startWidth, 0).apply {
                duration = 210
                interpolator = SPRING_EASE
                addUpdateListener { anim ->
                    val cur = anim.animatedValue as Int
                    val p = target.layoutParams
                    p.width = cur
                    target.layoutParams = p
                    val inv = 1f - anim.animatedFraction
                    target.alpha = inv
                    target.scaleX = 0.92f + 0.08f * inv
                }
                addListener(object : AnimatorListenerAdapter() {
                    override fun onAnimationEnd(animation: Animator) {
                        target.visibility = View.GONE
                        val p = target.layoutParams
                        p.width = ViewGroup.LayoutParams.WRAP_CONTENT
                        target.layoutParams = p
                        target.alpha = 1f
                        target.scaleX = 1f
                        clampCapsuleToBounds()
                    }
                })
                start()
            }
        }
    }

    private fun attachIosPressFeedback(view: View) {
        view.setOnTouchListener { v, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    v.animate().scaleX(0.93f).scaleY(0.93f).setDuration(80).start()
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.animate().scaleX(1f).scaleY(1f).setDuration(140).setInterpolator(SPRING_EASE).start()
                }
            }
            false
        }
    }

    private fun createCrystalGlassDrawable(radiusPx: Float): LayerDrawable {
        val base = GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            intArrayOf(COL_GLASS_TOP, COL_GLASS_BOTTOM)
        ).apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = radiusPx
            setStroke(dp(1), COL_GLASS_RIM)
        }
        val sheen = GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            intArrayOf(COL_GLASS_SPECULAR, 0x00FFFFFF)
        ).apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = radiusPx
        }
        return LayerDrawable(arrayOf(base, sheen)).apply {
            setLayerInset(1, dp(1), dp(1), dp(1), dp(14))
        }
    }

    private fun createIosGlassPill(fill: Int, stroke: Int): GradientDrawable {
        return GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(18).toFloat()
            setColor(fill)
            setStroke(dp(1), stroke)
        }
    }

    private fun createIosGradientPill(top: Int, bottom: Int, stroke: Int): GradientDrawable {
        return GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            intArrayOf(top, bottom)
        ).apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(18).toFloat()
            setStroke(dp(1), stroke)
        }
    }

    private fun createDivider(): View {
        return View(this).apply {
            setBackgroundColor(0x2EFFFFFF)
            layoutParams = LinearLayout.LayoutParams(dp(1), dp(20)).apply {
                setMargins(dp(5), 0, dp(5), 0)
            }
        }
    }

    private inner class DraggableCapsuleContainer(context: Context) : FrameLayout(context) {
        private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop.toFloat().coerceAtLeast(dp(6).toFloat())
        private var downRawX = 0f
        private var downRawY = 0f
        private var startX = 0f
        private var startY = 0f
        private var dragging = false

        override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = ev.rawX
                    downRawY = ev.rawY
                    startX = x
                    startY = y
                    dragging = false
                    return false
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = ev.rawX - downRawX
                    val dy = ev.rawY - downRawY
                    if (abs(dx) > touchSlop || abs(dy) > touchSlop) {
                        dragging = true
                        animate().scaleX(1.02f).scaleY(1.02f).setDuration(80).start()
                        return true
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    dragging = false
                }
            }
            return false
        }

        override fun onTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = event.rawX
                    downRawY = event.rawY
                    startX = x
                    startY = y
                    dragging = false
                    return true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downRawX
                    val dy = event.rawY - downRawY
                    if (!dragging && (abs(dx) > touchSlop || abs(dy) > touchSlop)) {
                        dragging = true
                        animate().scaleX(1.02f).scaleY(1.02f).setDuration(80).start()
                    }
                    if (dragging) {
                        applyClampedPosition(startX + dx, startY + dy)
                    }
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    animate().scaleX(1f).scaleY(1f).setDuration(120).setInterpolator(SPRING_EASE).start()
                    dragging = false
                    clampCapsuleToBounds()
                    return true
                }
            }
            return super.onTouchEvent(event)
        }
    }

    private fun applyClampedPosition(targetX: Float, targetY: Float) {
        if (rootLayout.width <= 0 || rootLayout.height <= 0) return
        val margin = dp(12).toFloat()
        val selfW = capsuleContainer.width.coerceAtLeast(dp(84))
        val selfH = capsuleContainer.height.coerceAtLeast(dp(44))
        val maxX = (rootLayout.width - selfW - margin).coerceAtLeast(margin)
        val maxY = (rootLayout.height - selfH - margin).coerceAtLeast(margin)
        capsuleContainer.x = targetX.coerceIn(margin, maxX)
        capsuleContainer.y = targetY.coerceIn(margin, maxY)
    }

    private fun clampCapsuleToBounds() {
        applyClampedPosition(capsuleContainer.x, capsuleContainer.y)
    }

    private fun loadOutfitFonts() {
        outfitRegular = buildOutfitTypeface(400)
        outfitMedium = buildOutfitTypeface(500)
        outfitSemiBold = buildOutfitTypeface(600)
    }

    private fun buildOutfitTypeface(weight: Int): Typeface {
        return try {
            val font = Font.Builder(resources, R.font.outfit_variable)
                .setFontVariationSettings("'wght' $weight")
                .build()
            val family = FontFamily.Builder(font).build()
            Typeface.CustomFallbackBuilder(family).build()
        } catch (_: Exception) {
            Typeface.create(Typeface.SANS_SERIF, weight, false)
        }
    }

    private fun refreshButtonsUi() {
        if (touchEnabled) {
            txtTouch.text = "Touch"
            txtTouch.setTextColor(COL_TEXT_PRIMARY)
            iconTouch.setImageResource(R.drawable.ic_touch_on)
            iconTouch.imageTintList = ColorStateList.valueOf(COL_TEXT_PRIMARY)
            btnTouch.background = createIosGradientPill(COL_FROSTED_TOP, COL_FROSTED_BOTTOM, COL_FROSTED_RIM)
        } else {
            txtTouch.text = "Locked"
            txtTouch.setTextColor(COL_TEXT_MUTED)
            iconTouch.setImageResource(R.drawable.ic_touch_off)
            iconTouch.imageTintList = ColorStateList.valueOf(COL_TEXT_MUTED)
            btnTouch.background = createIosGlassPill(COL_IOS_BTN_BG, COL_IOS_BTN_RIM)
        }

        btnFps.text = "$targetFps FPS"
        btnFps.setTextColor(COL_TEXT_PRIMARY)

        if (!useWifi) {
            txtUsb.setTextColor(COL_TEXT_ON_LIGHT)
            iconUsb.imageTintList = ColorStateList.valueOf(COL_TEXT_ON_LIGHT)
            btnUsb.background = createIosGradientPill(COL_ACTIVE_TOP, COL_ACTIVE_BOTTOM, COL_ACTIVE_RIM)
            txtWifi.setTextColor(COL_TEXT_MUTED)
            iconWifi.imageTintList = ColorStateList.valueOf(COL_TEXT_MUTED)
            btnWifi.background = createIosGlassPill(0x10FFFFFA, 0x20FFFFFA)
        } else {
            txtWifi.setTextColor(COL_TEXT_ON_LIGHT)
            iconWifi.imageTintList = ColorStateList.valueOf(COL_TEXT_ON_LIGHT)
            btnWifi.background = createIosGradientPill(COL_ACTIVE_TOP, COL_ACTIVE_BOTTOM, COL_ACTIVE_RIM)
            txtUsb.setTextColor(COL_TEXT_MUTED)
            iconUsb.imageTintList = ColorStateList.valueOf(COL_TEXT_MUTED)
            btnUsb.background = createIosGlassPill(0x10FFFFFA, 0x20FFFFFA)
        }

        iconNavPlayPause.setImageResource(
            if (isVirtualMediaPlaying) R.drawable.ic_nav_pause else R.drawable.ic_nav_play
        )
        iconCollapse.setImageResource(
            if (isControlsCollapsed) R.drawable.ic_expand else R.drawable.ic_collapse
        )
    }

    private fun reconnectStream() {
        val surface = activeSurface ?: return
        if (useWifi && wifiIp.isBlank()) {
            showStatus("Enter your PC Wi-Fi IP address", autoHide = false)
            openWifiDialog()
            return
        }

        val targetHost = if (useWifi) wifiIp.trim() else "127.0.0.1"
        val modeLabel = if (useWifi) "Wi-Fi ($targetHost)" else "USB"
        showStatus("Connecting via $modeLabel...", autoHide = false)

        RustBridge.disconnect()
        decoder?.release()

        val newDecoder = VideoDecoderSurface(surface, surfaceWidth, surfaceHeight) { ok, msg ->
            mainHandler.post {
                if (ok) {
                    showStatus("Connected · $modeLabel · $targetFps FPS", autoHide = true)
                } else {
                    showStatus(msg, autoHide = false)
                }
            }
        }
        decoder = newDecoder
        RustBridge.connect(
            targetHost,
            DEFAULT_PORT,
            surfaceWidth,
            surfaceHeight,
            DEFAULT_DPI,
            targetFps,
            newDecoder
        )
    }

    private fun openWifiDialog() {
        val container = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(14), dp(20), dp(6))
        }
        val info = TextView(this).apply {
            text = "Enter your Windows host IP on the same local Wi-Fi network, or scan automatically."
            typeface = outfitRegular
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, 0, 0, dp(10))
        }
        val ipInput = EditText(this).apply {
            hint = "Host Wi-Fi IP (e.g. 192.168.1.42)"
            typeface = outfitMedium
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setText(wifiIp)
        }
        val scanInfo = TextView(this).apply {
            text = ""
            typeface = outfitRegular
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(8), 0, 0)
        }
        container.addView(info)
        container.addView(ipInput)
        container.addView(scanInfo)

        val dialog = AlertDialog.Builder(this)
            .setTitle("Wi-Fi Connection")
            .setView(container)
            .setPositiveButton("Connect") { _, _ ->
                val entered = ipInput.text.toString().trim()
                if (entered.isNotEmpty()) {
                    wifiIp = entered
                    useWifi = true
                    saveConnectionPrefs()
                    refreshButtonsUi()
                    reconnectStream()
                }
            }
            .setNegativeButton("Cancel", null)
            .setNeutralButton("Find PC", null)
            .create()

        dialog.show()
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener {
            scanInfo.text = "Scanning local network for KokoDisplay Host..."
            discoverWifiHost { foundIp, hostName ->
                mainHandler.post {
                    if (foundIp != null) {
                        ipInput.setText(foundIp)
                        scanInfo.text = "Found: $hostName ($foundIp). Tap Connect."
                    } else {
                        scanInfo.text = "No host found automatically. Enter the IP shown in KokoDisplay Host."
                    }
                }
            }
        }
    }

    private fun saveConnectionPrefs() {
        getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_CONN_MODE, if (useWifi) "wifi" else "usb")
            .putString(KEY_WIFI_IP, wifiIp)
            .apply()
    }

    private fun discoverWifiHost(onDone: (String?, String?) -> Unit) {
        Thread {
            var socket: DatagramSocket? = null
            try {
                socket = DatagramSocket().apply {
                    broadcast = true
                    soTimeout = 1400
                }
                val payload = "KOKODISPLAY_DISCOVER".toByteArray(Charsets.UTF_8)
                val targets = mutableListOf<InetAddress>()
                try {
                    targets.add(InetAddress.getByName("255.255.255.255"))
                } catch (_: Exception) {
                }
                try {
                    val ifaces = NetworkInterface.getNetworkInterfaces()
                    while (ifaces.hasMoreElements()) {
                        val ni = ifaces.nextElement()
                        if (!ni.isUp || ni.isLoopback) continue
                        for (addr in ni.interfaceAddresses) {
                            addr.broadcast?.let { targets.add(it) }
                        }
                    }
                } catch (_: Exception) {
                }

                for (target in targets.distinct()) {
                    try {
                        socket.send(DatagramPacket(payload, payload.size, target, DISCOVERY_PORT))
                    } catch (_: Exception) {
                    }
                }

                val buf = ByteArray(128)
                val resp = DatagramPacket(buf, buf.size)
                socket.receive(resp)
                val text = String(resp.data, 0, resp.length, Charsets.UTF_8).trim()
                if (text.startsWith("KOKODISPLAY_HOST|")) {
                    val hostName = text.substringAfter("|").ifBlank { "Windows PC" }
                    onDone(resp.address.hostAddress, hostName)
                    return@Thread
                }
            } catch (_: Exception) {
            } finally {
                try {
                    socket?.close()
                } catch (_: Exception) {
                }
            }
            onDone(null, null)
        }.start()
    }

    private val hideStatusRunnable = Runnable {
        statusBadge.animate().alpha(0f).setDuration(240).withEndAction {
            statusBadge.visibility = View.GONE
        }.start()
    }

    private fun showTransientStatus(text: String) {
        showStatus(text, autoHide = true)
    }

    private fun showStatus(text: String, autoHide: Boolean) {
        mainHandler.removeCallbacks(hideStatusRunnable)
        statusBadge.animate().cancel()
        statusBadge.text = text
        statusBadge.alpha = 1f
        statusBadge.visibility = View.VISIBLE
        if (autoHide) {
            mainHandler.postDelayed(hideStatusRunnable, 2000)
        }
    }

    private fun dp(value: Int): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            resources.displayMetrics
        ).toInt()
    }

    private fun enableImmersiveFullscreen() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
    }

    private var wifiLock: WifiManager.WifiLock? = null

    /** Evita el ahorro de energía del Wi-Fi mientras la app está visible (menos picos de latencia). */
    @Suppress("DEPRECATION")
    private fun acquireWifiLock() {
        if (wifiLock?.isHeld == true) return
        try {
            val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager ?: return
            val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            } else {
                WifiManager.WIFI_MODE_FULL_HIGH_PERF
            }
            wifiLock = wm.createWifiLock(mode, "KokoDisplay:wifi").apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (_: Exception) {
            // Si el sistema lo rechaza, la app sigue funcionando sin el bloqueo
        }
    }

    private fun releaseWifiLock() {
        try {
            if (wifiLock?.isHeld == true) wifiLock?.release()
        } catch (_: Exception) {
        }
        wifiLock = null
    }

    override fun onResume() {
        super.onResume()
        acquireWifiLock()
    }

    override fun onPause() {
        releaseWifiLock()
        super.onPause()
    }

    override fun onDestroy() {
        super.onDestroy()
        releaseWifiLock()
        RustBridge.disconnect()
        decoder?.release()
        decoder = null
    }
}
