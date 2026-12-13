package com.bifrost.app.protocol

import com.bifrost.app.crypto.BifrostCrypto
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.util.UUID

class BifrostProtocolTest {
    @Test
    fun handshakeMessagesRoundTripWithSnakeCaseDiscriminator() {
        val msgs: List<HandshakeMessage> = listOf(
            HandshakeMessage.Hello(
                version = 1,
                clientDeviceId = "dev-android-01",
                clientPub = "11".repeat(32),
                clientNonce = "22".repeat(32),
            ),
            HandshakeMessage.HelloAck(
                version = 1,
                serverDeviceId = "dev-win-hub",
                serverPub = "33".repeat(32),
                serverNonce = "44".repeat(32),
                serverTag = "55".repeat(32),
            ),
            HandshakeMessage.AuthConfirm(
                clientTag = "66".repeat(32),
            ),
        )

        val expectedTypes = listOf("hello", "hello_ack", "auth_confirm")
        msgs.zip(expectedTypes).forEach { (msg, expectedType) ->
            val encoded = BifrostJson.encodeToString(HandshakeMessage.serializer(), msg)
            assertTrue("Missing type=$expectedType in $encoded", encoded.contains("\"type\":\"$expectedType\""))
            val decoded = BifrostJson.decodeFromString(HandshakeMessage.serializer(), encoded)
            assertEquals(msg, decoded)
        }
    }

    @Test
    fun allElevenPacketPayloadVariantsSerializeAndDeserializeExactly() {
        val sampleSha = "a".repeat(64)
        val transferId = "550e8400-e29b-41d4-a716-446655440000"

        val variants: List<Pair<String, PacketPayload>> = listOf(
            "ping" to PacketPayload.Ping(seq = 1L, sentAtMs = 1765613214000L),
            "pong" to PacketPayload.Pong(seq = 1L, pingSentAtMs = 1765613214000L),
            "presence_update" to PacketPayload.PresenceUpdate(
                deviceId = "dev-android-01",
                deviceName = "Pixel 9 Pro",
                platform = "android",
                appVersion = "1.0.0",
                batteryPercent = 87,
                isCharging = false,
                screenOn = true,
                clipboardMode = "privileged_root",
                syncPaused = false,
            ),
            "peer_disconnected" to PacketPayload.PeerDisconnected(
                deviceId = "dev-android-01",
                reason = "connection_closed",
            ),
            "clipboard_update" to PacketPayload.ClipboardUpdate(
                mimeType = "text/plain",
                sha256 = sampleSha,
                byteLen = 12,
                dataB64 = "SGVsbG8gd29ybGQh",
            ),
            "file_offer" to PacketPayload.FileOffer(
                transferId = transferId,
                fileName = "report.pdf",
                mimeType = "application/octet-stream",
                totalBytes = 1048576L,
                chunkSize = 65536,
                totalChunks = 16L,
                fileSha256 = sampleSha,
            ),
            "file_complete" to PacketPayload.FileComplete(transferId = transferId),
            "file_ack" to PacketPayload.FileAck(
                transferId = transferId,
                completed = true,
                verified = true,
                error = null,
            ),
            "file_cancel" to PacketPayload.FileCancel(
                transferId = transferId,
                reason = "cancelled_by_user",
            ),
            "notification_post" to PacketPayload.NotificationPost(
                notifKey = "0|com.whatsapp|1001|null|10234",
                appPackage = "com.whatsapp",
                appName = "WhatsApp",
                title = "Alice",
                body = "Are we still on for 5pm?",
                postedAtMs = 1765613214000L,
                ongoing = false,
                dismissible = true,
            ),
            "notification_dismiss" to PacketPayload.NotificationDismiss(
                notifKey = "0|com.whatsapp|1001|null|10234",
            ),
        )

        assertEquals(11, variants.size)

        variants.forEach { (expectedTag, payload) ->
            val env = PacketEnvelope.newBroadcast(
                originId = "dev-android-01",
                lamportTs = 42L,
                payload = payload,
                timestampMs = 1765613214000L,
                msgId = "550e8400-e29b-41d4-a716-446655440000",
            )
            val json = BifrostJson.encodeToString(PacketEnvelope.serializer(), env)
            assertTrue("Explicit target_id:null required in $json", json.contains("\"target_id\":null"))
            assertTrue("Default hop_count:0 required in $json", json.contains("\"hop_count\":0"))
            assertTrue("Default max_hops:3 required in $json", json.contains("\"max_hops\":3"))
            assertTrue("Payload type=$expectedTag missing in $json", json.contains("\"type\":\"$expectedTag\""))

            val decoded = BifrostJson.decodeFromString(PacketEnvelope.serializer(), json)
            assertEquals(env, decoded)
        }
    }

    @Test
    fun fileChunkFrameBinaryCodecRoundTripAndValidation() {
        val uuid = UUID.fromString("550e8400-e29b-41d4-a716-446655440000")
        val data = "Bifrost binary chunk payload".toByteArray(Charsets.UTF_8)
        val sha = BifrostCrypto.sha256(data)

        val frame = FileChunkFrame(
            transferId = uuid,
            chunkIndex = 7L,
            chunkSha256 = sha,
            data = data,
        )
        val encoded = frame.encodeBody()
        assertEquals(FileChunkFrame.HEADER_SIZE + data.size, encoded.size)

        // Verify big-endian chunk_index bytes at offset 16..19
        assertEquals(0.toByte(), encoded[16])
        assertEquals(0.toByte(), encoded[17])
        assertEquals(0.toByte(), encoded[18])
        assertEquals(7.toByte(), encoded[19])

        val decoded = FileChunkFrame.decodeBody(encoded)
        assertEquals(uuid, decoded.transferId)
        assertEquals(7L, decoded.chunkIndex)
        assertArrayEquals(sha, decoded.chunkSha256)
        assertArrayEquals(data, decoded.data)

        // Too-short frame must fail
        try {
            FileChunkFrame.decodeBody(ByteArray(FileChunkFrame.HEADER_SIZE - 1))
            fail("Expected IllegalArgumentException for truncated FileChunkFrame")
        } catch (_: IllegalArgumentException) {
            // Expected
        }
    }
}
