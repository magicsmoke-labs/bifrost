package com.bifrost.app.clipboard

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.core.content.FileProvider
import com.bifrost.app.clipboard.xposed.LsposedStatus
import com.bifrost.app.protocol.PacketPayload
import com.bifrost.app.service.ClipboardModePreference
import com.bifrost.app.service.ClipboardModeStatus
import com.bifrost.app.shizuku.ShizukuHelper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * Coordinates Android 14/15/16 clipboard sync across all three modes:
 * 1. LSPosed hook (native background ClipboardManager listener)
 * 2. Privileged Root (su + app_process Binder listener over LocalSocket)
 * 3. Standard Non-Root Fallback (instant Desktop->Android writes, plus focus/tile/share/notif reads)
 *
 * v2 fixes `ClipData.Item.uri` (`content://` image URIs -> `ContentResolver.openInputStream`
 * -> `BitmapFactory.decodeStream` -> PNG bytes + RGBA8 pixel alias hash, up to 16 MiB).
 */
class ClipboardController(
    private val context: Context,
    private val scope: CoroutineScope,
    private val tracker: ClipboardTracker,
    private val onOutboundClipboard: (lamportTs: Long, payload: PacketPayload.ClipboardUpdate) -> Unit,
    private val onModeUpdated: (ClipboardModeStatus) -> Unit,
) {
    companion object {
        private const val TAG = "ClipboardController"
        const val MODE_LSPOSED = "lsposed_hook"
        const val MODE_SHIZUKU = "shizuku"
        const val MODE_PRIVILEGED_ROOT = "privileged_root"
        const val MODE_STANDARD_FALLBACK = "standard_fallback"
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private val clipboardManager =
        context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    private var rootBridge: RootClipboardBridge? = null
    private var shizukuBridge: ShizukuClipboardBridge? = null
    private var nativeListenerRegistered = false

    @Volatile
    var activeMode: String = MODE_STANDARD_FALLBACK
        private set

    private val nativeListener = ClipboardManager.OnPrimaryClipChangedListener {
        scope.launch(Dispatchers.IO) {
            captureCurrentClipboard()
        }
    }

    fun start(preference: ClipboardModePreference) {
        stop()
        scope.launch(Dispatchers.IO) {
            val lsposedActive = LsposedStatus.isLsposedActive()
            val shizukuStatus = ShizukuHelper.refreshStatus()
            val rootAvailable = RootClipboardBridge.probeRootAccess()

            val chosenMode = when (preference) {
                ClipboardModePreference.AUTO -> when {
                    lsposedActive -> MODE_LSPOSED
                    shizukuStatus.ready -> MODE_SHIZUKU
                    rootAvailable -> MODE_PRIVILEGED_ROOT
                    else -> MODE_STANDARD_FALLBACK
                }
                ClipboardModePreference.SHIZUKU -> {
                    if (shizukuStatus.ready) MODE_SHIZUKU else MODE_STANDARD_FALLBACK
                }
                ClipboardModePreference.PRIVILEGED_ROOT -> {
                    if (rootAvailable) MODE_PRIVILEGED_ROOT else MODE_STANDARD_FALLBACK
                }
                ClipboardModePreference.STANDARD_FALLBACK -> MODE_STANDARD_FALLBACK
            }

            activeMode = chosenMode
            when (chosenMode) {
                MODE_SHIZUKU -> {
                    val bridge = ShizukuClipboardBridge(context, scope) { mime, bytes, alias ->
                        processLocalCapture(mime, bytes, alias)
                    }
                    if (bridge.start()) {
                        shizukuBridge = bridge
                    } else {
                        activeMode = MODE_STANDARD_FALLBACK
                        registerNativeListenerOnMain()
                    }
                }
                MODE_PRIVILEGED_ROOT -> {
                    val bridge = RootClipboardBridge(context, scope) { mime, bytes, alias ->
                        processLocalCapture(mime, bytes, alias)
                    }
                    if (bridge.start()) {
                        rootBridge = bridge
                    } else {
                        activeMode = MODE_STANDARD_FALLBACK
                        registerNativeListenerOnMain()
                    }
                }
                MODE_LSPOSED, MODE_STANDARD_FALLBACK -> {
                    registerNativeListenerOnMain()
                }
            }

            onModeUpdated(
                ClipboardModeStatus(
                    activeMode = activeMode,
                    rootAvailable = rootAvailable,
                    lsposedActive = lsposedActive,
                    shizukuInstalled = shizukuStatus.installed,
                    shizukuRunning = shizukuStatus.binderAlive,
                    shizukuGranted = shizukuStatus.permissionGranted,
                )
            )
            Log.i(
                TAG,
                "ClipboardController started in mode=$activeMode (lsposed=$lsposedActive, shizuku=${shizukuStatus.ready}, root=$rootAvailable)"
            )
        }
    }

    fun stop() {
        shizukuBridge?.stop()
        shizukuBridge = null
        rootBridge?.stop()
        rootBridge = null
        mainHandler.post {
            if (nativeListenerRegistered) {
                runCatching { clipboardManager.removePrimaryClipChangedListener(nativeListener) }
                nativeListenerRegistered = false
            }
        }
    }

    private fun registerNativeListenerOnMain() {
        mainHandler.post {
            if (!nativeListenerRegistered) {
                runCatching {
                    clipboardManager.addPrimaryClipChangedListener(nativeListener)
                    nativeListenerRegistered = true
                }.onFailure {
                    Log.w(TAG, "Failed to register ClipboardManager listener: ${it.message}")
                }
            }
        }
    }

    /**
     * Reads the current Android primary clip immediately (used by focus trampoline,
     * Quick Settings Tile, MainActivity focus gain, and native listener).
     */
    fun captureCurrentClipboard(): Boolean {
        val clip = try {
            clipboardManager.primaryClip
        } catch (t: Throwable) {
            Log.w(TAG, "Unable to read primaryClip (background restriction): ${t.message}")
            null
        } ?: return false

        if (clip.itemCount <= 0) return false
        val item = clip.getItemAt(0) ?: return false

        val uri = item.uri
        if (uri != null) {
            val mime = resolveUriMime(clip, uri)
            if (mime == null || mime.startsWith("image/", ignoreCase = true) || uri.scheme == "content") {
                if (captureImageFromUri(uri)) {
                    return true
                }
            }
        }

        val text = item.coerceToText(context)?.toString()
        if (!text.isNullOrEmpty()) {
            return publishExplicitText(text)
        }
        return false
    }

    private fun resolveUriMime(clip: ClipData, uri: Uri): String? {
        val fromResolver = runCatching { context.contentResolver.getType(uri) }.getOrNull()
        if (!fromResolver.isNullOrBlank()) return fromResolver
        val desc = clip.description
        for (i in 0 until desc.mimeTypeCount) {
            val m = desc.getMimeType(i)
            if (m.startsWith("image/", ignoreCase = true)) return m
        }
        return if (desc.mimeTypeCount > 0) desc.getMimeType(0) else null
    }

    fun publishExplicitText(text: String): Boolean {
        val bytes = text.toByteArray(Charsets.UTF_8)
        return processLocalCapture(ClipboardMime.PLAIN_TEXT, bytes, null)
    }

    fun publishExplicitPng(pngBytes: ByteArray, precomputedAlias: String? = null): Boolean {
        if (pngBytes.isEmpty() || pngBytes.size > tracker.maxBytes()) return false
        val alias = precomputedAlias ?: runCatching {
            val bmp = BitmapFactory.decodeByteArray(pngBytes, 0, pngBytes.size)
            if (bmp != null) {
                try {
                    computeBitmapRgbaHash(bmp)
                } finally {
                    bmp.recycle()
                }
            } else {
                null
            }
        }.getOrNull()
        return processLocalCapture(ClipboardMime.IMAGE_PNG, pngBytes, alias)
    }

    fun captureImageFromUri(uri: Uri): Boolean {
        val maxBytes = tracker.maxBytes()
        return try {
            // Try decoding stream directly so content:// providers with unknown sizes work cleanly.
            val bitmap = context.contentResolver.openInputStream(uri)?.use { stream ->
                BitmapFactory.decodeStream(stream)
            } ?: return false

            try {
                val alias = computeBitmapRgbaHash(bitmap)
                val pngBytes = ByteArrayOutputStream().use { baos ->
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, baos)
                    baos.toByteArray()
                }
                if (pngBytes.isEmpty() || pngBytes.size > maxBytes) {
                    Log.w(TAG, "Captured image PNG size ${pngBytes.size} exceeds cap $maxBytes")
                    return false
                }
                processLocalCapture(ClipboardMime.IMAGE_PNG, pngBytes, alias)
            } finally {
                bitmap.recycle()
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to capture image from URI $uri: ${t.message}")
            false
        }
    }

    private fun processLocalCapture(
        mime: ClipboardMime,
        rawBytes: ByteArray,
        pixelAliasHash: String?,
    ): Boolean {
        val emission = tracker.onLocalChange(mime, rawBytes, pixelAliasHash) ?: return false
        onOutboundClipboard(emission.first, emission.second)
        return true
    }

    /**
     * Writes an incoming remote clipboard payload directly to Android's ClipboardManager.
     * Works reliably in background on Android 14/15/16 without root!
     */
    fun writeRemoteClipboard(payload: ClipboardPayload) {
        when (payload.mime) {
            ClipboardMime.PLAIN_TEXT -> {
                val text = payload.bytes.toString(Charsets.UTF_8)
                mainHandler.post {
                    runCatching {
                        clipboardManager.setPrimaryClip(ClipData.newPlainText("Bifrost", text))
                    }.onFailure {
                        Log.e(TAG, "Failed to set text primaryClip", it)
                    }
                }
            }
            ClipboardMime.IMAGE_PNG -> {
                scope.launch(Dispatchers.IO) {
                    try {
                        val bitmap = BitmapFactory.decodeByteArray(
                            payload.bytes,
                            0,
                            payload.bytes.size,
                        )
                        if (bitmap != null) {
                            try {
                                tracker.registerOsPixelAlias(computeBitmapRgbaHash(bitmap))
                            } finally {
                                bitmap.recycle()
                            }
                        }

                        val clipDir = File(context.cacheDir, "clipboard").apply { mkdirs() }
                        clipDir.listFiles()?.forEach { old ->
                            if (old.name.startsWith("clip_")) old.delete()
                        }
                        val outFile = File(clipDir, "clip_${payload.sha256Hex.take(16)}.png")
                        outFile.writeBytes(payload.bytes)

                        val contentUri = FileProvider.getUriForFile(
                            context,
                            "${context.packageName}.fileprovider",
                            outFile,
                        )

                        mainHandler.post {
                            runCatching {
                                val clip = ClipData.newUri(
                                    context.contentResolver,
                                    "Bifrost Image",
                                    contentUri,
                                )
                                clipboardManager.setPrimaryClip(clip)
                            }.onFailure {
                                Log.e(TAG, "Failed to set image primaryClip", it)
                            }
                        }
                    } catch (t: Throwable) {
                        Log.e(TAG, "Failed to write remote image clipboard", t)
                    }
                }
            }
        }
    }
}
