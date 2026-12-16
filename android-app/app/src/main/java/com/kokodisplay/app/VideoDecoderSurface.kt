package com.kokodisplay.app

import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.view.Surface
import java.nio.ByteBuffer

class VideoDecoderSurface(
    surface: Surface,
    width: Int,
    height: Int,
    private val onState: (Boolean, String) -> Unit
) : FrameCallback {

    private val codec: MediaCodec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)

    @Volatile
    private var released = false

    init {
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        }
        codec.configure(format, surface, null, 0)
        codec.start()
    }

    override fun onVideoFrame(data: ByteArray, ptsMs: Long) {
        synchronized(this) {
            if (released) return
            try {
                val inIndex = codec.dequeueInputBuffer(10_000)
                if (inIndex >= 0) {
                    val inputBuffer: ByteBuffer? = codec.getInputBuffer(inIndex)
                    inputBuffer?.clear()
                    inputBuffer?.put(data)
                    codec.queueInputBuffer(inIndex, 0, data.size, ptsMs * 1000L, 0)
                }

                val info = MediaCodec.BufferInfo()
                var outIndex = codec.dequeueOutputBuffer(info, 0)
                while (outIndex >= 0) {
                    codec.releaseOutputBuffer(outIndex, true)
                    outIndex = codec.dequeueOutputBuffer(info, 0)
                }
            } catch (_: Exception) {
                // Ignorar frames tardíos si el Surface se está reiniciando
            }
        }
    }

    override fun onConnectionState(connected: Boolean, message: String) {
        onState(connected, message)
    }

    fun release() {
        synchronized(this) {
            if (released) return
            released = true
            try {
                codec.stop()
            } catch (_: Exception) {
            }
            try {
                codec.release()
            } catch (_: Exception) {
            }
        }
    }
}
