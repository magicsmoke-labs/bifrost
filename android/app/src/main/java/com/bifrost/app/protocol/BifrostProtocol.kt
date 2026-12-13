package com.bifrost.app.protocol

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.nio.ByteBuffer
import java.util.UUID

object BifrostConstants {
    const val PROTOCOL_VERSION: Int = 1
    const val DEFAULT_PORT: Int = 9477
    const val WS_PATH: String = "/v1/bifrost"
    const val FRAME_KIND_CONTROL: Byte = 0x01
    const val FRAME_KIND_FILE_CHUNK: Byte = 0x02
    const val DEFAULT_CHUNK_SIZE: Int = 65_536
    const val MAX_CHUNK_SIZE: Int = 262_144
    const val MAX_CLIPBOARD_BYTES: Int = 8 * 1024 * 1024
    const val MAX_FRAME_BYTES: Int = 16 * 1024 * 1024
    const val DEFAULT_MAX_HOPS: Int = 3
    const val HANDSHAKE_TIMEOUT_MS: Long = 10_000L

    const val CLOSE_AUTH_FAILED: Int = 4001
    const val CLOSE_PROTOCOL_VIOLATION: Int = 4002
    const val CLOSE_DUPLICATE_PEER: Int = 4003

    const val APP_VERSION: String = "1.0.0"
    const val PLATFORM_ANDROID: String = "android"
}

@OptIn(ExperimentalSerializationApi::class)
val BifrostJson: Json = Json {
    classDiscriminator = "type"
    encodeDefaults = true
    explicitNulls = true
    ignoreUnknownKeys = true
}

@Serializable
sealed interface HandshakeMessage {
    @Serializable
    @SerialName("hello")
    data class Hello(
        val version: Int = BifrostConstants.PROTOCOL_VERSION,
        @SerialName("client_device_id") val clientDeviceId: String,
        @SerialName("client_pub") val clientPub: String,
        @SerialName("client_nonce") val clientNonce: String,
    ) : HandshakeMessage

    @Serializable
    @SerialName("hello_ack")
    data class HelloAck(
        val version: Int = BifrostConstants.PROTOCOL_VERSION,
        @SerialName("server_device_id") val serverDeviceId: String,
        @SerialName("server_pub") val serverPub: String,
        @SerialName("server_nonce") val serverNonce: String,
        @SerialName("server_tag") val serverTag: String,
    ) : HandshakeMessage

    @Serializable
    @SerialName("auth_confirm")
    data class AuthConfirm(
        @SerialName("client_tag") val clientTag: String,
    ) : HandshakeMessage
}

@Serializable
data class PacketEnvelope(
    @SerialName("msg_id") val msgId: String,
    @SerialName("origin_id") val originId: String,
    @SerialName("target_id") val targetId: String? = null,
    @SerialName("hop_count") val hopCount: Int = 0,
    @SerialName("max_hops") val maxHops: Int = BifrostConstants.DEFAULT_MAX_HOPS,
    @SerialName("lamport_ts") val lamportTs: Long,
    @SerialName("timestamp_ms") val timestampMs: Long,
    val payload: PacketPayload,
) {
    companion object {
        fun newBroadcast(
            originId: String,
            lamportTs: Long,
            payload: PacketPayload,
            timestampMs: Long = System.currentTimeMillis(),
            msgId: String = UUID.randomUUID().toString(),
        ): PacketEnvelope = PacketEnvelope(
            msgId = msgId,
            originId = originId,
            targetId = null,
            hopCount = 0,
            maxHops = BifrostConstants.DEFAULT_MAX_HOPS,
            lamportTs = lamportTs,
            timestampMs = timestampMs,
            payload = payload,
        )

        fun newUnicast(
            originId: String,
            targetId: String,
            lamportTs: Long,
            payload: PacketPayload,
            timestampMs: Long = System.currentTimeMillis(),
            msgId: String = UUID.randomUUID().toString(),
        ): PacketEnvelope = PacketEnvelope(
            msgId = msgId,
            originId = originId,
            targetId = targetId,
            hopCount = 0,
            maxHops = BifrostConstants.DEFAULT_MAX_HOPS,
            lamportTs = lamportTs,
            timestampMs = timestampMs,
            payload = payload,
        )
    }
}

@Serializable
sealed interface PacketPayload {
    @Serializable
    @SerialName("ping")
    data class Ping(
        val seq: Long,
        @SerialName("sent_at_ms") val sentAtMs: Long,
    ) : PacketPayload

    @Serializable
    @SerialName("pong")
    data class Pong(
        val seq: Long,
        @SerialName("ping_sent_at_ms") val pingSentAtMs: Long,
    ) : PacketPayload

