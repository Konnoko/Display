package com.kokodisplay.app

import android.app.AlertDialog
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.EditText
import android.widget.FrameLayout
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

class MainActivity : AppCompatActivity() {

    companion object {
        private const val DEFAULT_DPI = 150
        private const val DEFAULT_PORT = 29500
        private const val DISCOVERY_PORT = 29501
        private const val PREFS_NAME = "kokodisplay_prefs"
        private const val KEY_CONN_MODE = "conn_mode"
        private const val KEY_WIFI_IP = "wifi_ip"
        private const val KEY_TARGET_FPS = "target_fps"
    }

    private var touchEnabled = true
    private var targetFps = 45
    private var useWifi = false
    private var wifiIp = ""

    private var decoder: VideoDecoderSurface? = null
    private var activeHolder: SurfaceHolder? = null
    private var surfaceWidth = 1340
    private var surfaceHeight = 800

    private val mainHandler = Handler(Looper.getMainLooper())
    private lateinit var statusBadge: TextView
    private lateinit var btnTouch: TextView
    private lateinit var btnFps: TextView
    private lateinit var btnConn: TextView
    private lateinit var btnReconnect: TextView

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

        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
        }
        val surfaceView = SurfaceView(this)
        root.addView(
            surfaceView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )

        // Captura multitáctil hacia Windows solo si touchEnabled == true
        surfaceView.setOnTouchListener { view, event ->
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

        // Indicador discreto de estado (se oculta automáticamente al conectar)
        statusBadge = TextView(this).apply {
            text = "Iniciando..."
            setTextColor(0xFFE2E8F0.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(14), dp(6), dp(14), dp(6))
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(20).toFloat()
                setColor(0xCC0F172A.toInt())
                setStroke(dp(1), 0xFF334155.toInt())
            }
        }
        root.addView(
            statusBadge,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.CENTER_HORIZONTAL
            ).apply {
                topMargin = dp(14)
            }
        )

        // Fila minimalista de botones circulares flotantes (sin controles DPI)
        val controlsRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        btnTouch = createCircleButton().apply {
            setOnClickListener {
                touchEnabled = !touchEnabled
                refreshButtonsUi()
                showTransientStatus(if (touchEnabled) "Táctil activado" else "Táctil bloqueado")
            }
        }

        btnFps = createCircleButton().apply {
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

        btnConn = createCircleButton().apply {
            setOnClickListener {
                openConnectionDialog()
            }
        }

        btnReconnect = createCircleButton(textSizeSp = 17f).apply {
            text = "↻"
            setOnClickListener {
                reconnectStream()
            }
        }

        val gap = dp(10)
        val circleSize = dp(48)
        listOf(btnTouch, btnFps, btnConn, btnReconnect).forEachIndexed { idx, btn ->
            val lp = LinearLayout.LayoutParams(circleSize, circleSize).apply {
                if (idx > 0) marginStart = gap
            }
            controlsRow.addView(btn, lp)
        }

        root.addView(
            controlsRow,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM or Gravity.END
            ).apply {
                setMargins(dp(18), dp(18), dp(18), dp(18))
            }
        )

        refreshButtonsUi()
        setContentView(root)

        surfaceView.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                activeHolder = holder
                surfaceWidth = surfaceView.width.takeIf { it > 0 } ?: 1340
                surfaceHeight = surfaceView.height.takeIf { it > 0 } ?: 800
                reconnectStream()
            }

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                if (width > 0 && height > 0) {
                    surfaceWidth = width
                    surfaceHeight = height
                }
            }

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                activeHolder = null
                RustBridge.disconnect()
                decoder?.release()
                decoder = null
            }
        })
    }

    override fun onDestroy() {
        super.onDestroy()
        RustBridge.disconnect()
        decoder?.release()
        decoder = null
    }

    private fun createCircleButton(textSizeSp: Float = 10.5f): TextView {
        return TextView(this).apply {
            gravity = Gravity.CENTER
            typeface = Typeface.DEFAULT_BOLD
            setTextSize(TypedValue.COMPLEX_UNIT_SP, textSizeSp)
            setLineSpacing(0f, 0.92f)
            isClickable = true
            isFocusable = true
        }
    }

    private fun styleCircle(view: TextView, strokeColor: Int, textColor: Int) {
        view.setTextColor(textColor)
        view.background = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(0xC80F172A.toInt())
            setStroke(dp(1.5f), strokeColor)
        }
    }

    private fun refreshButtonsUi() {
        if (touchEnabled) {
            btnTouch.text = "Táctil\nON"
            styleCircle(btnTouch, 0xFF10B981.toInt(), 0xFFA7F3D0.toInt())
        } else {
            btnTouch.text = "Táctil\nOFF"
            styleCircle(btnTouch, 0xFFF59E0B.toInt(), 0xFFFDE68A.toInt())
        }

        btnFps.text = "$targetFps\nFPS"
        styleCircle(btnFps, 0xFF22D3EE.toInt(), 0xFFE0F2FE.toInt())

        if (useWifi) {
            btnConn.text = "Wi-Fi"
            styleCircle(btnConn, 0xFF38BDF8.toInt(), 0xFFBAE6FD.toInt())
        } else {
            btnConn.text = "USB"
            styleCircle(btnConn, 0xFF64748B.toInt(), 0xFFE2E8F0.toInt())
        }

        styleCircle(btnReconnect, 0xFF94A3B8.toInt(), 0xFFF8FAFC.toInt())
    }

    private fun reconnectStream() {
        val holder = activeHolder ?: return
        if (useWifi && wifiIp.isBlank()) {
            showStatus("Configura la IP Wi-Fi de tu PC", autoHide = false)
            openConnectionDialog()
            return
        }

        val targetHost = if (useWifi) wifiIp.trim() else "127.0.0.1"
        val modeLabel = if (useWifi) "Wi-Fi ($targetHost)" else "USB"
        showStatus("Conectando por $modeLabel...", autoHide = false)

        RustBridge.disconnect()
        decoder?.release()
        val newDecoder = VideoDecoderSurface(holder.surface, surfaceWidth, surfaceHeight) { ok, msg ->
            mainHandler.post {
                if (ok) {
                    showStatus("Conectado • $modeLabel • $targetFps FPS", autoHide = true)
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

    private fun openConnectionDialog() {
        val container = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(12), dp(20), dp(4))
        }

        val info = TextView(this).apply {
            text = "Elige cable USB (latencia mínima) o Wi-Fi en la misma red que tu PC Windows 11."
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(0, 0, 0, dp(10))
        }

        val ipInput = EditText(this).apply {
            hint = "IP Wi-Fi del PC (ej. 192.168.1.50)"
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
            .setTitle("Conexión con PC")
            .setView(container)
            .setPositiveButton("Conectar Wi-Fi") { _, _ ->
                val entered = ipInput.text.toString().trim()
                if (entered.isNotEmpty()) {
                    wifiIp = entered
                    useWifi = true
                    saveConnectionPrefs()
                    refreshButtonsUi()
                    reconnectStream()
                }
            }
            .setNegativeButton("Usar USB") { _, _ ->
                useWifi = false
                saveConnectionPrefs()
                refreshButtonsUi()
                reconnectStream()
            }
            .setNeutralButton("Buscar PC en Wi-Fi", null)
            .create()

        dialog.show()
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener {
            scanInfo.text = "Buscando PC con KokoDisplay abierto en tu Wi-Fi..."
            discoverWifiHost { foundIp, hostName ->
                mainHandler.post {
                    if (foundIp != null) {
                        ipInput.setText(foundIp)
                        scanInfo.text = "PC encontrado: $hostName ($foundIp). Toca 'Conectar Wi-Fi'."
                    } else {
                        scanInfo.text = "No hubo respuesta automática. Escribe la IP que muestra KokoDisplay Host en tu PC."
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
                    val pcName = msg.substringAfter("|").ifBlank { "PC Windows" }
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
        statusBadge.animate().alpha(0f).setDuration(300).withEndAction {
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
            mainHandler.postDelayed(hideStatusRunnable, 2400)
        }
    }

    private fun dp(value: Int): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            resources.displayMetrics
        ).toInt()
    }

    private fun dp(value: Float): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value,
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
}
