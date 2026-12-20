package com.bifrost.app.clipboard

import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.PacketPayload
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.util.Base64

enum class ClipboardMime(val mimeType: String) {
    PLAIN_TEXT("text/plain"),
    IMAGE_PNG("image/png");

    companion object {
        fun fromMime(mime: String): ClipboardMime? = entries.firstOrNull {
            it.mimeType.equals(mime, ignoreCase = true)
        }
    }
}

data class ClipboardPayload(
    val mime: ClipboardMime,
    val bytes: ByteArray,
    val sha256Hex: String,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ClipboardPayload) return false
        return mime == other.mime &&
            bytes.contentEquals(other.bytes) &&
            sha256Hex == other.sha256Hex
    }

    override fun hashCode(): Int {
        var result = mime.hashCode()
        result = 31 * result + bytes.contentHashCode()
        result = 31 * result + sha256Hex.hashCode()
        return result
    }
}

data class ClipboardStateEntry(
    val sha256: String,
    val lamportTs: Long,
    val originId: String,
)

class ClipboardValidationException(message: String) : Exception(message)

/**
 * Exact implementation of docs/PROTOCOL.md Section 6 (v2):
 * - SHA-256 deduplication + 5s suppression TTL
 * - Decoded RGBA8 pixel alias hashing (prevents OS PNG re-compression loops)
 * - Deterministic (lamportTs, originId) total ordering
 * - Default 16 MiB payload cap (configurable up to 32 MiB)
 * - Cached `currentPayload` for `state_sync_request` reconciliation
 */