    @Serializable
    @SerialName("presence_update")
    data class PresenceUpdate(
        @SerialName("device_id") val deviceId: String,
        @SerialName("device_name") val deviceName: String,
        val platform: String,
        @SerialName("app_version") val appVersion: String,
        @SerialName("battery_percent") val batteryPercent: Int? = null,
        @SerialName("is_charging") val isCharging: Boolean? = null,
        @SerialName("screen_on") val screenOn: Boolean,
        @SerialName("clipboard_mode") val clipboardMode: String,
        @SerialName("sync_paused") val syncPaused: Boolean,
    ) : PacketPayload

    @Serializable
    @SerialName("peer_disconnected")
    data class PeerDisconnected(
        @SerialName("device_id") val deviceId: String,
        val reason: String,
    ) : PacketPayload

    @Serializable
    @SerialName("clipboard_update")
    data class ClipboardUpdate(
        @SerialName("mime_type") val mimeType: String,
        val sha256: String,
        @SerialName("byte_len") val byteLen: Int,
        @SerialName("data_b64") val dataB64: String,
    ) : PacketPayload

    @Serializable
    @SerialName("file_offer")
    data class FileOffer(
        @SerialName("transfer_id") val transferId: String,
        @SerialName("file_name") val fileName: String,
        @SerialName("mime_type") val mimeType: String,
        @SerialName("total_bytes") val totalBytes: Long,
        @SerialName("chunk_size") val chunkSize: Int,
        @SerialName("total_chunks") val totalChunks: Long,
        @SerialName("file_sha256") val fileSha256: String,
    ) : PacketPayload

    @Serializable
    @SerialName("file_complete")
    data class FileComplete(
        @SerialName("transfer_id") val transferId: String,
    ) : PacketPayload

    @Serializable
    @SerialName("file_ack")
    data class FileAck(
        @SerialName("transfer_id") val transferId: String,
        val completed: Boolean,
        val verified: Boolean,
        val error: String? = null,
    ) : PacketPayload

    @Serializable
    @SerialName("file_cancel")
    data class FileCancel(
        @SerialName("transfer_id") val transferId: String,
        val reason: String,
    ) : PacketPayload

    @Serializable
    @SerialName("notification_post")
    data class NotificationPost(
        @SerialName("notif_key") val notifKey: String,
        @SerialName("app_package") val appPackage: String,
        @SerialName("app_name") val appName: String,
        val title: String,
        val body: String,
        @SerialName("posted_at_ms") val postedAtMs: Long,
        val ongoing: Boolean,
        val dismissible: Boolean,
    ) : PacketPayload

    @Serializable
    @SerialName("notification_dismiss")
    data class NotificationDismiss(
        @SerialName("notif_key") val notifKey: String,
    ) : PacketPayload
}

/**
 * Binary File Chunk Frame (`frame_kind = 0x02`):
 *   transfer_id (16 B RFC 4122 UUID) || chunk_index (4 B BE u32) || chunk_sha256 (32 B) || chunk_data (...)
 */
data class FileChunkFrame(
    val transferId: UUID,
    val chunkIndex: Long,
    val chunkSha256: ByteArray,
    val data: ByteArray,
) {
    init {
        require(chunkIndex in 0L..0xFFFF_FFFFL) { "chunkIndex out of u32 range: $chunkIndex" }
        require(chunkSha256.size == 32) { "chunkSha256 must be 32 bytes, got ${chunkSha256.size}" }
    }

    fun encodeBody(): ByteArray {
        val buf = ByteBuffer.allocate(HEADER_SIZE + data.size)
        buf.putLong(transferId.mostSignificantBits)
        buf.putLong(transferId.leastSignificantBits)
        buf.putInt(chunkIndex.toInt())
        buf.put(chunkSha256)
        buf.put(data)
        return buf.array()
    }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is FileChunkFrame) return false
        return transferId == other.transferId &&
            chunkIndex == other.chunkIndex &&
            chunkSha256.contentEquals(other.chunkSha256) &&
            data.contentEquals(other.data)
    }

    override fun hashCode(): Int {
        var result = transferId.hashCode()
        result = 31 * result + chunkIndex.hashCode()
        result = 31 * result + chunkSha256.contentHashCode()
        result = 31 * result + data.contentHashCode()
        return result
    }

    companion object {
        const val HEADER_SIZE: Int = 16 + 4 + 32

        fun decodeBody(body: ByteArray): FileChunkFrame {
            if (body.size < HEADER_SIZE) {
                throw IllegalArgumentException(
                    "FileChunkFrame body too short: ${body.size} < $HEADER_SIZE"
                )
            }
            val buf = ByteBuffer.wrap(body)
            val msb = buf.long
            val lsb = buf.long
            val chunkIndex = buf.int.toLong() and 0xFFFF_FFFFL
            val sha = ByteArray(32)
            buf.get(sha)
            val dataLen = body.size - HEADER_SIZE
            val data = ByteArray(dataLen)
            buf.get(data)
            return FileChunkFrame(
                transferId = UUID(msb, lsb),
                chunkIndex = chunkIndex,
                chunkSha256 = sha,
                data = data,
            )
        }
    }
}
