package com.bifrost.app.media

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.os.Handler
import android.os.HandlerThread
import android.util.DisplayMetrics
import android.util.Log
import android.view.WindowManager
import com.bifrost.app.protocol.VideoCodec
import com.bifrost.app.protocol.VideoStreamFrame
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Streams adaptive JPEG `0x03` [VideoStreamFrame] frames using Android `MediaProjection` +
 * `VirtualDisplay` + `ImageReader`, or via Root `su -c screencap -p` when Root mode is active
 * and MediaProjection has not been granted.
 */
class ScreenMirrorStreamer(
    private val context: Context,
    private val scope: CoroutineScope,
    private val onFrameReady: (VideoStreamFrame) -> Boolean,
    private val onStopped: (sessionId: String, error: String?) -> Unit,
) {
    companion object {
        private const val TAG = "ScreenMirrorStreamer"
    }

    private var mediaProjection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var imageReader: ImageReader? = null
    private var handlerThread: HandlerThread? = null
    private var rootCaptureJob: Job? = null

    @Volatile
    private var activeSessionId: UUID? = null

    @Volatile
    private var targetFps: Int = 20

    @Volatile
    private var targetQuality: Int = 70

    @Volatile
    private var targetMaxWidth: Int = 1080

    private val frameSeq = AtomicLong(0L)
    private val lastFrameSentMs = AtomicLong(0L)
    private val encodingBusy = AtomicBoolean(false)

    val isStreaming: Boolean
        get() = activeSessionId != null && (virtualDisplay != null || rootCaptureJob?.isActive == true)

    fun currentSessionId(): String? = activeSessionId?.toString()

    fun updateConfig(maxWidth: Int, fps: Int, quality: Int) {
        targetMaxWidth = maxWidth.coerceIn(320, 2160)
        targetFps = fps.coerceIn(1, 30)
        targetQuality = quality.coerceIn(20, 95)
    }

    fun startWithMediaProjection(
        projection: MediaProjection,
        sessionId: String,
        maxWidth: Int,
        fps: Int,
        quality: Int,
    ) {
        stop(notify = false)
        val uuid = parseUuidOrRandom(sessionId)
        activeSessionId = uuid
        updateConfig(maxWidth, fps, quality)
        frameSeq.set(0L)
        lastFrameSentMs.set(0L)

        val (displayW, displayH, densityDpi) = resolveDisplayMetrics()
        val scale = if (displayW > targetMaxWidth) {
            targetMaxWidth.toFloat() / displayW.toFloat()
        } else {
            1f
        }
        val captureW = ((displayW * scale).toInt() and 0xFFFE).coerceAtLeast(320)
        val captureH = ((displayH * scale).toInt() and 0xFFFE).coerceAtLeast(320)

        val thread = HandlerThread("BifrostScreenMirror").apply { start() }
        handlerThread = thread
        val handler = Handler(thread.looper)

        mediaProjection = projection
        projection.registerCallback(
            object : MediaProjection.Callback() {
                override fun onStop() {
                    Log.i(TAG, "MediaProjection stopped by system")
                    val sid = activeSessionId?.toString()
                    stop(notify = false)
                    if (sid != null) {
                        onStopped(sid, null)
                    }
                }
            },
            handler,
        )

        val reader = ImageReader.newInstance(captureW, captureH, PixelFormat.RGBA_8888, 2)
        imageReader = reader
        reader.setOnImageAvailableListener(
            { r ->
                val image = runCatching { r.acquireLatestImage() }.getOrNull() ?: return@setOnImageAvailableListener
                try {
                    val now = System.currentTimeMillis()
                    val minInterval = (1000L / targetFps.coerceAtLeast(1))
                    if (now - lastFrameSentMs.get() < minInterval) {
                        return@setOnImageAvailableListener
                    }
                    if (!encodingBusy.compareAndSet(false, true)) {
                        return@setOnImageAvailableListener
                    }
                    try {
                        val plane = image.planes[0]
                        val buffer = plane.buffer
                        val pixelStride = plane.pixelStride
                        val rowStride = plane.rowStride
                        val rowPadding = rowStride - pixelStride * captureW
                        val paddedWidth = captureW + rowPadding / pixelStride

                        val rawBitmap = Bitmap.createBitmap(
                            paddedWidth,
                            captureH,
                            Bitmap.Config.ARGB_8888,
                        )
                        try {
                            rawBitmap.copyPixelsFromBuffer(buffer)
                            val cropped = if (paddedWidth != captureW) {
                                Bitmap.createBitmap(rawBitmap, 0, 0, captureW, captureH)
                            } else {
                                rawBitmap
                            }
                            try {
                                val jpeg = ByteArrayOutputStream().use { baos ->
                                    cropped.compress(Bitmap.CompressFormat.JPEG, targetQuality, baos)
                                    baos.toByteArray()
                                }
                                val seq = frameSeq.incrementAndGet()
                                val frame = VideoStreamFrame(
                                    sessionId = uuid,
                                    frameSeq = seq,
                                    timestampMs = now,
                                    width = captureW,
                                    height = captureH,
                                    codec = VideoCodec.JPEG,
                                    flags = VideoStreamFrame.FLAG_KEYFRAME,
                                    data = jpeg,
                                )
                                if (onFrameReady(frame)) {
                                    lastFrameSentMs.set(now)
                                }
                            } finally {
                                if (cropped !== rawBitmap) cropped.recycle()
                            }
                        } finally {
                            rawBitmap.recycle()
                        }
                    } finally {
                        encodingBusy.set(false)
                    }
                } catch (t: Throwable) {
                    Log.w(TAG, "Frame capture error: ${t.message}")
                } finally {
                    image.close()
                }
            },
            handler,
        )

        virtualDisplay = projection.createVirtualDisplay(
            "BifrostMirror",
            captureW,
            captureH,
            densityDpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
            reader.surface,
            null,
            handler,
        )
        Log.i(TAG, "Started MediaProjection mirror ${captureW}x${captureH} @ ${targetFps}fps q=$targetQuality")
    }

    /**
     * Optional Root fallback using `su -c screencap -p` when Root mode is active.
     */
    fun startWithRootScreencap(
        sessionId: String,
        maxWidth: Int,
        fps: Int,
        quality: Int,
    ) {
        stop(notify = false)
        val uuid = parseUuidOrRandom(sessionId)
        activeSessionId = uuid
        updateConfig(maxWidth, fps, quality)
        frameSeq.set(0L)

        rootCaptureJob = scope.launch(Dispatchers.IO) {
            Log.i(TAG, "Started root screencap mirror loop")
            while (isActive && activeSessionId == uuid) {
                val frameStart = System.currentTimeMillis()
                try {
                    val proc = ProcessBuilder("su", "-c", "screencap -p").start()
                    val pngBytes = proc.inputStream.use { it.readBytes() }
                    proc.waitFor()
                    if (pngBytes.isNotEmpty()) {
                        val bmp = BitmapFactory.decodeByteArray(pngBytes, 0, pngBytes.size)
                        if (bmp != null) {
                            try {
                                val scaled = if (bmp.width > targetMaxWidth) {
                                    val newH = (bmp.height * targetMaxWidth) / bmp.width
                                    Bitmap.createScaledBitmap(bmp, targetMaxWidth, newH, true)
                                } else {
                                    bmp
                                }
                                try {
                                    val jpeg = ByteArrayOutputStream().use { baos ->
                                        scaled.compress(Bitmap.CompressFormat.JPEG, targetQuality, baos)
                                        baos.toByteArray()
                                    }
                                    val frame = VideoStreamFrame(
                                        sessionId = uuid,
                                        frameSeq = frameSeq.incrementAndGet(),
                                        timestampMs = System.currentTimeMillis(),
                                        width = scaled.width,
                                        height = scaled.height,
                                        codec = VideoCodec.JPEG,
                                        flags = VideoStreamFrame.FLAG_KEYFRAME,
                                        data = jpeg,
                                    )
                                    onFrameReady(frame)
                                } finally {
                                    if (scaled !== bmp) scaled.recycle()
                                }
                            } finally {
                                bmp.recycle()
                            }
                        }
                    }
                } catch (t: Throwable) {
                    Log.w(TAG, "Root screencap failed: ${t.message}")
                    val sid = uuid.toString()
                    stop(notify = false)
                    onStopped(sid, t.message)
                    return@launch
                }

                val elapsed = System.currentTimeMillis() - frameStart
                val targetPeriod = 1000L / targetFps.coerceAtLeast(1)
                val wait = (targetPeriod - elapsed).coerceAtLeast(50L)
                delay(wait)
            }
        }
    }

    fun stop(notify: Boolean = true) {
        val sid = activeSessionId?.toString()
        activeSessionId = null
        rootCaptureJob?.cancel()
        rootCaptureJob = null
        runCatching { virtualDisplay?.release() }
        virtualDisplay = null
        runCatching { imageReader?.close() }
        imageReader = null
        runCatching { mediaProjection?.stop() }
        mediaProjection = null
        runCatching { handlerThread?.quitSafely() }
        handlerThread = null
        encodingBusy.set(false)
        if (notify && sid != null) {
            onStopped(sid, null)
        }
    }

    private fun resolveDisplayMetrics(): Triple<Int, Int, Int> {
        val wm = context.getSystemService(Context.WINDOW_SERVICE) as WindowManager
        val dm = DisplayMetrics()
        @Suppress("DEPRECATION")
        wm.defaultDisplay?.getRealMetrics(dm)
        val w = dm.widthPixels.takeIf { it > 0 } ?: 1080
        val h = dm.heightPixels.takeIf { it > 0 } ?: 2400
        val dpi = dm.densityDpi.takeIf { it > 0 } ?: 420
        return Triple(w, h, dpi)
    }

    private fun parseUuidOrRandom(raw: String): UUID =
        runCatching { UUID.fromString(raw) }.getOrElse { UUID.randomUUID() }
}
