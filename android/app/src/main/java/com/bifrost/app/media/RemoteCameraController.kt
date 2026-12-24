package com.bifrost.app.media

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.Rect
import android.graphics.YuvImage
import android.net.Uri
import android.util.Log
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageCapture
import androidx.camera.core.ImageCaptureException
import androidx.camera.core.ImageProxy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import com.bifrost.app.protocol.VideoCodec
import com.bifrost.app.protocol.VideoStreamFrame
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

/**
 * Cross-device remote camera controller powered by CameraX:
 * - Streams `0x04` JPEG [VideoStreamFrame] preview frames via `ImageAnalysis`
 * - Switches between front and back cameras (`switch_camera`)
 * - Captures full-resolution photos (`capture_photo`) and emits them for file transfer + clipboard sync
 */
class RemoteCameraController(
    private val context: Context,
    private val lifecycleOwner: LifecycleOwner,
    private val onPreviewFrame: (VideoStreamFrame) -> Boolean,
    private val onPhotoCaptured: (file: File, uri: Uri) -> Unit,
    private val onStatusChanged: (sessionId: String, facing: String, active: Boolean, error: String?) -> Unit,
) {
    companion object {
        private const val TAG = "RemoteCameraController"
        private const val PREVIEW_MIN_INTERVAL_MS = 66L // ~15 fps
    }

    private val cameraExecutor: ExecutorService = Executors.newSingleThreadExecutor { r ->
        Thread(r, "BifrostCameraAnalysis").apply { isDaemon = true }
    }

    private var cameraProvider: ProcessCameraProvider? = null
    private var imageCapture: ImageCapture? = null

    @Volatile
    private var activeSessionId: UUID? = null

    @Volatile
    private var currentFacing: String = "back"

    @Volatile
    private var currentQuality: Int = 75

    private val frameSeq = AtomicLong(0L)
    private val lastFrameMs = AtomicLong(0L)

    val isActive: Boolean
        get() = activeSessionId != null

    fun hasCameraPermission(): Boolean =
        ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
            PackageManager.PERMISSION_GRANTED

    fun startPreview(sessionId: String, facing: String = "back", quality: Int = 75) {
        if (!hasCameraPermission()) {
            onStatusChanged(sessionId, facing, false, "CAMERA permission not granted")
            return
        }
        val uuid = runCatching { UUID.fromString(sessionId) }.getOrElse { UUID.randomUUID() }
        activeSessionId = uuid
        currentFacing = if (facing.equals("front", ignoreCase = true)) "front" else "back"
        currentQuality = quality.coerceIn(30, 95)
        frameSeq.set(0L)

        val providerFuture = ProcessCameraProvider.getInstance(context)
        providerFuture.addListener(
            {
                try {
                    val provider = providerFuture.get()
                    if (activeSessionId != uuid) {
                        runCatching { provider.unbindAll() }
                        return@addListener
                    }
                    cameraProvider = provider
                    bindCameraUseCases(provider, uuid)
                    onStatusChanged(uuid.toString(), currentFacing, true, null)
                } catch (t: Throwable) {
                    Log.e(TAG, "Failed to bind CameraX preview: ${t.message}", t)
                    activeSessionId = null
                    onStatusChanged(uuid.toString(), currentFacing, false, t.message ?: "Camera bind failed")
                }
            },
            ContextCompat.getMainExecutor(context),
        )
    }

    fun switchCamera(sessionId: String, requestedFacing: String?) {
        val nextFacing = when {
            requestedFacing.equals("front", ignoreCase = true) -> "front"
            requestedFacing.equals("back", ignoreCase = true) -> "back"
            else -> if (currentFacing == "back") "front" else "back"
        }
        startPreview(
            sessionId = activeSessionId?.toString() ?: sessionId,
            facing = nextFacing,
            quality = currentQuality,
        )
    }

    fun capturePhoto(sessionId: String) {
        val capture = imageCapture
        if (capture == null) {
            onStatusChanged(sessionId, currentFacing, false, "Camera preview not active")
            return
        }
        val dir = File(context.cacheDir, "camera_captures").apply { mkdirs() }
        val outFile = File(dir, "bifrost_photo_${System.currentTimeMillis()}.jpg")
        val outputOptions = ImageCapture.OutputFileOptions.Builder(outFile).build()
        capture.takePicture(
            outputOptions,
            cameraExecutor,
            object : ImageCapture.OnImageSavedCallback {
                override fun onImageSaved(outputFileResults: ImageCapture.OutputFileResults) {
                    val uri = outputFileResults.savedUri ?: Uri.fromFile(outFile)
                    onPhotoCaptured(outFile, uri)
                }

                override fun onError(exception: ImageCaptureException) {
                    Log.e(TAG, "Photo capture failed: ${exception.message}", exception)
                    onStatusChanged(sessionId, currentFacing, isActive, exception.message)
                }
            },
        )
    }

    fun stopPreview(notify: Boolean = true) {
        val sid = activeSessionId?.toString()
        activeSessionId = null
        imageCapture = null
        ContextCompat.getMainExecutor(context).execute {
            val provider = cameraProvider
            cameraProvider = null
            if (provider != null) {
                runCatching { provider.unbindAll() }
            } else {
                runCatching {
                    val future = ProcessCameraProvider.getInstance(context)
                    if (future.isDone) {
                        future.get().unbindAll()
                    }
                }
            }
        }
        if (notify && sid != null) {
            onStatusChanged(sid, currentFacing, false, null)
        }
    }

    fun shutdown() {
        stopPreview(notify = false)
        cameraExecutor.shutdown()
    }

    private fun bindCameraUseCases(provider: ProcessCameraProvider, sessionId: UUID) {
        val selector = if (currentFacing == "front") {
            CameraSelector.DEFAULT_FRONT_CAMERA
        } else {
            CameraSelector.DEFAULT_BACK_CAMERA
        }

        val analysis = ImageAnalysis.Builder()
            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
            .build()

        analysis.setAnalyzer(cameraExecutor) { proxy ->
            try {
                val now = System.currentTimeMillis()
                if (activeSessionId != sessionId || now - lastFrameMs.get() < PREVIEW_MIN_INTERVAL_MS) {
                    return@setAnalyzer
                }
                val jpeg = imageProxyToJpeg(proxy, currentQuality) ?: return@setAnalyzer
                val rotBits = ((proxy.imageInfo.rotationDegrees / 90) and 0x03) shl 1
                val frontBit = if (currentFacing == "front") VideoStreamFrame.FLAG_FRONT_CAMERA else 0
                val flags = VideoStreamFrame.FLAG_KEYFRAME or rotBits or frontBit

                val frame = VideoStreamFrame(
                    sessionId = sessionId,
                    frameSeq = frameSeq.incrementAndGet(),
                    timestampMs = now,
                    width = proxy.width,
                    height = proxy.height,
                    codec = VideoCodec.JPEG,
                    flags = flags,
                    data = jpeg,
                )
                if (onPreviewFrame(frame)) {
                    lastFrameMs.set(now)
                }
            } catch (t: Throwable) {
                Log.w(TAG, "Camera preview encode error: ${t.message}")
            } finally {
                proxy.close()
            }
        }

        val capture = ImageCapture.Builder()
            .setCaptureMode(ImageCapture.CAPTURE_MODE_MINIMIZE_LATENCY)
            .build()
        imageCapture = capture

        provider.unbindAll()
        provider.bindToLifecycle(lifecycleOwner, selector, analysis, capture)
    }

    private fun imageProxyToJpeg(proxy: ImageProxy, quality: Int): ByteArray? {
        if (proxy.format != ImageFormat.YUV_420_888 || proxy.planes.size < 3) return null
        val yBuffer = proxy.planes[0].buffer
        val uBuffer = proxy.planes[1].buffer
        val vBuffer = proxy.planes[2].buffer

        val ySize = yBuffer.remaining()
        val uSize = uBuffer.remaining()
        val vSize = vBuffer.remaining()

        val nv21 = ByteArray(ySize + uSize + vSize)
        yBuffer.get(nv21, 0, ySize)
        vBuffer.get(nv21, ySize, vSize)
        uBuffer.get(nv21, ySize + vSize, uSize)

        val yuvImage = YuvImage(nv21, ImageFormat.NV21, proxy.width, proxy.height, null)
        return ByteArrayOutputStream().use { baos ->
            yuvImage.compressToJpeg(Rect(0, 0, proxy.width, proxy.height), quality, baos)
            baos.toByteArray()
        }
    }
}
