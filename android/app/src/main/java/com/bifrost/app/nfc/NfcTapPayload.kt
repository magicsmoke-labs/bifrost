package com.bifrost.app.nfc

import com.bifrost.app.protocol.QrPairingPayload
import java.net.URLDecoder
import java.net.URLEncoder

/**
 * Parsed target read from an NFC NDEF sticker (`bifrost://tap?...` or `bifrost://pair?data=...`)
 * or exchanged phone-to-phone via Bifrost HCE (`AID F0424946524F535401`).
 */
sealed interface NfcTapTarget {
    val deviceId: String
    val deviceName: String

    data class PeerTarget(
        override val deviceId: String,
        override val deviceName: String,
        val endpointUrl: String? = null,
    ) : NfcTapTarget

    data class PairingTarget(
        val pairing: QrPairingPayload,
    ) : NfcTapTarget {
        override val deviceId: String get() = pairing.id
        override val deviceName: String get() = pairing.name
    }
}

/**
 * Pure-Kotlin URI & ISO 7816-4 APDU codec for Bifrost NFC Tap-to-Send.
 * Unit-testable on JVM without Android NFC hardware.
 */
object NfcTapPayload {
    const val SCHEME = "bifrost"
    const val HOST_TAP = "tap"
    const val HOST_PAIR = "pair"

    // Custom proprietary AID: F0 + ASCII("BIFROST") + 01
    val BIFROST_AID: ByteArray = byteArrayOf(
        0xF0.toByte(),
        0x42, 0x49, 0x46, 0x52, 0x4F, 0x53, 0x54,
        0x01,
    )

    val STATUS_OK: ByteArray = byteArrayOf(0x90.toByte(), 0x00)
    val STATUS_NOT_FOUND: ByteArray = byteArrayOf(0x6A, 0x82.toByte())
    val STATUS_ERROR: ByteArray = byteArrayOf(0x6F, 0x00)

    const val INS_SELECT: Byte = 0xA4.toByte()
    const val INS_READ_PAYLOAD: Byte = 0xB0.toByte()
    const val INS_PUSH_PEER_ID: Byte = 0xD6.toByte()
    const val APDU_CHUNK_SIZE: Int = 200

    /**
     * Compact `bifrost://tap?id=...&name=...` URI that fits even on 137-byte NTAG213 stickers.
     */
    fun buildCompactTapUri(
        deviceId: String,
        deviceName: String,
        endpointUrl: String? = null,
    ): String {
        val sb = StringBuilder("bifrost://tap?id=")
        sb.append(URLEncoder.encode(deviceId.trim(), "UTF-8"))
        sb.append("&name=")
        sb.append(URLEncoder.encode(deviceName.trim().take(32), "UTF-8"))
        val cleanUrl = endpointUrl?.trim()?.takeIf { it.isNotBlank() }
        if (cleanUrl != null) {
            sb.append("&url=")
            sb.append(URLEncoder.encode(cleanUrl, "UTF-8"))
        }
        return sb.toString()
    }

