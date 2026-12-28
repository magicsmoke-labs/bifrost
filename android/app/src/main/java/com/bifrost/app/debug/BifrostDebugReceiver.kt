package com.bifrost.app.debug

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.util.Log
import com.bifrost.app.BuildConfig
import com.bifrost.app.nfc.NfcTapManager
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.util.Base64

/**
 * Debug-only E2E automation receiver (`if (!BuildConfig.DEBUG) return`).
 * Enables deterministic ADB end-to-end testing of pairing, clipboard (text + PNG),
 * chunked file transfer, forced reconnect, and JSON state inspection (`files/e2e_state.json`).
 */
class BifrostDebugReceiver : BroadcastReceiver() {
    companion object {
        private const val TAG = "BifrostDebugReceiver"

        const val ACTION_DEBUG_CONFIGURE = "com.bifrost.app.DEBUG_CONFIGURE"
        const val ACTION_DEBUG_PUSH_CLIPBOARD_TEXT = "com.bifrost.app.DEBUG_PUSH_CLIPBOARD_TEXT"
        const val ACTION_DEBUG_PUSH_CLIPBOARD_PNG = "com.bifrost.app.DEBUG_PUSH_CLIPBOARD_PNG"
        const val ACTION_DEBUG_SEND_FILE = "com.bifrost.app.DEBUG_SEND_FILE"
        const val ACTION_DEBUG_DROP_CONNECTION = "com.bifrost.app.DEBUG_DROP_CONNECTION"
        const val ACTION_DEBUG_DUMP_STATE = "com.bifrost.app.DEBUG_DUMP_STATE"
        const val ACTION_DEBUG_WIFI_DIRECT = "com.bifrost.app.DEBUG_WIFI_DIRECT"
        const val ACTION_DEBUG_NFC_TAP = "com.bifrost.app.DEBUG_NFC_TAP"

        private val debugScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }

