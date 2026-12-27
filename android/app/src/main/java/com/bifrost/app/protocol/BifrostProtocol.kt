package com.bifrost.app.protocol

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.net.URI
import java.net.URLDecoder
import java.nio.ByteBuffer
import java.util.Base64
import java.util.UUID

object BifrostConstants {
    const val PROTOCOL_VERSION: Int = 2
    const val MIN_SUPPORTED_PROTOCOL_VERSION: Int = 1
    const val DEFAULT_PORT: Int = 9477
    const val WS_PATH: String = "/v1/bifrost"

    const val FRAME_KIND_CONTROL: Byte = 0x01
    const val FRAME_KIND_FILE_CHUNK: Byte = 0x02
    const val FRAME_KIND_SCREEN_FRAME: Byte = 0x03
    const val FRAME_KIND_CAMERA_FRAME: Byte = 0x04

    const val DEFAULT_CHUNK_SIZE: Int = 262_144
    const val MAX_CHUNK_SIZE: Int = 1_048_576
    const val DEFAULT_MAX_CLIPBOARD_BYTES: Int = 16 * 1024 * 1024
    const val MAX_CLIPBOARD_BYTES: Int = 32 * 1024 * 1024
    const val MAX_FRAME_BYTES: Int = 32 * 1024 * 1024
    const val VIDEO_FRAME_HEADER_LEN: Int = 34
    const val DEFAULT_MAX_HOPS: Int = 3
    const val HANDSHAKE_TIMEOUT_MS: Long = 10_000L

    const val CLOSE_AUTH_FAILED: Int = 4001
    const val CLOSE_PROTOCOL_VIOLATION: Int = 4002
    const val CLOSE_DUPLICATE_PEER: Int = 4003

    const val APP_VERSION: String = "2.0.0"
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
enum class TransportKind(val wireName: String) {
    @SerialName("wifi_direct")
    WIFI_DIRECT("wifi_direct"),

    @SerialName("lan")
    LAN("lan"),

    @SerialName("tailscale")
    TAILSCALE("tailscale"),

    @SerialName("wan")
    WAN("wan"),

    @SerialName("relay")
    RELAY("relay"),
}

/**
 * Classifies an endpoint URL or bare host according to docs/PROTOCOL.md Section 1:
 * - `192.168.49.0/24`, `192.168.137.0/24`, `192.168.173.0/24` -> `TransportKind.WIFI_DIRECT`
 * - `100.64.0.0/10` or `.ts.net` -> `TransportKind.TAILSCALE`
 * - Loopback (`127.0.0.0/8`, `::1`, `localhost`) or other RFC1918 (`10/8`, `172.16/12`, `192.168/16`) -> `TransportKind.LAN`
 * - Everything else -> `TransportKind.WAN`
 */
fun classifyEndpointTransport(urlOrHost: String): TransportKind {
    val trimmed = urlOrHost.trim()
    if (trimmed.isEmpty()) return TransportKind.WAN

    val host = extractHost(trimmed).lowercase().trim('[', ']')
    if (host.isEmpty()) return TransportKind.WAN

    if (host.endsWith(".ts.net")) {
        return TransportKind.TAILSCALE
    }
    if (host == "localhost" || host == "::1") {
        return TransportKind.LAN
    }

    val parts = host.split('.')
    if (parts.size == 4) {
        val octets = parts.map { it.toIntOrNull() ?: return TransportKind.WAN }
        if (octets.any { it !in 0..255 }) return TransportKind.WAN
        val (a, b, c, _) = octets
        return when {
            a == 100 && b in 64..127 -> TransportKind.TAILSCALE
            a == 192 && b == 168 && (c == 49 || c == 137 || c == 173) -> TransportKind.WIFI_DIRECT
            a == 127 -> TransportKind.LAN
            a == 10 -> TransportKind.LAN
            a == 172 && b in 16..31 -> TransportKind.LAN
            a == 192 && b == 168 -> TransportKind.LAN
            else -> TransportKind.WAN
        }
    }

    return TransportKind.WAN
}

private fun extractHost(urlOrHost: String): String {
    if (urlOrHost.contains("://")) {
        val parsed = runCatching { URI(urlOrHost).host }.getOrNull()
        if (!parsed.isNullOrBlank()) return parsed
        val afterScheme = urlOrHost.substringAfter("://")
        val authority = afterScheme.substringBefore('/')
        return stripPortFromAuthority(authority)
    }
    val authority = urlOrHost.substringBefore('/')
    return stripPortFromAuthority(authority)
}

private fun stripPortFromAuthority(authority: String): String {
    val noUser = authority.substringAfterLast('@')
    if (noUser.startsWith("[")) {
        val endBracket = noUser.indexOf(']')
        if (endBracket > 0) return noUser.substring(1, endBracket)
    }
    return noUser.substringBefore(':')
}

enum class VideoCodec(val wireByte: Byte) {
    JPEG(0x01),
    PNG(0x02),
    H264_ANNEXB(0x03);

