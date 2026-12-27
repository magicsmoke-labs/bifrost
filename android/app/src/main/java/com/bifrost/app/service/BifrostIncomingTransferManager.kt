package com.bifrost.app.service

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.FileChunkFrame
import com.bifrost.app.protocol.PacketPayload
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.security.MessageDigest

data class CompletedIncomingFile(
    val transferId: String,
    val originId: String,
    val fileName: String,
    val mimeType: String,
    val totalBytes: Long,
    val sha256Hex: String,
    val displayLocation: String,
    val contentUri: Uri?,
)

/**
 * Streaming O(chunk_size) incoming file receiver.
 *
 * Writes chunks to `<stagingDir>/<sanitized>.<transferId>.bifrost.part`, verifies per-chunk
 * SHA-256 and full-file SHA-256 on `file_complete`, and atomically publishes the verified file
 * into `Downloads/Bifrost` (via MediaStore on Android 10+ and direct rename on Android 8-9).
 */
class BifrostIncomingTransferManager(
    private val context: Context,
    private val maxFileBytes: Long = 2L * 1024L * 1024L * 1024L, // 2 GiB safety limit
) {
    private class ActiveTransfer(
        val transferId: String,
        val originId: String,
        val sanitizedName: String,
        val mimeType: String,
        val totalBytes: Long,
        val chunkSize: Int,
        val totalChunks: Long,
        val expectedFileSha256: String,
        val partFile: File,
        val output: BufferedOutputStream,
        val fullHasher: MessageDigest,
        var receivedChunks: Long = 0L,
        var receivedBytes: Long = 0L,
    )

    private val lock = Any()
    private val active = HashMap<String, ActiveTransfer>()

    companion object {
        fun sanitizeFilename(raw: String, fallbackId: String): String {
            val base = raw.substringAfterLast('/').substringAfterLast('\\').trim()
            val cleaned = buildString {
                for (ch in base) {
                    if (ch.code < 32 || ch in "<>:\"/\\|?*") {
                        append('_')
                    } else {
                        append(ch)
                    }
                }
            }.trim('.', ' ')
            return if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") {
                "bifrost_${fallbackId.take(8)}.bin"
            } else {
                cleaned.take(180)
            }
        }
    }

    fun handleOffer(originId: String, offer: PacketPayload.FileOffer): TransferProgressState {
        if (offer.totalBytes < 0 || offer.totalBytes > maxFileBytes) {
            throw IllegalArgumentException("File too large: ${offer.totalBytes} bytes")
        }
        if (offer.chunkSize <= 0 || offer.chunkSize > BifrostConstants.MAX_CHUNK_SIZE) {
            throw IllegalArgumentException("Invalid chunk_size: ${offer.chunkSize}")
        }
        val expectedChunks = if (offer.totalBytes == 0L) {
            0L
        } else {
            (offer.totalBytes + offer.chunkSize - 1L) / offer.chunkSize.toLong()
        }
        if (offer.totalChunks != expectedChunks) {
            throw IllegalArgumentException(
                "Invalid total_chunks: ${offer.totalChunks} != expected $expectedChunks"
            )
        }

        val sanitized = sanitizeFilename(offer.fileName, offer.transferId)
        val stagingDir = resolveStagingDir()
        stagingDir.mkdirs()
        val partFile = File(stagingDir, "$sanitized.${offer.transferId}.bifrost.part")

        synchronized(lock) {
            active.remove(offer.transferId)?.let { cleanupTransferLocked(it) }
            val out = BufferedOutputStream(FileOutputStream(partFile), maxOf(offer.chunkSize, 512 * 1024))
            active[offer.transferId] = ActiveTransfer(
                transferId = offer.transferId,
                originId = originId,
                sanitizedName = sanitized,
                mimeType = resolveMimeType(offer.mimeType, sanitized),
                totalBytes = offer.totalBytes,
                chunkSize = offer.chunkSize,
                totalChunks = offer.totalChunks,
                expectedFileSha256 = offer.fileSha256.lowercase(),
                partFile = partFile,
                output = out,
                fullHasher = MessageDigest.getInstance("SHA-256"),
            )
        }

        return TransferProgressState(
            transferId = offer.transferId,
            fileName = sanitized,
            direction = "receiving",
            transferredBytes = 0L,
            totalBytes = offer.totalBytes,
        )
    }

    fun handleChunk(chunk: FileChunkFrame): TransferProgressState = synchronized(lock) {
        val transferId = chunk.transferId.toString()
        val state = active[transferId]
            ?: throw IllegalStateException("Unknown transfer_id: $transferId")

        try {
            if (chunk.chunkIndex != state.receivedChunks) {
                throw IllegalArgumentException(
                    "Out-of-order chunk: expected ${state.receivedChunks}, got ${chunk.chunkIndex}"
                )
            }
            if (chunk.data.size > state.chunkSize) {
                throw IllegalArgumentException("Chunk size ${chunk.data.size} > ${state.chunkSize}")
            }
            val actualChunkSha = BifrostCrypto.sha256(chunk.data)
            if (!MessageDigest.isEqual(actualChunkSha, chunk.chunkSha256)) {
                throw IllegalArgumentException("Chunk SHA-256 mismatch at index ${chunk.chunkIndex}")
            }
            val nextBytes = state.receivedBytes + chunk.data.size.toLong()
            if (nextBytes > state.totalBytes) {
                throw IllegalArgumentException("Received bytes exceed offered total_bytes")
            }

            state.output.write(chunk.data)
            state.fullHasher.update(chunk.data)
            state.receivedChunks += 1L
            state.receivedBytes = nextBytes

            TransferProgressState(
                transferId = transferId,
                fileName = state.sanitizedName,
                direction = "receiving",
                transferredBytes = state.receivedBytes,
                totalBytes = state.totalBytes,
            )
        } catch (t: Throwable) {
            active.remove(transferId)
            cleanupTransferLocked(state)
            throw t
        }
    }

    fun handleComplete(transferId: String): Pair<CompletedIncomingFile, String> {
        val state = synchronized(lock) {
            active.remove(transferId)
                ?: throw IllegalStateException("Unknown transfer_id: $transferId")
        }

        try {
            state.output.flush()
            state.output.close()

            if (state.receivedChunks != state.totalChunks || state.receivedBytes != state.totalBytes) {
                state.partFile.delete()
                throw IllegalStateException(
                    "Incomplete transfer: chunks=${state.receivedChunks}/${state.totalChunks}, " +
                        "bytes=${state.receivedBytes}/${state.totalBytes}"
                )
            }

            val actualFullHash = BifrostCrypto.toHexLower(state.fullHasher.digest())
            if (actualFullHash != state.expectedFileSha256) {
                state.partFile.delete()
                throw IllegalStateException(
                    "Full file SHA-256 mismatch: expected=${state.expectedFileSha256}, actual=$actualFullHash"
                )
            }

            val (finalLocation, contentUri) = publishToDownloadsBifrost(state)
            val completed = CompletedIncomingFile(
                transferId = state.transferId,
                originId = state.originId,
                fileName = state.sanitizedName,
                mimeType = state.mimeType,
                totalBytes = state.totalBytes,
                sha256Hex = actualFullHash,
                displayLocation = finalLocation,
                contentUri = contentUri,
            )
            return completed to state.originId
        } catch (t: Throwable) {
            runCatching { state.output.close() }
            state.partFile.delete()
            throw t
        }
    }

    fun handleCancel(transferId: String) {
        synchronized(lock) {
            active.remove(transferId)?.let { cleanupTransferLocked(it) }
        }
    }

    fun cancelAll() {
        synchronized(lock) {
            active.values.forEach { cleanupTransferLocked(it) }
            active.clear()
        }
    }

    fun originForTransfer(transferId: String): String? = synchronized(lock) {
        active[transferId]?.originId
    }

    private fun cleanupTransferLocked(state: ActiveTransfer) {
        runCatching { state.output.close() }
        runCatching { state.partFile.delete() }
    }

    private fun resolveStagingDir(): File {
        val base = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
            ?: File(context.filesDir, "downloads")
        return File(base, "BifrostStaging")
    }

    private fun resolveMimeType(offeredMime: String, fileName: String): String {
        val trimmed = offeredMime.trim()
        if (trimmed.isNotEmpty() && !trimmed.equals("application/octet-stream", ignoreCase = true)) {
            return trimmed
        }
        val ext = fileName.substringAfterLast('.', "").lowercase()
        if (ext.isNotEmpty()) {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)?.let { return it }
        }
        return if (trimmed.isNotEmpty()) trimmed else "*/*"
    }

    private fun publishToDownloadsBifrost(state: ActiveTransfer): Pair<String, Uri?> {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            try {
                val resolver = context.contentResolver
                val values = ContentValues().apply {
                    put(MediaStore.Downloads.DISPLAY_NAME, state.sanitizedName)
                    put(MediaStore.Downloads.MIME_TYPE, state.mimeType)
                    put(
                        MediaStore.Downloads.RELATIVE_PATH,
                        "${Environment.DIRECTORY_DOWNLOADS}/Bifrost",
                    )
                    put(MediaStore.Downloads.IS_PENDING, 1)
                }
                val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                if (uri != null) {
                    try {
                        resolver.openOutputStream(uri)?.use { dst ->
                            FileInputStream(state.partFile).use { src ->
                                src.copyTo(dst, bufferSize = BifrostConstants.DEFAULT_CHUNK_SIZE)
                            }
                        } ?: throw IllegalStateException("Unable to open MediaStore output stream")

                        val doneValues = ContentValues().apply {
                            put(MediaStore.Downloads.IS_PENDING, 0)
                        }
                        resolver.update(uri, doneValues, null, null)
                        state.partFile.delete()
                        return "Downloads/Bifrost/${state.sanitizedName}" to uri
                    } catch (t: Throwable) {
                        runCatching { resolver.delete(uri, null, null) }
                        throw t
                    }
                }
            } catch (t: Throwable) {
                android.util.Log.w("BifrostTransfer", "MediaStore Downloads publish failed, using app Downloads dir: ${t.message}")
            }
        }

        @Suppress("DEPRECATION")
        val legacyDownloads = File(
            Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
            "Bifrost",
        )
        val targetDir = if (legacyDownloads.exists() || legacyDownloads.mkdirs()) {
            legacyDownloads
        } else {
            File(
                context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: context.filesDir,
                "Bifrost",
            ).apply { mkdirs() }
        }

        val finalFile = collisionFreeFile(targetDir, state.sanitizedName)
        if (!state.partFile.renameTo(finalFile)) {
            state.partFile.copyTo(finalFile, overwrite = true)
            state.partFile.delete()
        }
        val contentUri = runCatching {
            FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", finalFile)
        }.getOrNull()
        return finalFile.absolutePath to contentUri
    }

    private fun collisionFreeFile(dir: File, name: String): File {
        var candidate = File(dir, name)
        if (!candidate.exists()) return candidate

        val dotIdx = name.lastIndexOf('.')
        val stem = if (dotIdx > 0) name.substring(0, dotIdx) else name
        val ext = if (dotIdx > 0) name.substring(dotIdx) else ""
        var counter = 1
        while (candidate.exists()) {
            candidate = File(dir, "$stem ($counter)$ext")
            counter++
        }
        return candidate
    }
}
