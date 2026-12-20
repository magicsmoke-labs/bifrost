package com.bifrost.app.clipboard

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.Uri
import android.util.Log
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.BufferedReader
import java.io.ByteArrayOutputStream
import java.io.InputStreamReader
import java.nio.ByteBuffer
import java.util.Base64
import java.util.concurrent.TimeUnit

/**
 * Manages the single persistent root `app_process` clipboard daemon over the abstract
 * LocalSocket `"bifrost_priv_clip"`.
 */
class RootClipboardBridge(
    private val context: Context,
    private val scope: CoroutineScope,
    private val onLocalClipCaptured: (ClipboardMime, ByteArray, String?) -> Unit,
) {
    companion object {
        private const val TAG = "RootClipboardBridge"

        fun probeRootAccess(): Boolean {
            return try {
                val proc = ProcessBuilder("su", "-c", "id")
                    .redirectErrorStream(true)
                    .start()
                val output = proc.inputStream.bufferedReader().use { it.readText() }
                val finished = proc.waitFor(3, TimeUnit.SECONDS)
                if (!finished) {
                    proc.destroyForcibly()
                    return false
                }
                proc.exitValue() == 0 && output.contains("uid=0")
            } catch (_: Throwable) {
                false
            }
        }
    }

    private var serverSocket: LocalServerSocket? = null
    private var clientSocket: LocalSocket? = null
    private var daemonProcess: Process? = null
    private var readerJob: Job? = null

    @Volatile
    var isRunning: Boolean = false
        private set

    fun start(): Boolean {
        stop()

        val token = BifrostCrypto.toHexLower(BifrostCrypto.randomBytes(16))
        try {
            grantAppOpsBestEffort()
            val server = LocalServerSocket(PrivilegedClipboardMain.SOCKET_NAME)
            serverSocket = server

            val cmd = buildString {
                append("APK=$(pm path com.bifrost.app | head -n 1 | cut -d: -f2); ")
                append("exec env CLASSPATH=\"\$APK\" app_process /system/bin ")
                append("com.bifrost.app.clipboard.PrivilegedClipboardMain ")
                append(token)
            }
            val proc = ProcessBuilder("su", "-c", cmd)
                .redirectErrorStream(false)
                .start()
            daemonProcess = proc
            isRunning = true

            readerJob = scope.launch(Dispatchers.IO) {
                try {
                    val client = server.accept()
                    clientSocket = client
                    BufferedReader(InputStreamReader(client.inputStream, Charsets.UTF_8)).use { reader ->
                        while (isActive) {
                            val line = reader.readLine() ?: break
                            handleLine(line, token)
                        }
                    }
                } catch (t: Throwable) {
                    if (isRunning) {
                        Log.w(TAG, "Root clipboard socket loop ended: ${t.message}")
                    }
                } finally {
                    isRunning = false
                }
            }
            return true
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to start RootClipboardBridge", t)
            stop()
            return false
        }
    }

    fun stop() {
        isRunning = false
        readerJob?.cancel()
        readerJob = null
        runCatching { clientSocket?.close() }
        clientSocket = null
        runCatching { serverSocket?.close() }
        serverSocket = null
        runCatching { daemonProcess?.destroy() }
        runCatching {
            if (daemonProcess?.waitFor(1, TimeUnit.SECONDS) == false) {
                daemonProcess?.destroyForcibly()
            }
        }
        daemonProcess = null
    }

    private fun grantAppOpsBestEffort() {
        runCatching {
            val p = ProcessBuilder(
                "su",
                "-c",
                "cmd appops set com.bifrost.app READ_CLIPBOARD allow",
            ).redirectErrorStream(true).start()
            p.waitFor(3, TimeUnit.SECONDS)
        }
    }

    private fun handleLine(line: String, expectedToken: String) {
        try {
            val obj = JSONObject(line)
            if (obj.optString("token") != expectedToken) {
                Log.w(TAG, "Ignoring privileged clipboard message with invalid token")
                return
            }
            when (obj.optString("event")) {
                "status" -> {
                    Log.i(TAG, "Privileged clipboard daemon status: ${obj.optString("status")}")
                }
                "clip" -> {
                    val mimeStr = obj.optString("mime_type")
                    val b64 = obj.optString("data_b64")
                    if (b64.isBlank()) return
                    val raw = Base64.getDecoder().decode(b64)
                    if (mimeStr.equals(ClipboardMime.PLAIN_TEXT.mimeType, ignoreCase = true)) {
                        onLocalClipCaptured(ClipboardMime.PLAIN_TEXT, raw, null)
                    } else if (mimeStr.startsWith("image/", ignoreCase = true)) {
                        decodeAndEmitPng(raw)
                    }
                }
                "clip_uri" -> {
                    val uriStr = obj.optString("uri")
                    if (uriStr.isBlank()) return
                    val uri = Uri.parse(uriStr)
                    context.contentResolver.openInputStream(uri)?.use { stream ->
                        val bitmap = BitmapFactory.decodeStream(stream) ?: return@use
                        try {
                            val alias = computeBitmapRgbaHash(bitmap)
                            val pngBytes = ByteArrayOutputStream().use { baos ->
                                bitmap.compress(Bitmap.CompressFormat.PNG, 100, baos)
                                baos.toByteArray()
                            }
                            if (pngBytes.isNotEmpty() && pngBytes.size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
                                onLocalClipCaptured(ClipboardMime.IMAGE_PNG, pngBytes, alias)
                            }
                        } finally {
                            bitmap.recycle()
                        }
                    }
                }
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to parse privileged clipboard event: ${t.message}")
        }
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
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, baos)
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

internal fun isPngHeader(bytes: ByteArray): Boolean {
    if (bytes.size < 8) return false
    return bytes[0] == 0x89.toByte() &&
        bytes[1] == 0x50.toByte() &&
        bytes[2] == 0x4E.toByte() &&
        bytes[3] == 0x47.toByte() &&
        bytes[4] == 0x0D.toByte() &&
        bytes[5] == 0x0A.toByte() &&
        bytes[6] == 0x1A.toByte() &&
        bytes[7] == 0x0A.toByte()
}

internal fun computeBitmapRgbaHash(bitmap: Bitmap): String {
    val argbBitmap = if (bitmap.config == Bitmap.Config.ARGB_8888) {
        bitmap
    } else {
        bitmap.copy(Bitmap.Config.ARGB_8888, false)
    }
    try {
        val w = argbBitmap.width
        val h = argbBitmap.height
        val buf = ByteBuffer.allocate(w * h * 4)
        argbBitmap.copyPixelsToBuffer(buf)
        return ClipboardTracker.computeRgbaPixelHash(w, h, buf.array())
    } finally {
        if (argbBitmap !== bitmap) {
            argbBitmap.recycle()
        }
    }
}