    companion object {
        fun fromByte(value: Byte): VideoCodec = entries.firstOrNull { it.wireByte == value }
            ?: throw IllegalArgumentException("Unknown VideoCodec byte: 0x%02x".format(value))
    }
}

/**
 * Binary Video Stream Frame (`frame_kind = 0x03` Screen / `0x04` Camera):
 *   session_id (16 B) || frame_seq (4 B BE u32) || timestamp_ms (8 B BE u64) ||
 *   width (2 B BE u16) || height (2 B BE u16) || codec (1 B) || flags (1 B) || frame_bytes (...)
 * Fixed header: 34 bytes.
 */
data class VideoStreamFrame(
    val sessionId: UUID,
    val frameSeq: Long,
    val timestampMs: Long,
    val width: Int,
    val height: Int,
    val codec: VideoCodec,
    val flags: Int,
    val data: ByteArray,
) {
    init {
        require(frameSeq in 0L..0xFFFF_FFFFL) { "frameSeq out of u32 range: $frameSeq" }
        require(width in 0..0xFFFF) { "width out of u16 range: $width" }
        require(height in 0..0xFFFF) { "height out of u16 range: $height" }
        require(flags in 0..0xFF) { "flags out of u8 range: $flags" }
    }

    fun encodeBody(): ByteArray {
        val buf = ByteBuffer.allocate(HEADER_SIZE + data.size)
        buf.putLong(sessionId.mostSignificantBits)
        buf.putLong(sessionId.leastSignificantBits)
        buf.putInt(frameSeq.toInt())
        buf.putLong(timestampMs)
        buf.putShort(width.toShort())
        buf.putShort(height.toShort())
        buf.put(codec.wireByte)
        buf.put(flags.toByte())
        buf.put(data)
        return buf.array()
    }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is VideoStreamFrame) return false
        return sessionId == other.sessionId &&
            frameSeq == other.frameSeq &&
            timestampMs == other.timestampMs &&
            width == other.width &&
            height == other.height &&
            codec == other.codec &&
            flags == other.flags &&
            data.contentEquals(other.data)
    }

    override fun hashCode(): Int {
        var result = sessionId.hashCode()
        result = 31 * result + frameSeq.hashCode()
        result = 31 * result + timestampMs.hashCode()
        result = 31 * result + width
        result = 31 * result + height
        result = 31 * result + codec.hashCode()
        result = 31 * result + flags
        result = 31 * result + data.contentHashCode()
        return result
    }

    companion object {
        const val HEADER_SIZE: Int = BifrostConstants.VIDEO_FRAME_HEADER_LEN
        const val FLAG_KEYFRAME: Int = 0x01
        const val FLAG_FRONT_CAMERA: Int = 0x08

        fun decodeBody(body: ByteArray): VideoStreamFrame {
            if (body.size < HEADER_SIZE) {
                throw IllegalArgumentException(
                    "VideoStreamFrame body too short: ${body.size} < $HEADER_SIZE"
                )
            }
            val buf = ByteBuffer.wrap(body)
            val msb = buf.long
            val lsb = buf.long
            val frameSeq = buf.int.toLong() and 0xFFFF_FFFFL
            val timestampMs = buf.long
            val width = buf.short.toInt() and 0xFFFF
            val height = buf.short.toInt() and 0xFFFF
            val codec = VideoCodec.fromByte(buf.get())
            val flags = buf.get().toInt() and 0xFF
            val dataLen = body.size - HEADER_SIZE
            val data = ByteArray(dataLen)
            buf.get(data)
            return VideoStreamFrame(
                sessionId = UUID(msb, lsb),
                frameSeq = frameSeq,
                timestampMs = timestampMs,
                width = width,
                height = height,
                codec = codec,
                flags = flags,
                data = data,
            )
        }
    }
}

