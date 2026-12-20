package com.bifrost.app.crypto

import com.bifrost.app.protocol.BifrostConstants
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class BifrostCryptoTest {
    @Test
    fun deterministicSection7CrossLanguageVector() {
        val pairingKey = "bifrost-test-psk-2026"
        val clientDeviceId = "dev-client-a"
        val serverDeviceId = "dev-server-b"
        val clientPriv = ByteArray(32) { 0x11.toByte() }
        val serverPriv = ByteArray(32) { 0x22.toByte() }
        val clientNonce = ByteArray(32) { 0x33.toByte() }
        val serverNonce = ByteArray(32) { 0x44.toByte() }
        val frameKind = BifrostConstants.FRAME_KIND_CONTROL
        val frameBody = """{"hello":1}""".toByteArray(Charsets.UTF_8)

        val psk = BifrostCrypto.derivePsk(pairingKey)
        val clientPub = BifrostCrypto.x25519PublicFromPrivate(clientPriv)
        val serverPub = BifrostCrypto.x25519PublicFromPrivate(serverPriv)

        val ecdhClient = BifrostCrypto.x25519SharedSecret(clientPriv, serverPub)
        val ecdhServer = BifrostCrypto.x25519SharedSecret(serverPriv, clientPub)
        assertArrayEquals("X25519 ECDH must be symmetric", ecdhClient, ecdhServer)

        val keys = BifrostCrypto.deriveSessionKeys(
            ecdhShared = ecdhClient,
            psk = psk,
            clientNonce = clientNonce,
            serverNonce = serverNonce,
        )
        val transcript = BifrostCrypto.computeTranscriptHash(
            clientDeviceId = clientDeviceId,
            serverDeviceId = serverDeviceId,
            clientPub = clientPub,
            serverPub = serverPub,
            clientNonce = clientNonce,
            serverNonce = serverNonce,
        )
        val serverTag = BifrostCrypto.computeAuthTag(
            authKey = keys.authKey,
            label = BifrostCrypto.SERVER_CONFIRM_LABEL,
            transcript = transcript,
        )
        val clientTag = BifrostCrypto.computeAuthTag(
            authKey = keys.authKey,
            label = BifrostCrypto.CLIENT_CONFIRM_LABEL,
            transcript = transcript,
        )

        assertTrue(
            BifrostCrypto.verifyAuthTag(
                keys.authKey,
                BifrostCrypto.SERVER_CONFIRM_LABEL,
                transcript,
                serverTag,
            )
        )
        assertTrue(
            BifrostCrypto.verifyAuthTag(
                keys.authKey,
                BifrostCrypto.CLIENT_CONFIRM_LABEL,
                transcript,
                clientTag,
            )
        )

        val clientCipher = FrameCipher.newClient(keys)
        val serverCipher = FrameCipher.newServer(keys)
        val seq0WireFrame = clientCipher.sealFrame(frameKind, frameBody)

        // Wire frame layout: 8B seq + 1B kind + 11B body + 16B GCM tag = 36 bytes
        assertEquals(8 + 1 + frameBody.size + 16, seq0WireFrame.size)

        val (openedKind, openedBody) = serverCipher.openFrame(seq0WireFrame)
        assertEquals(frameKind, openedKind)
        assertArrayEquals(frameBody, openedBody)

        // Verify exact Section 7.1 deterministic cross-language vector from docs/PROTOCOL.md
        assertEquals("1fc060babb16549c49de641b92964b553d6492445d4b913d34e9ce2eeb16fbcd", BifrostCrypto.toHexLower(psk))
        assertEquals("7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13", BifrostCrypto.toHexLower(clientPub))
        assertEquals("0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f20", BifrostCrypto.toHexLower(serverPub))
        assertEquals("9e004098efc091d4ec2663b4e9f5cfd4d7064571690b4bea97ab146ab9f35056", BifrostCrypto.toHexLower(ecdhClient))
        assertEquals("f966f6dd2ee4187f12be815d61f30577776d90a12af94a7e52a58a3fc76bae7c", BifrostCrypto.toHexLower(keys.c2sKey))
        assertEquals("571ea0db3def3e1c0579d32dcfbbed06ceb018df4aae490a3679624c9b5baf52", BifrostCrypto.toHexLower(keys.s2cKey))
        assertEquals("612fb95990a7c77108c8d688a6c9fd4daf1dd5e5c14c58fe6f9ea3f8b87724ad", BifrostCrypto.toHexLower(keys.authKey))
        assertEquals("f8c45e37b966c274beb4bfbbec98018f877ee0b947644264cd95a87b76808fdc", BifrostCrypto.toHexLower(transcript))
        assertEquals("eeb9dc99f83a9952b58e43c165056f0ed19e7b045f1d2d8309950fcda0e2f7c2", BifrostCrypto.toHexLower(serverTag))
        assertEquals("1597382b146312137c860dc7f65f805c728a55c61b2db21a9a485cbc564effc1", BifrostCrypto.toHexLower(clientTag))
        assertEquals("0000000000000000267edbd527333383061cb2eb8aca8a54180191bfe0f632d672598b0d", BifrostCrypto.toHexLower(seq0WireFrame))
    }

    @Test
    fun bidirectionalFrameCipherRoundTripAndSecurityChecks() {
        val psk = BifrostCrypto.derivePsk("  bifrost-test-psk-2026  ")
        assertArrayEquals(BifrostCrypto.derivePsk("bifrost-test-psk-2026"), psk)

        val clientPriv = BifrostCrypto.generateX25519PrivateKey()
        val serverPriv = BifrostCrypto.generateX25519PrivateKey()
        val shared = BifrostCrypto.x25519SharedSecret(
            clientPriv,
            BifrostCrypto.x25519PublicFromPrivate(serverPriv),
        )
        val keys = BifrostCrypto.deriveSessionKeys(
            ecdhShared = shared,
            psk = psk,
            clientNonce = BifrostCrypto.randomBytes(32),
            serverNonce = BifrostCrypto.randomBytes(32),
        )

        val client = FrameCipher.newClient(keys)
        val server = FrameCipher.newServer(keys)

        // Multiple sequential frames C -> S and S -> C
        val f0 = client.sealFrame(BifrostConstants.FRAME_KIND_CONTROL, "msg-0".toByteArray())
        val f1 = client.sealFrame(BifrostConstants.FRAME_KIND_FILE_CHUNK, byteArrayOf(1, 2, 3, 4))
        val s0 = server.sealFrame(BifrostConstants.FRAME_KIND_CONTROL, "srv-0".toByteArray())

        assertEquals("msg-0", server.openFrame(f0).second.toString(Charsets.UTF_8))
        assertArrayEquals(byteArrayOf(1, 2, 3, 4), server.openFrame(f1).second)
        assertEquals("srv-0", client.openFrame(s0).second.toString(Charsets.UTF_8))

        // Replay of f0 must fail
        try {
            server.openFrame(f0)
            fail("Expected replay rejection")
        } catch (_: BifrostCryptoException) {
            // Expected
        }

        // Out-of-order frame (seq=3 when expecting seq=2) must fail
        val f2 = client.sealFrame(BifrostConstants.FRAME_KIND_CONTROL, "msg-2".toByteArray())
        val f3 = client.sealFrame(BifrostConstants.FRAME_KIND_CONTROL, "msg-3".toByteArray())
        try {
            server.openFrame(f3)
            fail("Expected out-of-order rejection")
        } catch (_: BifrostCryptoException) {
            // Expected
        }

        // Tampered ciphertext byte must fail AEAD auth
        val tampered = f2.copyOf()
        tampered[tampered.size - 1] = (tampered[tampered.size - 1].toInt() xor 0xFF).toByte()
        try {
            server.openFrame(tampered)
            fail("Expected tampered ciphertext rejection")
        } catch (_: BifrostCryptoException) {
            // Expected
        }

        // Original f2 still succeeds because failed attempts did not advance expectedRxSeq
        assertEquals("msg-2", server.openFrame(f2).second.toString(Charsets.UTF_8))
        assertEquals("msg-3", server.openFrame(f3).second.toString(Charsets.UTF_8))

        // v2 video frame kinds 0x03 (screen) and 0x04 (camera) must seal & open cleanly
        val screenWire = client.sealFrame(BifrostConstants.FRAME_KIND_SCREEN_FRAME, byteArrayOf(0xFF.toByte(), 0xD8.toByte()))
        val cameraWire = client.sealFrame(BifrostConstants.FRAME_KIND_CAMERA_FRAME, byteArrayOf(0xFF.toByte(), 0xD9.toByte()))
        val (k3, b3) = server.openFrame(screenWire)
        val (k4, b4) = server.openFrame(cameraWire)
        assertEquals(BifrostConstants.FRAME_KIND_SCREEN_FRAME, k3)
        assertArrayEquals(byteArrayOf(0xFF.toByte(), 0xD8.toByte()), b3)
        assertEquals(BifrostConstants.FRAME_KIND_CAMERA_FRAME, k4)
        assertArrayEquals(byteArrayOf(0xFF.toByte(), 0xD9.toByte()), b4)

        // Unknown frame kind must be rejected
        try {
            client.sealFrame(0x05, byteArrayOf(1))
            fail("Expected rejection for unknown frame kind 0x05")
        } catch (_: BifrostCryptoException) {
            // Expected
        }
    }

    @Test
    fun rejectsLowOrderAllZeroX25519PublicKeyAndBadAuthTag() {
        val priv = ByteArray(32) { 0x11.toByte() }
        val allZeroPub = ByteArray(32) { 0x00 }
        try {
            BifrostCrypto.x25519SharedSecret(priv, allZeroPub)
            fail("Expected low-order X25519 rejection")
        } catch (_: BifrostCryptoException) {
            // Expected
        }

        val authKey = ByteArray(32) { 0x55.toByte() }
        val transcript = ByteArray(32) { 0x66.toByte() }
        val wrongTag = ByteArray(32) { 0x77.toByte() }
        assertFalse(
            BifrostCrypto.verifyAuthTag(
                authKey,
                BifrostCrypto.SERVER_CONFIRM_LABEL,
                transcript,
                wrongTag,
            )
        )
    }
}
