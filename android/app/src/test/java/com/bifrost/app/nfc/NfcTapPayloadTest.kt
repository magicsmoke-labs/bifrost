package com.bifrost.app.nfc

import com.bifrost.app.protocol.QrPairingPayload
import com.bifrost.app.protocol.WifiDirectCredentials
import com.bifrost.app.service.ClipboardModePreference
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream

class NfcTapPayloadTest {
    @Test
    fun compactTapUriRoundTripsAndFitsOnSmallNtag213() {
        val uri = NfcTapPayload.buildCompactTapUri(
            deviceId = "desktop-abc123",
            deviceName = "My Gaming PC",
        )
        assertTrue("Compact URI should fit on 137-byte NTAG213: ${uri.length}", uri.toByteArray().size < 100)
        val parsed = NfcTapPayload.parseUri(uri)
        assertTrue(parsed is NfcTapTarget.PeerTarget)
        val peer = parsed as NfcTapTarget.PeerTarget
        assertEquals("desktop-abc123", peer.deviceId)
        assertEquals("My Gaming PC", peer.deviceName)
        assertNull(peer.endpointUrl)
    }

    @Test
    fun fullPairingUriParsesAsPairingTargetWithWifiDirect() {
        val qr = QrPairingPayload(
            v = 2,
            id = "dev-win-hub",
            name = "Workstation",
            psk = "0123456789abcdef".repeat(4),
            urls = listOf("ws://192.168.137.1:9477/v1/bifrost", "ws://192.168.1.42:9477/v1/bifrost"),
            wifiDirect = WifiDirectCredentials(
                ssid = "DIRECT-BF-Workstation",
                passphrase = "TESTPASSWORD1234",
                host = "192.168.137.1",
                port = 9477,
            ),
        )
        val uri = qr.encodeUri()
        val parsed = NfcTapPayload.parseUri(uri)
        assertTrue(parsed is NfcTapTarget.PairingTarget)
        val target = parsed as NfcTapTarget.PairingTarget
        assertEquals("dev-win-hub", target.deviceId)
        assertEquals("Workstation", target.deviceName)
        assertEquals(qr, target.pairing)
    }

    @Test
    fun rejectsMalformedOrNonBifrostUris() {
        assertNull(NfcTapPayload.parseUri(null))
        assertNull(NfcTapPayload.parseUri(""))
        assertNull(NfcTapPayload.parseUri("https://example.com"))
        assertNull(NfcTapPayload.parseUri("bifrost://tap"))
        assertNull(NfcTapPayload.parseUri("bifrost://tap?name=NoId"))
    }

    @Test
    fun hceApduSelectAndMultiChunkReadRoundTrip() {
        val select = NfcTapPayload.buildSelectAidApdu()
        assertTrue(NfcTapPayload.isSelectAidApdu(select))
        assertFalse(NfcTapPayload.isSelectAidApdu(byteArrayOf(0x00, 0xA4.toByte(), 0x04, 0x00, 0x01, 0x00)))

        // Simulate a 450-byte payload spanning 3 APDU chunks (200 + 200 + 50)
        val longText = "bifrost://pair?data=" + "A".repeat(430)
        val fullBytes = longText.toByteArray(Charsets.UTF_8)

        val reassembled = ByteArrayOutputStream()
        var chunkIdx = 0
        while (true) {
            val resp = NfcTapPayload.buildChunkResponse(fullBytes, chunkIdx)
            assertTrue(NfcTapPayload.isStatusOk(resp))
            val body = NfcTapPayload.stripStatusBytes(resp)
            assertTrue(body.isNotEmpty())
            val hasMore = body[0] == 0x01.toByte()
            if (body.size > 1) {
                reassembled.write(body, 1, body.size - 1)
            }
            if (!hasMore) break
            chunkIdx++
        }
        assertEquals(2, chunkIdx)
        assertArrayEquals(fullBytes, reassembled.toByteArray())
    }

    @Test
    fun pushPeerIdApduEncodesDeviceIdCleanly() {
        val apdu = NfcTapPayload.buildPushPeerIdApdu("dev-android-42")
        assertEquals(NfcTapPayload.INS_PUSH_PEER_ID, apdu[1])
        val len = apdu[4].toInt() and 0xFF
        val decoded = String(apdu, 5, len, Charsets.UTF_8)
        assertEquals("dev-android-42", decoded)
    }

    @Test
    fun shizukuClipboardModePreferenceRoundTrips() {
        assertEquals(ClipboardModePreference.SHIZUKU, ClipboardModePreference.fromId("shizuku"))
        assertEquals(ClipboardModePreference.AUTO, ClipboardModePreference.fromId("auto"))
        assertEquals(ClipboardModePreference.AUTO, ClipboardModePreference.fromId("unknown"))
        assertNotNull(ClipboardModePreference.SHIZUKU.label)
    }
}
