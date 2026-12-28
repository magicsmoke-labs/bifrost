package com.bifrost.app.clipboard

import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import android.util.Log
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.shizuku.IBifrostClipCallback
import com.bifrost.app.shizuku.ShizukuHelper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream

/**
 * Event-driven non-root clipboard bridge backed by Shizuku's [com.bifrost.app.shizuku.BifrostShizukuUserService].
 * Zero polling (0% idle CPU): receives instant Binder callbacks from system_server's IClipboard
 * running under ADB shell (`uid=2000`) privileges.
 */
class ShizukuClipboardBridge(
    private val context: Context,
    private val scope: CoroutineScope,
    private val onLocalClipCaptured: (ClipboardMime, ByteArray, String?) -> Unit,
) {
    companion object {
        private const val TAG = "ShizukuClipboardBridge"
    }

    @Volatile
    var isRunning: Boolean = false
        private set

    private val callback = object : IBifrostClipCallback.Stub() {
        override fun onClipText(text: String?) {
            if (!isRunning || text.isNullOrEmpty()) return
            scope.launch(Dispatchers.IO) {
                val bytes = text.toByteArray(Charsets.UTF_8)
                if (bytes.size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
                    onLocalClipCaptured(ClipboardMime.PLAIN_TEXT, bytes, null)
                }
            }
        }

        override fun onClipImageBytes(mimeType: String?, data: ByteArray?) {
            if (!isRunning || data == null || data.isEmpty()) return
            scope.launch(Dispatchers.IO) {
                decodeAndEmitPng(data)
            }
        }

        override fun onClipUri(mimeType: String?, uriString: String?) {
            if (!isRunning || uriString.isNullOrBlank()) return
            scope.launch(Dispatchers.IO) {
                runCatching {
                    val uri = Uri.parse(uriString)
                    context.contentResolver.openInputStream(uri)?.use { stream ->
                        val bitmap = BitmapFactory.decodeStream(stream) ?: return@use
                        try {
                            val alias = computeBitmapRgbaHash(bitmap)
                            val pngBytes = ByteArrayOutputStream().use { baos ->
                                bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, baos)
                                baos.toByteArray()
                            }
                            if (pngBytes.isNotEmpty() &&
                                pngBytes.size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES
                            ) {
                                onLocalClipCaptured(ClipboardMime.IMAGE_PNG, pngBytes, alias)
                            }
                        } finally {
                            bitmap.recycle()
                        }
                    }
                }.onFailure {
                    Log.w(TAG, "Failed reading clipboard image URI via Shizuku: ${it.message}")
                }
            }
        }

        override fun onStatus(status: String?) {
            Log.i(TAG, "Shizuku clipboard status: $status")
        }
    }

    fun start(): Boolean {
        if (!ShizukuHelper.refreshStatus().ready) return false
        isRunning = true
        val ok = ShizukuHelper.registerClipboardCallback(callback)
        if (!ok) {
            isRunning = false
        }
        return ok
    }

    fun stop() {
        isRunning = false
        ShizukuHelper.unregisterClipboardCallback()
    }

    private fun decodeAndEmitPng(rawImageBytes: ByteArray) {
        val bitmap = BitmapFactory.decodeByteArray(rawImageBytes, 0, rawImageBytes.size) ?: return
        try {
            val alias = computeBitmapRgbaHash(bitmap)
            val pngBytes = if (isPngHeader(rawImageBytes) &&
                rawImageBytes.size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES
            ) {
                rawImageBytes
            } else {
                ByteArrayOutputStream().use { baos ->
                    bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, baos)
                    baos.toByteArray()
                }
            }
            if (pngBytes.size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
                onLocalClipCaptured(ClipboardMime.IMAGE_PNG, pngBytes, alias)
            }
        } finally {
            bitmap.recycle()
        }
    }
}
