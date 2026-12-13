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

        // Emit deterministic vector hex values for Rust <-> Kotlin cross-verification
        println("BIFROST_VECTOR_PSK=${BifrostCrypto.toHexLower(psk)}")
        println("BIFROST_VECTOR_CLIENT_PUB=${BifrostCrypto.toHexLower(clientPub)}")
        println("BIFROST_VECTOR_SERVER_PUB=${BifrostCrypto.toHexLower(serverPub)}")
        println("BIFROST_VECTOR_ECDH_SHARED=${BifrostCrypto.toHexLower(ecdhClient)}")
        println("BIFROST_VECTOR_C2S_KEY=${BifrostCrypto.toHexLower(keys.c2sKey)}")
        println("BIFROST_VECTOR_S2C_KEY=${BifrostCrypto.toHexLower(keys.s2cKey)}")
        println("BIFROST_VECTOR_AUTH_KEY=${BifrostCrypto.toHexLower(keys.authKey)}")
        println("BIFROST_VECTOR_TRANSCRIPT=${BifrostCrypto.toHexLower(transcript)}")
        println("BIFROST_VECTOR_SERVER_TAG=${BifrostCrypto.toHexLower(serverTag)}")
        println("BIFROST_VECTOR_CLIENT_TAG=${BifrostCrypto.toHexLower(clientTag)}")
        println("BIFROST_VECTOR_SEQ0_FRAME=${BifrostCrypto.toHexLower(seq0WireFrame)}")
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
