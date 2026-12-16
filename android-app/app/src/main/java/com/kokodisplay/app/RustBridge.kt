package com.kokodisplay.app

interface FrameCallback {
    fun onVideoFrame(data: ByteArray, ptsMs: Long)
    fun onConnectionState(connected: Boolean, message: String)
}

object RustBridge {
    init {
        System.loadLibrary("kokodisplay_android")
    }

    external fun connect(
        host: String,
        port: Int,
        width: Int,
        height: Int,
        dpiPercent: Int,
        targetFps: Int,
        callback: FrameCallback
    )

    external fun disconnect()
    external fun sendTouch(pointerId: Int, actionCode: Int, xNorm: Float, yNorm: Float)
    external fun sendTargetFps(fps: Int)
}
