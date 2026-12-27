package com.bifrost.app.protocol

import com.bifrost.app.crypto.BifrostCrypto
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.MultiFormatReader
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeWriter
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
                version = 2,
                clientDeviceId = "dev-android-01",
                clientPub = "11".repeat(32),
                clientNonce = "22".repeat(32),
            ),
            HandshakeMessage.HelloAck(
                version = 2,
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
    fun allTwentyOnePacketPayloadVariantsSerializeAndDeserializeExactly() {
        val sampleSha = "a".repeat(64)
        val uuidStr = "550e8400-e29b-41d4-a716-446655440000"

        val variants: List<Pair<String, PacketPayload>> = listOf(
            "ping" to PacketPayload.Ping(seq = 1L, sentAtMs = 1765613214000L),
            "pong" to PacketPayload.Pong(seq = 1L, pingSentAtMs = 1765613214000L),
            "presence_update" to PacketPayload.PresenceUpdate(
                deviceId = "dev-android-01",
                deviceName = "Pixel 9 Pro",
                platform = "android",
                appVersion = "2.0.0",
                batteryPercent = 87,
                isCharging = false,
                screenOn = true,
                clipboardMode = "privileged_root",
                syncPaused = false,
                transportKind = TransportKind.LAN,
                rttMs = 4,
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
                transferId = uuidStr,
                fileName = "report.pdf",
                mimeType = "application/octet-stream",
                totalBytes = 1048576L,
                chunkSize = 65536,
                totalChunks = 16L,
                fileSha256 = sampleSha,
            ),
            "file_complete" to PacketPayload.FileComplete(transferId = uuidStr),
            "file_ack" to PacketPayload.FileAck(
                transferId = uuidStr,
                completed = true,
                verified = true,
                error = null,
            ),
            "file_cancel" to PacketPayload.FileCancel(
                transferId = uuidStr,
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
                canReply = true,
            ),
            "notification_dismiss" to PacketPayload.NotificationDismiss(
                notifKey = "0|com.whatsapp|1001|null|10234",
            ),
            "notification_action" to PacketPayload.NotificationAction(
                notifKey = "0|com.whatsapp|1001|null|10234",
                actionId = "reply",
                replyText = "On my way!",
            ),
            "screen_control" to PacketPayload.ScreenControl(
                sessionId = uuidStr,
                action = "start",
                maxWidth = 1080,
                fps = 20,
                quality = 70,
                active = true,
                error = null,
            ),
            "input_event" to PacketPayload.InputEvent(
                sessionId = uuidStr,
                kind = "tap",
                normX = 0.5f,
                normY = 0.35f,
                endNormX = 0.5f,
                endNormY = 0.35f,
                durationMs = 50,
                scrollDx = 0.0f,
                scrollDy = 0.0f,
                keyCode = null,
                text = null,
            ),
            "camera_control" to PacketPayload.CameraControl(
                sessionId = uuidStr,
                action = "start_preview",
                facing = "back",
                quality = 75,
                active = true,
                error = null,
            ),
            "media_state" to PacketPayload.MediaState(
                title = "Midnight City",
                artist = "M83",
                album = "Hurry Up, We're Dreaming",
                isPlaying = true,
                volumePercent = 65,
            ),
            "media_command" to PacketPayload.MediaCommand(
                command = "play_pause",
                volumePercent = null,
            ),
            "call_state" to PacketPayload.CallState(
                callId = "call-01",
                state = "ringing",
                callerName = "Alice",
                callerNumber = "+1-555-0100",
            ),
            "ring_device" to PacketPayload.RingDevice(
                enable = true,
                reason = "Find My Device",
            ),
            "open_url" to PacketPayload.OpenUrl(
                url = "https://example.com",
            ),
            "state_sync_request" to PacketPayload.StateSyncRequest(
                lastKnownLamportTs = 42L,
                lastClipboardSha256 = null,
            ),
            "wifi_direct_offer" to PacketPayload.WifiDirectOffer(
                active = true,
                ssid = "DIRECT-BF-Workstation",
                passphrase = "bifrost-p2p-password",
                host = "192.168.137.1",
                port = 9477,
            ),
        )

        assertEquals(22, variants.size)

        variants.forEach { (expectedTag, payload) ->
            val env = PacketEnvelope.newBroadcast(
                originId = "dev-android-01",
                lamportTs = 42L,
                payload = payload,
                timestampMs = 1765613214000L,
                msgId = uuidStr,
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
    fun videoStreamFrameMatchesSection72BinaryVector() {
        val sessionId = UUID.fromString("01020304-0506-0708-090a-0b0c0d0e0f10")
        val vectorHex =
            "0102030405060708090a0b0c0d0e0f10000000070000019b16e96f50043809600101ffd8ffd9"
        val vectorBytes = BifrostCrypto.fromHex(vectorHex)
        assertEquals(38, vectorBytes.size)

        val decodedVec = VideoStreamFrame.decodeBody(vectorBytes)
        assertEquals(sessionId, decodedVec.sessionId)
        assertEquals(7L, decodedVec.frameSeq)
        assertEquals(0x0000_019b_16e9_6f50L, decodedVec.timestampMs)
        assertEquals(1080, decodedVec.width)
        assertEquals(2400, decodedVec.height)
        assertEquals(VideoCodec.JPEG, decodedVec.codec)
        assertEquals(VideoStreamFrame.FLAG_KEYFRAME, decodedVec.flags)
        assertArrayEquals(
            byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xD9.toByte()),
            decodedVec.data,
        )
        assertEquals(vectorHex, BifrostCrypto.toHexLower(decodedVec.encodeBody()))

        val frame = VideoStreamFrame(
            sessionId = sessionId,
            frameSeq = 7L,
            timestampMs = 1765613214000L,
            width = 1080,
            height = 2400,
            codec = VideoCodec.JPEG,
            flags = VideoStreamFrame.FLAG_KEYFRAME,
            data = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xD9.toByte()),
        )

        val encoded = frame.encodeBody()
        assertEquals(38, encoded.size)
        assertEquals(
            "0102030405060708090a0b0c0d0e0f10000000070000019b16bf9930043809600101ffd8ffd9",
            BifrostCrypto.toHexLower(encoded),
        )

        val decoded = VideoStreamFrame.decodeBody(encoded)
        assertEquals(frame, decoded)

        try {
            VideoStreamFrame.decodeBody(ByteArray(VideoStreamFrame.HEADER_SIZE - 1))
            fail("Expected IllegalArgumentException for truncated VideoStreamFrame")
        } catch (_: IllegalArgumentException) {
            // Expected
        }
    }

    @Test
    fun qrPairingPayloadJsonUriAndZxingRoundTrip() {
        val payload = QrPairingPayload(
            v = 2,
            id = "dev-win-hub",
            name = "Workstation",
            psk = "0123456789abcdef".repeat(4),
            urls = listOf(
                "ws://192.168.137.1:9477/v1/bifrost",
                "ws://192.168.1.42:9477/v1/bifrost",
                "ws://100.64.0.12:9477/v1/bifrost",
            ),
            wifiDirect = WifiDirectCredentials(
                ssid = "DIRECT-BF-Workstation",
                passphrase = "bifrost-p2p-password",
                host = "192.168.137.1",
                port = 9477,
            ),
        )

        val json = payload.encodeJson()
        assertEquals(payload, QrPairingPayload.decodeStr(json))

        // Backward-compat: decode JSON without wifi_direct field
        val legacyJson = """{"v":2,"id":"dev-win-hub","name":"Workstation","psk":"abc","urls":["ws://192.168.1.42:9477/v1/bifrost"]}"""
        assertEquals(null, QrPairingPayload.decodeStr(legacyJson).wifiDirect)

        val uri = payload.encodeUri()
        assertTrue(uri.startsWith("bifrost://pair?data="))
        assertEquals(payload, QrPairingPayload.decodeStr(uri))

        // Encode QR matrix using pure-Java ZXing and decode back via MultiFormatReader
        val size = 256
        val matrix = QRCodeWriter().encode(uri, BarcodeFormat.QR_CODE, size, size)
        val pixels = IntArray(size * size)
        for (y in 0 until size) {
            for (x in 0 until size) {
                pixels[y * size + x] = if (matrix.get(x, y)) 0xFF000000.toInt() else 0xFFFFFFFF.toInt()
            }
        }
        val source = RGBLuminanceSource(size, size, pixels)
        val bitmap = BinaryBitmap(HybridBinarizer(source))
        val decodedQrText = MultiFormatReader().decode(bitmap).text
        assertEquals(uri, decodedQrText)
        assertEquals(payload, QrPairingPayload.decodeStr(decodedQrText))
    }

    @Test
    fun classifyEndpointTransportMatchesSection1Spec() {
        assertEquals(TransportKind.WIFI_DIRECT, classifyEndpointTransport("ws://192.168.137.1:9477/v1/bifrost"))
        assertEquals(TransportKind.WIFI_DIRECT, classifyEndpointTransport("ws://192.168.49.1:9477/v1/bifrost"))
        assertEquals(TransportKind.WIFI_DIRECT, classifyEndpointTransport("ws://192.168.173.1:9477/v1/bifrost"))

        assertEquals(TransportKind.LAN, classifyEndpointTransport("ws://192.168.1.42:9477/v1/bifrost"))
        assertEquals(TransportKind.LAN, classifyEndpointTransport("ws://10.0.0.5:9477/v1/bifrost"))
        assertEquals(TransportKind.LAN, classifyEndpointTransport("ws://172.16.4.1:9477/v1/bifrost"))
        assertEquals(TransportKind.LAN, classifyEndpointTransport("ws://127.0.0.1:9477/v1/bifrost"))
        assertEquals(TransportKind.LAN, classifyEndpointTransport("ws://localhost:9477/v1/bifrost"))
        assertEquals(TransportKind.LAN, classifyEndpointTransport("ws://[::1]:9477/v1/bifrost"))

        assertEquals(TransportKind.TAILSCALE, classifyEndpointTransport("ws://100.64.0.12:9477/v1/bifrost"))
        assertEquals(TransportKind.TAILSCALE, classifyEndpointTransport("ws://100.127.255.1:9477/v1/bifrost"))
        assertEquals(TransportKind.TAILSCALE, classifyEndpointTransport("ws://workstation.tail1234.ts.net:9477/v1/bifrost"))

        assertEquals(TransportKind.WAN, classifyEndpointTransport("ws://8.8.8.8:9477/v1/bifrost"))
        assertEquals(TransportKind.WAN, classifyEndpointTransport("wss://hub.example.com/v1/bifrost"))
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

        assertEquals(0.toByte(), encoded[16])
        assertEquals(0.toByte(), encoded[17])
        assertEquals(0.toByte(), encoded[18])
        assertEquals(7.toByte(), encoded[19])

        val decoded = FileChunkFrame.decodeBody(encoded)
        assertEquals(uuid, decoded.transferId)
        assertEquals(7L, decoded.chunkIndex)
        assertArrayEquals(sha, decoded.chunkSha256)
        assertArrayEquals(data, decoded.data)

        try {
            FileChunkFrame.decodeBody(ByteArray(FileChunkFrame.HEADER_SIZE - 1))
            fail("Expected IllegalArgumentException for truncated FileChunkFrame")
        } catch (_: IllegalArgumentException) {
            // Expected
        }
    }
}
