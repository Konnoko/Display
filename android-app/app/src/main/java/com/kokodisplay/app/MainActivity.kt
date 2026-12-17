package com.kokodisplay.app

import android.app.AlertDialog
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.transition.AutoTransition
import android.transition.TransitionManager
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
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
        private const val PREFS_NAME = "kokodisplay_prefs"
        private const val KEY_CONN_MODE = "conn_mode"
        private const val KEY_WIFI_IP = "wifi_ip"
        private const val KEY_TARGET_FPS = "target_fps"

        private val COL_CAPSULE_BG: Int = 0xF0111713.toInt()
        private val COL_CAPSULE_BORDER: Int = 0x55529A70
        private val COL_MOSS_ACTIVE_BG: Int = 0x6635694B
        private val COL_MOSS_ACTIVE_BORDER: Int = 0x99529A70.toInt()
        private val COL_MINT_TEXT: Int = 0xFF8FE3B0.toInt()
        private val COL_ACTIVE_PILL: Int = 0x26FFFFFF
        private val COL_TEXT_PRIMARY: Int = 0xFFEEF2EF.toInt()
        private val COL_TEXT_MUTED: Int = 0xFF9EB0A4.toInt()
    }

    private var touchEnabled = true
    private var targetFps = 45
    private var useWifi = false
    private var wifiIp = ""
    private var isCollapsed = false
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
    private lateinit var expandedBar: LinearLayout
    private lateinit var collapsedBar: LinearLayout

    private lateinit var btnTouch: LinearLayout
    private lateinit var iconTouch: TouchRingIconView
    private lateinit var txtTouch: TextView

    private lateinit var btnFps: TextView
    private lateinit var btnUsb: LinearLayout
    private lateinit var txtUsb: TextView
    private lateinit var iconUsb: UsbIconView

    private lateinit var btnWifi: LinearLayout
    private lateinit var txtWifi: TextView
    private lateinit var iconWifi: WifiIconView

    private lateinit var btnReconnect: FrameLayout
    private lateinit var btnCollapse: FrameLayout
    private lateinit var collapsedFpsText: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        enableImmersiveFullscreen()

        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        useWifi = prefs.getString(KEY_CONN_MODE, "usb") == "wifi"
        wifiIp = prefs.getString(KEY_WIFI_IP, "") ?: ""
        targetFps = prefs.getInt(KEY_TARGET_FPS, 45).let {
            if (it == 30 || it == 45 || it == 60) it else 45
        }

        rootLayout = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
        }

        // NOTE: a TextureView is used here instead of a SurfaceView on purpose.
        // SurfaceView renders to its own independent compositor surface that sits in a
        // separate Z-order slot "behind" the app window (it punches a transparent hole
        // through the window to show its content). Any sibling view that uses elevation,
        // scaling or an animated resize (exactly what the draggable capsule + its
        // collapse/expand transition do) can race with that hole-punch and intermittently
        // fail to redraw, which is what made the floating capsule flicker out of
        // existence while being dragged or collapsed. TextureView draws like a normal
        // View inside the usual hierarchy, so it always composites correctly under the
        // capsule with no race condition.
        val textureView = TextureView(this)
        rootLayout.addView(
            textureView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )

        // Multi-touch forwarding to Windows host when touchEnabled == true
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

        // Subtle status toast badge
        statusBadge = TextView(this).apply {
            text = "Starting..."
            setTextColor(COL_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            setPadding(dp(14), dp(7), dp(14), dp(7))
            elevation = dp(6).toFloat()
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(20).toFloat()
                setColor(COL_CAPSULE_BG)
                setStroke(dp(1), COL_CAPSULE_BORDER)
            }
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

        buildFloatingCapsule(prefs)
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

        // Keep capsule always strictly inside screen bounds after any layout or orientation change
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

    private fun buildFloatingCapsule(prefs: android.content.SharedPreferences) {
        capsuleContainer = DraggableCapsuleContainer(this).apply {
            elevation = dp(10).toFloat()
            translationZ = dp(10).toFloat()
        }

        // 1) Expanded floating toolbar — draggable from ANYWHERE on the bar
        expandedBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(6), dp(5), dp(6), dp(5))
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(24).toFloat()
                setColor(COL_CAPSULE_BG)
                setStroke(dp(1), COL_CAPSULE_BORDER)
            }
        }

        // Drag grip handle visual cue
        val gripView = GripDotsView(this).apply {
            contentDescription = "Drag control bar"
            setPadding(dp(6), dp(8), dp(4), dp(8))
        }
        expandedBar.addView(gripView, LinearLayout.LayoutParams(dp(22), dp(34)))
        expandedBar.addView(createDivider())

        // Touch toggle (concentric ring icon + "Touch"/"Locked")
        iconTouch = TouchRingIconView(this)
        txtTouch = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            isSingleLine = true
        }
        btnTouch = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(11), 0, dp(11), 0)
            isClickable = true
            isFocusable = true
            addView(iconTouch, LinearLayout.LayoutParams(dp(16), dp(16)).apply {
                marginEnd = dp(6)
            })
            addView(txtTouch)
            setOnClickListener {
                touchEnabled = !touchEnabled
                refreshButtonsUi()
                showTransientStatus(if (touchEnabled) "Touch enabled" else "Touch locked")
            }
        }
        expandedBar.addView(btnTouch, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            dp(36)
        ).apply { marginStart = dp(4) })

        // FPS stepper
        btnFps = TextView(this).apply {
            gravity = Gravity.CENTER
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            setPadding(dp(10), 0, dp(10), 0)
            isSingleLine = true
            isClickable = true
            isFocusable = true
            setOnClickListener {
                targetFps = when (targetFps) {
                    30 -> 45
                    45 -> 60
                    else -> 30
                }
                prefs.edit().putInt(KEY_TARGET_FPS, targetFps).apply()
                RustBridge.sendTargetFps(targetFps)
                refreshButtonsUi()
                showTransientStatus("$targetFps FPS")
            }
        }
        expandedBar.addView(btnFps, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            dp(36)
        ).apply { marginStart = dp(3) })

        // Dedicated USB button
        iconUsb = UsbIconView(this)
        txtUsb = TextView(this).apply {
            text = "USB"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            isSingleLine = true
        }
        btnUsb = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(10), 0, dp(10), 0)
            isClickable = true
            isFocusable = true
            addView(iconUsb, LinearLayout.LayoutParams(dp(14), dp(14)).apply {
                marginEnd = dp(5)
            })
            addView(txtUsb)
            setOnClickListener {
                useWifi = false
                saveConnectionPrefs()
                refreshButtonsUi()
                reconnectStream()
            }
        }
        expandedBar.addView(btnUsb, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            dp(36)
        ).apply { marginStart = dp(3) })

        // Dedicated Wi-Fi button
        iconWifi = WifiIconView(this)
        txtWifi = TextView(this).apply {
            text = "Wi-Fi"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.DEFAULT_BOLD
            isSingleLine = true
        }
        btnWifi = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(10), 0, dp(10), 0)
            isClickable = true
            isFocusable = true
            addView(iconWifi, LinearLayout.LayoutParams(dp(14), dp(14)).apply {
                marginEnd = dp(5)
            })
            addView(txtWifi)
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
        expandedBar.addView(btnWifi, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            dp(36)
        ).apply { marginStart = dp(3) })

        // Reconnect icon button
        btnReconnect = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Reconnect stream"
            val icon = ReconnectIconView(context)
            addView(icon, FrameLayout.LayoutParams(dp(16), dp(16), Gravity.CENTER))
            setOnClickListener {
                reconnectStream()
            }
        }
        expandedBar.addView(btnReconnect, LinearLayout.LayoutParams(dp(36), dp(36)).apply {
            marginStart = dp(2)
        })

        expandedBar.addView(createDivider())

        // Icon-only Collapse button (shrinks smoothly into draggable capsule pill)
        btnCollapse = FrameLayout(this).apply {
            isClickable = true
            isFocusable = true
            contentDescription = "Collapse controls into capsule"
            val icon = CollapseIconView(context)
            addView(icon, FrameLayout.LayoutParams(dp(15), dp(15), Gravity.CENTER))
            setOnClickListener {
                collapseCapsule()
            }
        }
        expandedBar.addView(btnCollapse, LinearLayout.LayoutParams(dp(36), dp(36)).apply {
            marginStart = dp(2)
        })

        // 2) Collapsed compact draggable capsule (never uses alpha=0 or disappears)
        collapsedBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            visibility = View.GONE
            isClickable = true
            isFocusable = true
            minimumWidth = dp(98)
            minimumHeight = dp(42)
            setPadding(dp(10), dp(7), dp(12), dp(7))
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(22).toFloat()
                setColor(COL_CAPSULE_BG)
                setStroke(dp(1), COL_MOSS_ACTIVE_BORDER)
            }
            setOnClickListener {
                expandCapsule()
            }
        }

        val collapsedGrip = GripDotsView(this)
        collapsedBar.addView(collapsedGrip, LinearLayout.LayoutParams(dp(14), dp(22)).apply {
            marginEnd = dp(6)
        })

        // Crisp yandere outline emblem (contour only, zero fill)
        val emblemImg = ImageView(this).apply {
            setImageResource(R.drawable.frieren_contour)
            scaleType = ImageView.ScaleType.FIT_CENTER
            contentDescription = "KokoDisplay emblem"
        }
        collapsedBar.addView(emblemImg, LinearLayout.LayoutParams(dp(24), dp(24)).apply {
            marginEnd = dp(7)
        })

        collapsedFpsText = TextView(this).apply {
            text = "$targetFps"
            setTextColor(COL_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.MONOSPACE
            isSingleLine = true
        }
        collapsedBar.addView(collapsedFpsText, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            ViewGroup.LayoutParams.WRAP_CONTENT
        ).apply { marginEnd = dp(6) })

        val expandChevron = ChevronExpandView(this)
        collapsedBar.addView(expandChevron, LinearLayout.LayoutParams(dp(12), dp(12)))

        capsuleContainer.addView(expandedBar)
        capsuleContainer.addView(collapsedBar)
    }

    private fun createDivider(): View {
        return View(this).apply {
            setBackgroundColor(0x22FFFFFF)
            layoutParams = LinearLayout.LayoutParams(dp(1), dp(20)).apply {
                setMargins(dp(4), 0, dp(4), 0)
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
                        animate().scaleX(1.03f).scaleY(1.03f).setDuration(80).start()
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
                        animate().scaleX(1.03f).scaleY(1.03f).setDuration(80).start()
                    }
                    if (dragging) {
                        applyClampedPosition(startX + dx, startY + dy)
                    }
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    animate().scaleX(1f).scaleY(1f).setDuration(100).start()
                    if (!dragging && isCollapsed) {
                        expandCapsule()
                    }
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
        val selfW = capsuleContainer.width.coerceAtLeast(dp(96))
        val selfH = capsuleContainer.height.coerceAtLeast(dp(42))
        val maxX = (rootLayout.width - selfW - margin).coerceAtLeast(margin)
        val maxY = (rootLayout.height - selfH - margin).coerceAtLeast(margin)
        capsuleContainer.x = targetX.coerceIn(margin, maxX)
        capsuleContainer.y = targetY.coerceIn(margin, maxY)
    }

    private fun clampCapsuleToBounds() {
        applyClampedPosition(capsuleContainer.x, capsuleContainer.y)
    }

    private fun collapseCapsule() {
        if (isCollapsed) return
        isCollapsed = true

        val onRightHalf = (capsuleContainer.x + capsuleContainer.width / 2f) > (rootLayout.width / 2f)
        if (onRightHalf && capsuleContainer.width > 0) {
            pendingRightEdgeAnchor = capsuleContainer.x + capsuleContainer.width
        } else {
            pendingRightEdgeAnchor = null
        }

        if (capsuleContainer.isLaidOut) {
            TransitionManager.beginDelayedTransition(
                capsuleContainer,
                AutoTransition().apply {
                    duration = 190
                    interpolator = DecelerateInterpolator()
                }
            )
        }
        expandedBar.visibility = View.GONE
        collapsedBar.visibility = View.VISIBLE
        collapsedBar.alpha = 1f
        collapsedBar.scaleX = 1f
        collapsedBar.scaleY = 1f
    }

    private fun expandCapsule() {
        if (!isCollapsed) return
        isCollapsed = false

        val onRightHalf = (capsuleContainer.x + capsuleContainer.width / 2f) > (rootLayout.width / 2f)
        if (onRightHalf && capsuleContainer.width > 0) {
            pendingRightEdgeAnchor = capsuleContainer.x + capsuleContainer.width
        } else {
            pendingRightEdgeAnchor = null
        }

        if (capsuleContainer.isLaidOut) {
            TransitionManager.beginDelayedTransition(
                capsuleContainer,
                AutoTransition().apply {
                    duration = 210
                    interpolator = DecelerateInterpolator()
                }
            )
        }
        collapsedBar.visibility = View.GONE
        expandedBar.visibility = View.VISIBLE
        expandedBar.alpha = 1f
        expandedBar.scaleX = 1f
        expandedBar.scaleY = 1f
    }

    private fun refreshButtonsUi() {
        if (touchEnabled) {
            txtTouch.text = "Touch"
            txtTouch.setTextColor(COL_MINT_TEXT)
            iconTouch.setTouchEnabled(true, COL_MINT_TEXT)
            btnTouch.background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(18).toFloat()
                setColor(COL_MOSS_ACTIVE_BG)
                setStroke(dp(1), COL_MOSS_ACTIVE_BORDER)
            }
        } else {
            txtTouch.text = "Locked"
            txtTouch.setTextColor(COL_TEXT_MUTED)
            iconTouch.setTouchEnabled(false, COL_TEXT_MUTED)
            btnTouch.background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(18).toFloat()
                setColor(0x14FFFFFF)
            }
        }

        btnFps.text = "$targetFps FPS"
        btnFps.setTextColor(COL_TEXT_PRIMARY)
        collapsedFpsText.text = "$targetFps"

        if (!useWifi) {
            txtUsb.setTextColor(Color.WHITE)
            iconUsb.setTintColor(Color.WHITE)
            btnUsb.background = pillBg(COL_ACTIVE_PILL, COL_CAPSULE_BORDER)

            txtWifi.setTextColor(COL_TEXT_MUTED)
            iconWifi.setTintColor(COL_TEXT_MUTED)
            btnWifi.background = null
        } else {
            txtWifi.setTextColor(Color.WHITE)
            iconWifi.setTintColor(Color.WHITE)
            btnWifi.background = pillBg(COL_ACTIVE_PILL, COL_CAPSULE_BORDER)

            txtUsb.setTextColor(COL_TEXT_MUTED)
            iconUsb.setTintColor(COL_TEXT_MUTED)
            btnUsb.background = null
        }
    }

    private fun pillBg(fill: Int, stroke: Int): GradientDrawable {
        return GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(18).toFloat()
            setColor(fill)
            setStroke(dp(1), stroke)
        }
    }

    private fun reconnectStream() {
        val surface = activeSurface ?: return
        if (useWifi && wifiIp.isBlank()) {
            showStatus("Configure your PC Wi-Fi IP address", autoHide = false)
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
            setPadding(dp(20), dp(12), dp(20), dp(4))
        }
        val info = TextView(this).apply {
            text = "Enter your Windows 11 host IP on the same local Wi-Fi network, or scan automatically."
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, 0, 0, dp(10))
        }
        val ipInput = EditText(this).apply {
            hint = "PC Wi-Fi IP (e.g. 192.168.1.42)"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setText(wifiIp)
        }
        val scanInfo = TextView(this).apply {
            text = ""
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, dp(8), 0, 0)
        }
        container.addView(info)
        container.addView(ipInput)
        container.addView(scanInfo)

        val dialog = AlertDialog.Builder(this)
            .setTitle("Wi-Fi Connection")
            .setView(container)
            .setPositiveButton("Connect Wi-Fi") { _, _ ->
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
            scanInfo.text = "Scanning Wi-Fi for KokoDisplay Host..."
            discoverWifiHost { foundIp, hostName ->
                mainHandler.post {
                    if (foundIp != null) {
                        ipInput.setText(foundIp)
                        scanInfo.text = "Found: $hostName ($foundIp). Tap 'Connect Wi-Fi'."
                    } else {
                        scanInfo.text = "No host responded automatically. Enter the IP shown in KokoDisplay Host."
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
                val buf = ByteArray(256)
                val reply = DatagramPacket(buf, buf.size)
                socket.receive(reply)
                val msg = String(reply.data, 0, reply.length, Charsets.UTF_8)
                if (msg.startsWith("KOKODISPLAY_HOST|") || msg.startsWith("TABDISPLAY_HOST|")) {
                    val pcName = msg.substringAfter("|").ifBlank { "Windows PC" }
                    onDone(reply.address.hostAddress, pcName)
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
        statusBadge.animate().alpha(0f).setDuration(260).withEndAction {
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
            mainHandler.postDelayed(hideStatusRunnable, 2200)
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

    override fun onDestroy() {
        super.onDestroy()
        RustBridge.disconnect()
        decoder?.release()
        decoder = null
    }

    // --- Custom Minimalist Vector Canvas Icons ---

    private class TouchRingIconView(context: Context) : View(context) {
        private var enabledState = true
        private val outerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
        private val innerPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val slashPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeCap = Paint.Cap.ROUND }

        fun setTouchEnabled(enabled: Boolean, color: Int) {
            enabledState = enabled
            outerPaint.color = (color and 0x00FFFFFF) or 0x77000000
            outerPaint.pathEffect = if (enabled) null else DashPathEffect(floatArrayOf(6f, 6f), 0f)
            innerPaint.color = color
            innerPaint.style = if (enabled) Paint.Style.FILL else Paint.Style.STROKE
            slashPaint.color = color
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val cx = width / 2f
            val cy = height / 2f
            val minDim = width.coerceAtMost(height).toFloat()
            outerPaint.strokeWidth = minDim * 0.1f
            innerPaint.strokeWidth = minDim * 0.11f
            slashPaint.strokeWidth = minDim * 0.11f
            canvas.drawCircle(cx, cy, minDim * 0.38f, outerPaint)
            canvas.drawCircle(cx, cy, minDim * 0.16f, innerPaint)
            if (!enabledState) {
                canvas.drawLine(minDim * 0.2f, minDim * 0.8f, minDim * 0.8f, minDim * 0.2f, slashPaint)
            }
        }
    }

    private class GripDotsView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = COL_TEXT_MUTED }
        override fun onDraw(canvas: Canvas) {
            val r = (width.coerceAtMost(height) * 0.085f).coerceAtLeast(2f)
            val cx1 = width * 0.36f
            val cx2 = width * 0.64f
            val ys = floatArrayOf(height * 0.28f, height * 0.5f, height * 0.72f)
            for (y in ys) {
                canvas.drawCircle(cx1, y, r, paint)
                canvas.drawCircle(cx2, y, r, paint)
            }
        }
    }

    private class UsbIconView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            color = COL_TEXT_MUTED
        }
        fun setTintColor(c: Int) {
            paint.color = c
            invalidate()
        }
        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            paint.strokeWidth = w * 0.11f
            canvas.drawLine(w * 0.5f, h * 0.16f, w * 0.5f, h * 0.84f, paint)
            canvas.drawLine(w * 0.5f, h * 0.62f, w * 0.24f, h * 0.40f, paint)
            canvas.drawLine(w * 0.5f, h * 0.54f, w * 0.76f, h * 0.34f, paint)
            canvas.drawCircle(w * 0.5f, h * 0.16f, w * 0.08f, paint)
        }
    }

    private class WifiIconView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            color = COL_TEXT_MUTED
        }
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = COL_TEXT_MUTED }
        fun setTintColor(c: Int) {
            paint.color = c
            dotPaint.color = c
            invalidate()
        }
        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            // The two arcs used to be nested too tightly relative to their stroke width
            // (barely any radial gap between them), so at the icon's real on-screen size
            // (14dp) both rings merged into a single blob instead of reading as Wi-Fi
            // waves. Thinner stroke + a bigger gap between the two radii keeps them
            // distinct even at tiny sizes.
            paint.strokeWidth = w * 0.14f
            val cx = w * 0.5f
            val cy = h * 0.80f
            canvas.drawArc(cx - w * 0.42f, cy - w * 0.42f, cx + w * 0.42f, cy + w * 0.42f, 215f, 110f, false, paint)
            canvas.drawArc(cx - w * 0.24f, cy - w * 0.24f, cx + w * 0.24f, cy + w * 0.24f, 215f, 110f, false, paint)
            canvas.drawCircle(cx, cy, w * 0.075f, dotPaint)
        }
    }

    private class ReconnectIconView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            color = COL_TEXT_PRIMARY
        }
        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            paint.strokeWidth = w * 0.11f
            canvas.drawArc(RectF(w * 0.18f, h * 0.18f, w * 0.82f, h * 0.82f), 40f, 275f, false, paint)
            canvas.drawLine(w * 0.72f, h * 0.22f, w * 0.82f, h * 0.42f, paint)
            canvas.drawLine(w * 0.82f, h * 0.42f, w * 0.62f, h * 0.40f, paint)
        }
    }

    private class CollapseIconView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
            color = COL_TEXT_PRIMARY
        }
        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            paint.strokeWidth = w * 0.12f
            val p1 = Path().apply {
                moveTo(w * 0.18f, h * 0.82f)
                lineTo(w * 0.44f, h * 0.56f)
                moveTo(w * 0.24f, h * 0.56f)
                lineTo(w * 0.44f, h * 0.56f)
                lineTo(w * 0.44f, h * 0.76f)
            }
            val p2 = Path().apply {
                moveTo(w * 0.82f, h * 0.18f)
                lineTo(w * 0.56f, h * 0.44f)
                moveTo(w * 0.76f, h * 0.44f)
                lineTo(w * 0.56f, h * 0.44f)
                lineTo(w * 0.56f, h * 0.24f)
            }
            canvas.drawPath(p1, paint)
            canvas.drawPath(p2, paint)
        }
    }

    private class ChevronExpandView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
            color = COL_TEXT_MUTED
        }
        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            paint.strokeWidth = w * 0.14f
            val path = Path().apply {
                moveTo(w * 0.35f, h * 0.22f)
                lineTo(w * 0.68f, h * 0.50f)
                lineTo(w * 0.35f, h * 0.78f)
            }
            canvas.drawPath(path, paint)
        }
    }
}