    override fun onReceive(context: Context, intent: Intent?) {
        if (!BuildConfig.DEBUG) return
        val action = intent?.action ?: return
        val appContext = context.applicationContext
        BifrostRepository.init(appContext)

        when (action) {
            ACTION_DEBUG_CONFIGURE -> {
                val pendingResult = goAsync()
                val pairingKey = intent.getStringExtra("pairing_key").orEmpty()
                val endpointUrl = intent.getStringExtra("endpoint_url").orEmpty()
                val deviceName = intent.getStringExtra("device_name").orEmpty().ifBlank { "Android E2E" }
                val deviceId = intent.getStringExtra("device_id")

                debugScope.launch {
                    try {
                        val endpoints = endpointUrl.split(',')
                            .map { it.trim() }
                            .filter { it.isNotBlank() }
                        BifrostRepository.savePairingSettings(
                            context = appContext,
                            deviceName = deviceName,
                            endpoints = endpoints,
                            pairingKey = pairingKey,
                            explicitDeviceId = deviceId,
                        )
                        BifrostRepository.dumpE2eStateToFile(appContext)
                        BifrostForegroundService.reconnect(appContext)
                        Log.i(TAG, "DEBUG_CONFIGURE applied (${endpoints.size} endpoint(s))")
                    } catch (t: Throwable) {
                        Log.e(TAG, "DEBUG_CONFIGURE failed: ${t.message}", t)
                    } finally {
                        pendingResult.finish()
                    }
                }
            }
            ACTION_DEBUG_PUSH_CLIPBOARD_TEXT -> {
                val text = intent.getStringExtra("text").orEmpty()
                if (text.isNotEmpty()) {
                    BifrostForegroundService.pushSharedText(appContext, text)
                }
            }
            ACTION_DEBUG_PUSH_CLIPBOARD_PNG -> {
                val pngB64 = intent.getStringExtra("png_b64")
                val pngBytes = if (!pngB64.isNullOrBlank()) {
                    runCatching { Base64.getDecoder().decode(pngB64) }.getOrNull()
                } else {
                    generateDeterministicPng32x32()
                }
                if (pngBytes != null && pngBytes.isNotEmpty()) {
                    BifrostForegroundService.pushExplicitPng(appContext, pngBytes)
                }
            }
            ACTION_DEBUG_SEND_FILE -> {
                val pendingResult = goAsync()
                val fileName = intent.getStringExtra("file_name")?.takeIf { it.isNotBlank() }
                    ?: "e2e_payload.bin"
                val sizeBytes = intent.getIntExtra("size_bytes", 131_072).coerceIn(1, 32 * 1024 * 1024)
                val seed = intent.getIntExtra("seed", 42)
                val targetId = intent.getStringExtra("target_id")?.takeIf { it.isNotBlank() }

                debugScope.launch {
                    try {
                        val dir = File(appContext.cacheDir, "debug_e2e").apply { mkdirs() }
                        val file = File(dir, fileName)
                        writeDeterministicFile(file, sizeBytes, seed)
                        BifrostForegroundService.sendLocalFileForDebug(
                            context = appContext,
                            filePath = file.absolutePath,
                            fileName = fileName,
                            targetDeviceId = targetId,
                        )
                    } catch (t: Throwable) {
                        Log.e(TAG, "DEBUG_SEND_FILE failed: ${t.message}", t)
                    } finally {
                        pendingResult.finish()
                    }
                }
            }
            ACTION_DEBUG_DROP_CONNECTION -> {
                BifrostForegroundService.dropConnectionForDebug(appContext)
            }
            ACTION_DEBUG_DUMP_STATE -> {
                BifrostRepository.dumpE2eStateToFile(appContext)
            }
            ACTION_DEBUG_WIFI_DIRECT -> {
                when (intent.getStringExtra("mode")?.lowercase()) {
                    "connect" -> BifrostForegroundService.connectWifiDirect(appContext)
                    "host" -> BifrostForegroundService.hostWifiDirectGroup(appContext)
                    "disconnect" -> BifrostForegroundService.disconnectWifiDirect(appContext)
                }
            }
            ACTION_DEBUG_NFC_TAP -> {
                val stageText = intent.getStringExtra("stage_text")
                if (!stageText.isNullOrBlank()) {
                    NfcTapManager.stageText(stageText)
                }
                val tapUri = intent.getStringExtra("tap_uri")
                if (!tapUri.isNullOrBlank()) {
                    NfcTapManager.onUriIntentDiscovered(appContext, tapUri)
                }
            }
        }
    }

    private fun generateDeterministicPng32x32(): ByteArray {
        val bmp = Bitmap.createBitmap(32, 32, Bitmap.Config.ARGB_8888)
        try {
            for (y in 0 until 32) {
                for (x in 0 until 32) {
                    val r = (x * 8) and 0xFF
                    val g = (y * 8) and 0xFF
                    val b = ((x + y) * 4) and 0xFF
                    bmp.setPixel(x, y, Color.argb(255, r, g, b))
                }
            }
            return ByteArrayOutputStream().use { baos ->
                bmp.compress(Bitmap.CompressFormat.PNG, 100, baos)
                baos.toByteArray()
            }
        } finally {
            bmp.recycle()
        }
    }

    private fun writeDeterministicFile(file: File, sizeBytes: Int, seed: Int) {
        var state = seed.toLong() and 0xFFFF_FFFFL
        if (state == 0L) state = 0x9E37_79B9L
        val chunk = ByteArray(65_536)
        var remaining = sizeBytes
        FileOutputStream(file).use { out ->
            while (remaining > 0) {
                val n = minOf(remaining, chunk.size)
                for (i in 0 until n) {
                    state = (state * 6364136223846793005L + 1442695040888963407L)
                    chunk[i] = (state ushr 24).toByte()
                }
                out.write(chunk, 0, n)
                remaining -= n
            }
        }
    }
}