    /**
     * Parses either a compact `bifrost://tap?...` URI or a full `bifrost://pair?data=...` URI.
     */
    fun parseUri(raw: String?): NfcTapTarget? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty()) return null

        if (trimmed.startsWith("bifrost://pair", ignoreCase = true) || trimmed.startsWith("{")) {
            val qr = runCatching { QrPairingPayload.decodeStr(trimmed) }.getOrNull() ?: return null
            return NfcTapTarget.PairingTarget(qr)
        }

        if (!trimmed.startsWith("bifrost://tap", ignoreCase = true)) {
            return null
        }

        val query = trimmed.substringAfter('?', "")
        if (query.isBlank()) return null

        val params = LinkedHashMap<String, String>()
        query.split('&').forEach { pair ->
            val idx = pair.indexOf('=')
            if (idx > 0) {
                val k = pair.substring(0, idx)
                val v = runCatching { URLDecoder.decode(pair.substring(idx + 1), "UTF-8") }
                    .getOrDefault(pair.substring(idx + 1))
                params[k] = v
            }
        }

        val id = params["id"]?.trim().orEmpty()
        if (id.isEmpty()) return null
        val name = params["name"]?.trim()?.ifBlank { id } ?: id
        val url = params["url"]?.trim()?.takeIf { it.startsWith("ws://") || it.startsWith("wss://") }
        return NfcTapTarget.PeerTarget(deviceId = id, deviceName = name, endpointUrl = url)
    }

    /**
     * Builds an ISO 7816-4 SELECT AID command APDU (`00 A4 04 00 <Lc> <AID> 00`).
     */
    fun buildSelectAidApdu(): ByteArray {
        val out = ByteArray(5 + BIFROST_AID.size + 1)
        out[0] = 0x00
        out[1] = INS_SELECT
        out[2] = 0x04
        out[3] = 0x00
        out[4] = BIFROST_AID.size.toByte()
        System.arraycopy(BIFROST_AID, 0, out, 5, BIFROST_AID.size)
        out[out.size - 1] = 0x00
        return out
    }

    /**
     * Builds a READ PAYLOAD chunk APDU (`00 B0 <chunkIndex> 00 00`).
     */
    fun buildReadChunkApdu(chunkIndex: Int): ByteArray = byteArrayOf(
        0x00,
        INS_READ_PAYLOAD,
        (chunkIndex and 0xFF).toByte(),
        0x00,
        0x00,
    )

    /**
     * Builds a PUSH PEER ID APDU (`00 D6 00 00 <len> <utf8_bytes>`) so the tapped phone
     * learns the reader phone's device_id and can immediately dispatch its staged file.
     */
    fun buildPushPeerIdApdu(peerDeviceId: String): ByteArray {
        val bytes = peerDeviceId.toByteArray(Charsets.UTF_8).take(120).toByteArray()
        val out = ByteArray(5 + bytes.size)
        out[0] = 0x00
        out[1] = INS_PUSH_PEER_ID
        out[2] = 0x00
        out[3] = 0x00
        out[4] = bytes.size.toByte()
        System.arraycopy(bytes, 0, out, 5, bytes.size)
        return out
    }

    fun isSelectAidApdu(apdu: ByteArray): Boolean {
        if (apdu.size < 5 + BIFROST_AID.size) return false
        if (apdu[0] != 0x00.toByte() || apdu[1] != INS_SELECT || apdu[2] != 0x04.toByte()) return false
        val lc = apdu[4].toInt() and 0xFF
        if (lc != BIFROST_AID.size || apdu.size < 5 + lc) return false
        for (i in BIFROST_AID.indices) {
            if (apdu[5 + i] != BIFROST_AID[i]) return false
        }
        return true
    }

    fun isStatusOk(resp: ByteArray?): Boolean {
        if (resp == null || resp.size < 2) return false
        return resp[resp.size - 2] == STATUS_OK[0] && resp[resp.size - 1] == STATUS_OK[1]
    }

    fun stripStatusBytes(resp: ByteArray): ByteArray =
        if (resp.size >= 2) resp.copyOfRange(0, resp.size - 2) else ByteArray(0)

    /**
     * Encodes a chunk response for `INS_READ_PAYLOAD`:
     *   `hasMore (1 byte: 0x01 or 0x00) || slice || 90 00`
     */
    fun buildChunkResponse(fullPayload: ByteArray, chunkIndex: Int): ByteArray {
        val offset = chunkIndex * APDU_CHUNK_SIZE
        if (offset >= fullPayload.size) {
            return byteArrayOf(0x00, STATUS_OK[0], STATUS_OK[1])
        }
        val end = minOf(offset + APDU_CHUNK_SIZE, fullPayload.size)
        val sliceLen = end - offset
        val hasMore: Byte = if (end < fullPayload.size) 0x01 else 0x00
        val out = ByteArray(1 + sliceLen + 2)
        out[0] = hasMore
        System.arraycopy(fullPayload, offset, out, 1, sliceLen)
        out[out.size - 2] = STATUS_OK[0]
        out[out.size - 1] = STATUS_OK[1]
        return out
    }
}