@Serializable
data class WifiDirectCredentials(
    val ssid: String,
    val passphrase: String,
    val host: String,
    val port: Int = BifrostConstants.DEFAULT_PORT,
)

/**
 * QR Code Pairing Payload (docs/PROTOCOL.md Section 8).
 * Accepts both raw UTF-8 JSON and `bifrost://pair?data=<base64url_no_pad_json>`.
 */
@Serializable
data class QrPairingPayload(
    val v: Int = BifrostConstants.PROTOCOL_VERSION,
    val id: String,
    val name: String,
    val psk: String,
    val urls: List<String>,
    @SerialName("wifi_direct") val wifiDirect: WifiDirectCredentials? = null,
) {
    fun encodeJson(): String = BifrostJson.encodeToString(serializer(), this)

    fun encodeUri(): String {
        val encoded = Base64.getUrlEncoder()
            .withoutPadding()
            .encodeToString(encodeJson().toByteArray(Charsets.UTF_8))
        return "bifrost://pair?data=$encoded"
    }

    companion object {
        private const val URI_PREFIX = "bifrost://pair"

        fun decodeStr(input: String): QrPairingPayload {
            val trimmed = input.trim()
            val jsonText = if (trimmed.startsWith(URI_PREFIX, ignoreCase = true)) {
                val query = trimmed.substringAfter('?', "")
                val dataParam = query.split('&')
                    .mapNotNull { part ->
                        val idx = part.indexOf('=')
                        if (idx <= 0) null
                        else part.substring(0, idx) to part.substring(idx + 1)
                    }
                    .firstOrNull { it.first == "data" }
                    ?.second
                    ?: throw IllegalArgumentException("Missing data query parameter in bifrost://pair URI")
                val unescaped = URLDecoder.decode(dataParam, "UTF-8")
                val decodedBytes = Base64.getUrlDecoder().decode(unescaped)
                String(decodedBytes, Charsets.UTF_8)
            } else {
                trimmed
            }

            val parsed = BifrostJson.decodeFromString(serializer(), jsonText)
            require(parsed.psk.isNotBlank()) { "QR pairing payload missing psk" }
            require(parsed.urls.isNotEmpty()) { "QR pairing payload missing urls" }
            return parsed
        }
    }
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
    // 1. ping
    @Serializable
    @SerialName("ping")
    data class Ping(
        val seq: Long,
        @SerialName("sent_at_ms") val sentAtMs: Long,
    ) : PacketPayload

    // 2. pong
    @Serializable
    @SerialName("pong")
    data class Pong(
        val seq: Long,
        @SerialName("ping_sent_at_ms") val pingSentAtMs: Long,
    ) : PacketPayload

    // 3. presence_update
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
        @SerialName("transport_kind") val transportKind: TransportKind? = null,
        @SerialName("rtt_ms") val rttMs: Int? = null,
    ) : PacketPayload

    // 4. peer_disconnected
    @Serializable
    @SerialName("peer_disconnected")
    data class PeerDisconnected(
        @SerialName("device_id") val deviceId: String,
        val reason: String,
    ) : PacketPayload

    // 5. clipboard_update
    @Serializable
    @SerialName("clipboard_update")
    data class ClipboardUpdate(
        @SerialName("mime_type") val mimeType: String,
        val sha256: String,
        @SerialName("byte_len") val byteLen: Int,
        @SerialName("data_b64") val dataB64: String,
    ) : PacketPayload

    // 6. file_offer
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

    // 7. file_complete
    @Serializable
    @SerialName("file_complete")
    data class FileComplete(
        @SerialName("transfer_id") val transferId: String,
    ) : PacketPayload

    // 8. file_ack
    @Serializable
    @SerialName("file_ack")
    data class FileAck(
        @SerialName("transfer_id") val transferId: String,
        val completed: Boolean,
        val verified: Boolean,
        val error: String? = null,
    ) : PacketPayload

    // 9. file_cancel
    @Serializable
    @SerialName("file_cancel")
    data class FileCancel(
        @SerialName("transfer_id") val transferId: String,
        val reason: String,
    ) : PacketPayload

    // 10. notification_post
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
        @SerialName("can_reply") val canReply: Boolean = false,
    ) : PacketPayload

    // 11. notification_dismiss
    @Serializable
    @SerialName("notification_dismiss")
    data class NotificationDismiss(
        @SerialName("notif_key") val notifKey: String,
    ) : PacketPayload

    // 12. notification_action
    @Serializable
    @SerialName("notification_action")
    data class NotificationAction(
        @SerialName("notif_key") val notifKey: String,
        @SerialName("action_id") val actionId: String,
        @SerialName("reply_text") val replyText: String? = null,
    ) : PacketPayload

    // 13. screen_control
    @Serializable
    @SerialName("screen_control")
    data class ScreenControl(
        @SerialName("session_id") val sessionId: String,
        val action: String,
        @SerialName("max_width") val maxWidth: Int = 1080,
        val fps: Int = 20,
        val quality: Int = 70,
        val active: Boolean = false,
        val error: String? = null,
    ) : PacketPayload

    // 14. input_event
    @Serializable
    @SerialName("input_event")
    data class InputEvent(
        @SerialName("session_id") val sessionId: String,
        val kind: String,
        @SerialName("norm_x") val normX: Float = 0f,
        @SerialName("norm_y") val normY: Float = 0f,
        @SerialName("end_norm_x") val endNormX: Float = 0f,
        @SerialName("end_norm_y") val endNormY: Float = 0f,
        @SerialName("duration_ms") val durationMs: Int = 50,
        @SerialName("scroll_dx") val scrollDx: Float = 0f,
        @SerialName("scroll_dy") val scrollDy: Float = 0f,
        @SerialName("key_code") val keyCode: Int? = null,
        val text: String? = null,
    ) : PacketPayload

    // 15. camera_control
    @Serializable
    @SerialName("camera_control")
    data class CameraControl(
        @SerialName("session_id") val sessionId: String,
        val action: String,
        val facing: String = "back",
        val quality: Int = 75,
        val active: Boolean = false,
        val error: String? = null,
    ) : PacketPayload

    // 16. media_state
    @Serializable
    @SerialName("media_state")
    data class MediaState(
        val title: String,
        val artist: String,
        val album: String,
        @SerialName("is_playing") val isPlaying: Boolean,
        @SerialName("volume_percent") val volumePercent: Int? = null,
    ) : PacketPayload

    // 17. media_command
    @Serializable
    @SerialName("media_command")
    data class MediaCommand(
        val command: String,
        @SerialName("volume_percent") val volumePercent: Int? = null,
    ) : PacketPayload

    // 18. call_state
    @Serializable
    @SerialName("call_state")
    data class CallState(
        @SerialName("call_id") val callId: String,
        val state: String,
        @SerialName("caller_name") val callerName: String,
        @SerialName("caller_number") val callerNumber: String,
    ) : PacketPayload

    // 19. ring_device
    @Serializable
    @SerialName("ring_device")
    data class RingDevice(
        val enable: Boolean,
        val reason: String = "Find My Device",
    ) : PacketPayload

    // 20. open_url
    @Serializable
    @SerialName("open_url")
    data class OpenUrl(
        val url: String,
    ) : PacketPayload

    // 21. state_sync_request
    @Serializable
    @SerialName("state_sync_request")
    data class StateSyncRequest(
        @SerialName("last_known_lamport_ts") val lastKnownLamportTs: Long = 0L,
        @SerialName("last_clipboard_sha256") val lastClipboardSha256: String? = null,
    ) : PacketPayload

    // 22. wifi_direct_offer
    @Serializable
    @SerialName("wifi_direct_offer")
    data class WifiDirectOffer(
        val active: Boolean,
        val ssid: String = "",
        val passphrase: String = "",
        val host: String = "",
        val port: Int = BifrostConstants.DEFAULT_PORT,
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
