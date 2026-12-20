package com.bifrost.app.clipboard

import android.content.ContentUris
import android.content.Context
import android.database.ContentObserver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.util.Log
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream

/**
 * Watches `MediaStore.Images.Media.EXTERNAL_CONTENT_URI` for finalized screenshots
 * (e.g., HyperOS/MIUI `DCIM/Screenshots` & AOSP `Pictures/Screenshots`), ignoring
 * `IS_PENDING == 1` writes, converts to PNG (up to 16 MiB), deduplicates via SHA-256,
 * and pushes to paired desktops automatically.
 */
class ScreenshotObserver(
    private val context: Context,
    private val scope: CoroutineScope,
    private val onScreenshotCaptured: (pngBytes: ByteArray, pixelAliasHash: String?) -> Unit,
) {
    companion object {
        private const val TAG = "ScreenshotObserver"
        private const val MAX_SEEN_HASHES = 64
    }

    private val handler = Handler(Looper.getMainLooper())
    private val seenLock = Any()
    private val seenHashes = LinkedHashSet<String>()
    private val seenMediaIds = LinkedHashSet<Long>()

    @Volatile
    private var startedAtEpochSec: Long = 0L

    @Volatile
    private var registered: Boolean = false

    private val observer = object : ContentObserver(handler) {
        override fun onChange(selfChange: Boolean, uri: Uri?) {
            super.onChange(selfChange, uri)
            scope.launch(Dispatchers.IO) {
                scanLatestScreenshots()
            }
        }
    }

    fun start() {
        if (registered) return
        startedAtEpochSec = System.currentTimeMillis() / 1000L
        runCatching {
            context.contentResolver.registerContentObserver(
                MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                true,
                observer,
            )
            registered = true
            Log.i(TAG, "ScreenshotObserver registered")
        }.onFailure {
            Log.w(TAG, "Failed to register ScreenshotObserver: ${it.message}")
        }
    }

    fun stop() {
        if (!registered) return
        runCatching {
            context.contentResolver.unregisterContentObserver(observer)
        }
        registered = false
    }

    private fun scanLatestScreenshots() {
        val projection = buildList {
            add(MediaStore.Images.Media._ID)
            add(MediaStore.Images.Media.DATE_ADDED)
            add(MediaStore.Images.Media.DISPLAY_NAME)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                add(MediaStore.Images.Media.RELATIVE_PATH)
                add(MediaStore.Images.Media.IS_PENDING)
            }
            @Suppress("DEPRECATION")
            add(MediaStore.Images.Media.DATA)
        }.toTypedArray()

        val minDateSec = (startedAtEpochSec - 2L).coerceAtLeast(0L)
        val selection = "${MediaStore.Images.Media.DATE_ADDED} >= ?"
        val selectionArgs = arrayOf(minDateSec.toString())
        val sortOrder = "${MediaStore.Images.Media.DATE_ADDED} DESC"

        try {
            context.contentResolver.query(
                MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                projection,
                selection,
                selectionArgs,
                sortOrder,
            )?.use { cursor ->
                val idCol = cursor.getColumnIndex(MediaStore.Images.Media._ID)
                val nameCol = cursor.getColumnIndex(MediaStore.Images.Media.DISPLAY_NAME)
                val relCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    cursor.getColumnIndex(MediaStore.Images.Media.RELATIVE_PATH)
                } else -1
                val pendingCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    cursor.getColumnIndex(MediaStore.Images.Media.IS_PENDING)
                } else -1
                @Suppress("DEPRECATION")
                val dataCol = cursor.getColumnIndex(MediaStore.Images.Media.DATA)

                var checked = 0
                while (cursor.moveToNext() && checked < 5) {
                    checked++
                    if (idCol < 0) continue
                    val id = cursor.getLong(idCol)
                    if (pendingCol >= 0 && cursor.getInt(pendingCol) != 0) {
                        // Still being written by system screenshot service
                        continue
                    }

                    val relPath = if (relCol >= 0) cursor.getString(relCol).orEmpty() else ""
                    val dataPath = if (dataCol >= 0) cursor.getString(dataCol).orEmpty() else ""
                    val displayName = if (nameCol >= 0) cursor.getString(nameCol).orEmpty() else ""

                    val isScreenshot = relPath.contains("screenshots", ignoreCase = true) ||
                        dataPath.contains("screenshots", ignoreCase = true) ||
                        displayName.startsWith("Screenshot", ignoreCase = true)
                    if (!isScreenshot) continue

                    val alreadyProcessed = synchronized(seenLock) { !seenMediaIds.add(id) }
                    if (alreadyProcessed) continue
                    trimSetLocked(seenMediaIds)

                    val contentUri = ContentUris.withAppendedId(
                        MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                        id,
                    )
                    processScreenshotUri(contentUri)
                }
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Screenshot scan skipped: ${t.message}")
        }
    }

    private fun processScreenshotUri(uri: Uri) {
        try {
            val bitmap = context.contentResolver.openInputStream(uri)?.use { stream ->
                BitmapFactory.decodeStream(stream)
            } ?: return

            try {
                val alias = computeBitmapRgbaHash(bitmap)
                val pngBytes = ByteArrayOutputStream().use { baos ->
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, baos)
                    baos.toByteArray()
                }
                if (pngBytes.isEmpty() || pngBytes.size > BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
                    Log.w(TAG, "Screenshot PNG too large (${pngBytes.size} B), skipping")
                    return
                }
                val sha = BifrostCrypto.sha256Hex(pngBytes)
                val isNew = synchronized(seenLock) {
                    val added = seenHashes.add(sha)
                    trimSetLocked(seenHashes)
                    added
                }
                if (!isNew) return

                Log.i(TAG, "Auto-syncing screenshot (${pngBytes.size} B)")
                onScreenshotCaptured(pngBytes, alias)
            } finally {
                bitmap.recycle()
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to read screenshot $uri: ${t.message}")
        }
    }

    private fun <T> trimSetLocked(set: LinkedHashSet<T>) {
        synchronized(seenLock) {
            while (set.size > MAX_SEEN_HASHES) {
                val first = set.iterator().next()
                set.remove(first)
            }
        }
    }
}