class ClipboardTracker(
    private val localDeviceId: String,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    maxBytes: Int = BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES,
) {
    private val lock = Any()
    private var maxClipboardBytes: Int = maxBytes.coerceIn(1, BifrostConstants.MAX_CLIPBOARD_BYTES)
    private var lamportClock: Long = 0L
    private var currentState: ClipboardStateEntry? = null
    private var currentPayload: ClipboardPayload? = null
    private val recentHashes = ArrayDeque<Pair<String, Long>>()
    private val aliasHashes = ArrayDeque<Pair<String, Long>>()

    companion object {
        const val SUPPRESSION_TTL_MS: Long = 5_000L

        fun computeRgbaPixelHash(width: Int, height: Int, rgba8: ByteArray): String {
            val digest = MessageDigest.getInstance("SHA-256")
            val dims = ByteBuffer.allocate(8)
                .putInt(width)
                .putInt(height)
                .array()
            digest.update(dims)
            digest.update(rgba8)
            return BifrostCrypto.toHexLower(digest.digest())
        }

        private fun isRemoteNewer(
            remoteTs: Long,
            remoteOriginId: String,
            current: ClipboardStateEntry?,
        ): Boolean {
            if (current == null) return true
            val tsCmp = java.lang.Long.compareUnsigned(remoteTs, current.lamportTs)
            return if (tsCmp != 0) {
                tsCmp > 0
            } else {
                remoteOriginId > current.originId
            }
        }
    }

    fun maxBytes(): Int = synchronized(lock) { maxClipboardBytes }

    fun setMaxBytes(newMaxBytes: Int) = synchronized(lock) {
        maxClipboardBytes = newMaxBytes.coerceIn(1, BifrostConstants.MAX_CLIPBOARD_BYTES)
    }

    fun currentLamport(): Long = synchronized(lock) { lamportClock }

    fun currentState(): ClipboardStateEntry? = synchronized(lock) { currentState }

    fun currentPayload(): ClipboardPayload? = synchronized(lock) { currentPayload }

    fun buildCurrentClipboardUpdate(): Pair<Long, PacketPayload.ClipboardUpdate>? = synchronized(lock) {
        val state = currentState ?: return null
        val payload = currentPayload ?: return null
        state.lamportTs to PacketPayload.ClipboardUpdate(
            mimeType = payload.mime.mimeType,
            sha256 = payload.sha256Hex,
            byteLen = payload.bytes.size,
            dataB64 = Base64.getEncoder().encodeToString(payload.bytes),
        )
    }

    fun tickLamport(): Long = synchronized(lock) {
        lamportClock += 1L
        lamportClock
    }

    fun observeRemoteLamport(remoteTs: Long): Long = synchronized(lock) {
        val maxVal = if (java.lang.Long.compareUnsigned(lamportClock, remoteTs) >= 0) {
            lamportClock
        } else {
            remoteTs
        }
        lamportClock = maxVal + 1L
        lamportClock
    }

    fun registerOsPixelAlias(aliasSha256Hex: String) = synchronized(lock) {
        val now = clockMs()
        pruneExpiredLocked(now)
        aliasHashes.addLast(aliasSha256Hex.lowercase() to now)
    }

    fun onLocalChange(
        mime: ClipboardMime,
        rawBytes: ByteArray,
        pixelAliasHash: String? = null,
    ): Pair<Long, PacketPayload.ClipboardUpdate>? = synchronized(lock) {
        if (rawBytes.isEmpty() || rawBytes.size > maxClipboardBytes) {
            return null
        }

        val now = clockMs()
        pruneExpiredLocked(now)

        val hash = BifrostCrypto.sha256Hex(rawBytes)
        val normalizedAlias = pixelAliasHash?.lowercase()

        if (currentState?.sha256 == hash) {
            return null
        }
        if (recentHashes.any { it.first == hash }) {
            return null
        }
        if (normalizedAlias != null && aliasHashes.any { it.first == normalizedAlias }) {
            return null
        }

        lamportClock += 1L
        val copied = rawBytes.copyOf()
        currentState = ClipboardStateEntry(
            sha256 = hash,
            lamportTs = lamportClock,
            originId = localDeviceId,
        )
        currentPayload = ClipboardPayload(
            mime = mime,
            bytes = copied,
            sha256Hex = hash,
        )

        val encoded = Base64.getEncoder().encodeToString(copied)
        return lamportClock to PacketPayload.ClipboardUpdate(
            mimeType = mime.mimeType,
            sha256 = hash,
            byteLen = copied.size,
            dataB64 = encoded,
        )
    }

    fun onRemoteUpdate(
        originId: String,
        remoteLamportTs: Long,
        payload: PacketPayload.ClipboardUpdate,
    ): ClipboardPayload? = synchronized(lock) {
        if (originId == localDeviceId) {
            return null
        }

        val mime = ClipboardMime.fromMime(payload.mimeType)
            ?: throw ClipboardValidationException("Unsupported clipboard MIME type: ${payload.mimeType}")

        if (payload.byteLen <= 0 || payload.byteLen > maxClipboardBytes) {
            throw ClipboardValidationException(
                "Clipboard byte_len out of bounds: ${payload.byteLen} (max=$maxClipboardBytes)"
            )
        }

        val decoded = try {
            Base64.getDecoder().decode(payload.dataB64)
        } catch (e: IllegalArgumentException) {
            throw ClipboardValidationException("Invalid Base64 in clipboard_update")
        }

        if (decoded.size != payload.byteLen) {
            throw ClipboardValidationException(
                "Decoded length ${decoded.size} != declared byte_len ${payload.byteLen}"
            )
        }

        val normalizedExpectedHash = payload.sha256.lowercase()
        val actualHash = BifrostCrypto.sha256Hex(decoded)
        if (actualHash != normalizedExpectedHash) {
            throw ClipboardValidationException(
                "Clipboard SHA-256 mismatch: expected=$normalizedExpectedHash actual=$actualHash"
            )
        }

        // Always advance local Lamport clock on valid remote clipboard update.
        val maxVal = if (java.lang.Long.compareUnsigned(lamportClock, remoteLamportTs) >= 0) {
            lamportClock
        } else {
            remoteLamportTs
        }
        lamportClock = maxVal + 1L

        val now = clockMs()
        pruneExpiredLocked(now)

        val remoteWins = isRemoteNewer(remoteLamportTs, originId, currentState)

        if (currentState?.sha256 == actualHash) {
            if (remoteWins) {
                currentState = ClipboardStateEntry(
                    sha256 = actualHash,
                    lamportTs = remoteLamportTs,
                    originId = originId,
                )
            }
            return null
        }

        if (!remoteWins) {
            return null
        }

        val clipPayload = ClipboardPayload(
            mime = mime,
            bytes = decoded,
            sha256Hex = actualHash,
        )
        recentHashes.addLast(actualHash to now)
        currentState = ClipboardStateEntry(
            sha256 = actualHash,
            lamportTs = remoteLamportTs,
            originId = originId,
        )
        currentPayload = clipPayload

        return clipPayload
    }

    private fun pruneExpiredLocked(nowMs: Long) {
        while (recentHashes.isNotEmpty() && nowMs - recentHashes.first().second >= SUPPRESSION_TTL_MS) {
            recentHashes.removeFirst()
        }
        while (aliasHashes.isNotEmpty() && nowMs - aliasHashes.first().second >= SUPPRESSION_TTL_MS) {
            aliasHashes.removeFirst()
        }
    }
}
