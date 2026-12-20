package com.bifrost.app.crypto

import com.bifrost.app.protocol.BifrostConstants
import org.bouncycastle.math.ec.rfc7748.X25519
import java.nio.ByteBuffer
import java.security.GeneralSecurityException
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

class BifrostCryptoException(message: String, cause: Throwable? = null) : Exception(message, cause)

data class SessionKeys(
    val c2sKey: ByteArray,
    val s2cKey: ByteArray,
    val authKey: ByteArray,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is SessionKeys) return false
        return c2sKey.contentEquals(other.c2sKey) &&
            s2cKey.contentEquals(other.s2cKey) &&
            authKey.contentEquals(other.authKey)
    }

    override fun hashCode(): Int {
        var result = c2sKey.contentHashCode()
        result = 31 * result + s2cKey.contentHashCode()
        result = 31 * result + authKey.contentHashCode()
        return result
    }
}

object BifrostCrypto {
    private val HEX_CHARS = "0123456789abcdef".toCharArray()
    private val secureRandom = SecureRandom()

    const val SERVER_CONFIRM_LABEL = "server-confirm"
    const val CLIENT_CONFIRM_LABEL = "client-confirm"

    fun sha256(data: ByteArray): ByteArray =
        MessageDigest.getInstance("SHA-256").digest(data)

    fun sha256Hex(data: ByteArray): String = toHexLower(sha256(data))

    fun derivePsk(pairingKey: String): ByteArray =
        sha256(pairingKey.trim().toByteArray(Charsets.UTF_8))

    fun randomBytes(length: Int): ByteArray =
        ByteArray(length).also { secureRandom.nextBytes(it) }

    fun generatePairingKeyHex(): String = toHexLower(randomBytes(32))

    fun generateX25519PrivateKey(random: SecureRandom = secureRandom): ByteArray {
        val priv = ByteArray(X25519.SCALAR_SIZE)
        X25519.generatePrivateKey(random, priv)
        return priv
    }

    fun x25519PublicFromPrivate(privateKey: ByteArray): ByteArray {
        require(privateKey.size == X25519.SCALAR_SIZE) {
            "X25519 private key must be 32 bytes, got ${privateKey.size}"
        }
        val pub = ByteArray(X25519.POINT_SIZE)
        X25519.generatePublicKey(privateKey, 0, pub, 0)
        return pub
    }

    fun x25519SharedSecret(privateKey: ByteArray, peerPublicKey: ByteArray): ByteArray {
        require(privateKey.size == X25519.SCALAR_SIZE) {
            "X25519 private key must be 32 bytes, got ${privateKey.size}"
        }
        require(peerPublicKey.size == X25519.POINT_SIZE) {
            "X25519 public key must be 32 bytes, got ${peerPublicKey.size}"
        }
        val shared = ByteArray(X25519.POINT_SIZE)
        val nonZero = X25519.calculateAgreement(privateKey, 0, peerPublicKey, 0, shared, 0)
        var acc = 0
        for (b in shared) {
            acc = acc or (b.toInt() and 0xFF)
        }
        if (!nonZero || acc == 0) {
            throw BifrostCryptoException("Low-order X25519 shared secret rejected")
        }
        return shared
    }

    fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }

    fun hkdfSha256Extract(salt: ByteArray, ikm: ByteArray): ByteArray =
        hmacSha256(salt, ikm)

    fun hkdfSha256Expand32(prk: ByteArray, info: String): ByteArray {
        val infoBytes = info.toByteArray(Charsets.UTF_8)
        val input = ByteArray(infoBytes.size + 1)
        System.arraycopy(infoBytes, 0, input, 0, infoBytes.size)
        input[infoBytes.size] = 0x01
        return hmacSha256(prk, input)
    }

    fun deriveSessionKeys(
        ecdhShared: ByteArray,
        psk: ByteArray,
        clientNonce: ByteArray,
        serverNonce: ByteArray,
    ): SessionKeys {
        require(ecdhShared.size == 32) { "ecdhShared must be 32 bytes" }
        require(psk.size == 32) { "psk must be 32 bytes" }
        require(clientNonce.size == 32) { "clientNonce must be 32 bytes" }
        require(serverNonce.size == 32) { "serverNonce must be 32 bytes" }

        val ikm = ByteArray(64)
        System.arraycopy(ecdhShared, 0, ikm, 0, 32)
        System.arraycopy(psk, 0, ikm, 32, 32)

        val salt = ByteArray(64)
        System.arraycopy(clientNonce, 0, salt, 0, 32)
        System.arraycopy(serverNonce, 0, salt, 32, 32)

        val prk = hkdfSha256Extract(salt, ikm)
        return SessionKeys(
            c2sKey = hkdfSha256Expand32(prk, "bifrost-v1-c2s"),
            s2cKey = hkdfSha256Expand32(prk, "bifrost-v1-s2c"),
            authKey = hkdfSha256Expand32(prk, "bifrost-v1-auth"),
        )
    }

    fun computeTranscriptHash(
        clientDeviceId: String,
        serverDeviceId: String,
        clientPub: ByteArray,
        serverPub: ByteArray,
        clientNonce: ByteArray,
        serverNonce: ByteArray,
    ): ByteArray {
        require(clientPub.size == 32) { "clientPub must be 32 bytes" }
        require(serverPub.size == 32) { "serverPub must be 32 bytes" }
        require(clientNonce.size == 32) { "clientNonce must be 32 bytes" }
        require(serverNonce.size == 32) { "serverNonce must be 32 bytes" }

        val digest = MessageDigest.getInstance("SHA-256")
        digest.update("bifrost-v1".toByteArray(Charsets.UTF_8))
        digest.update(clientDeviceId.toByteArray(Charsets.UTF_8))
        digest.update(":".toByteArray(Charsets.UTF_8))
        digest.update(serverDeviceId.toByteArray(Charsets.UTF_8))
        digest.update(clientPub)
        digest.update(serverPub)
        digest.update(clientNonce)
        digest.update(serverNonce)
        return digest.digest()
    }

    fun computeAuthTag(authKey: ByteArray, label: String, transcript: ByteArray): ByteArray {
        require(authKey.size == 32) { "authKey must be 32 bytes" }
        require(transcript.size == 32) { "transcript must be 32 bytes" }
        val labelBytes = label.toByteArray(Charsets.UTF_8)
        val data = ByteArray(labelBytes.size + transcript.size)
        System.arraycopy(labelBytes, 0, data, 0, labelBytes.size)
        System.arraycopy(transcript, 0, data, labelBytes.size, transcript.size)
        return hmacSha256(authKey, data)
    }

    fun verifyAuthTag(
        authKey: ByteArray,
        label: String,
        transcript: ByteArray,
        expectedTag: ByteArray,
    ): Boolean {
        if (expectedTag.size != 32) return false
        val computed = computeAuthTag(authKey, label, transcript)
        return MessageDigest.isEqual(computed, expectedTag)
    }

    fun toHexLower(bytes: ByteArray): String {
        val out = CharArray(bytes.size * 2)
        for (i in bytes.indices) {
            val v = bytes[i].toInt() and 0xFF
            out[i * 2] = HEX_CHARS[v ushr 4]
            out[i * 2 + 1] = HEX_CHARS[v and 0x0F]
        }
        return String(out)
    }

    fun fromHex(hex: String, expectedBytes: Int? = null): ByteArray {
        if (hex.length % 2 != 0) {
            throw BifrostCryptoException("Hex string has odd length: ${hex.length}")
        }
        val len = hex.length / 2
        if (expectedBytes != null && len != expectedBytes) {
            throw BifrostCryptoException("Expected $expectedBytes bytes from hex, got $len")
        }
        val out = ByteArray(len)
        for (i in 0 until len) {
            val hi = Character.digit(hex[i * 2], 16)
            val lo = Character.digit(hex[i * 2 + 1], 16)
            if (hi == -1 || lo == -1) {
                throw BifrostCryptoException("Invalid hex character at index ${i * 2}")
            }
            out[i] = ((hi shl 4) or lo).toByte()
        }
        return out
    }
}

class FrameCipher private constructor(
    private val txKey: SecretKeySpec,
    private val rxKey: SecretKeySpec,
) {
    private val txLock = Any()
    private val rxLock = Any()
    private var txSeq: ULong = 0uL
    private var expectedRxSeq: ULong = 0uL

    companion object {
        private const val SEQ_BYTES = 8
        private const val GCM_TAG_BYTES = 16
        private const val GCM_TAG_BITS = 128
        private const val MIN_WIRE_FRAME_BYTES = SEQ_BYTES + 1 + GCM_TAG_BYTES

        fun newClient(keys: SessionKeys): FrameCipher = FrameCipher(
            txKey = SecretKeySpec(keys.c2sKey.copyOf(), "AES"),
            rxKey = SecretKeySpec(keys.s2cKey.copyOf(), "AES"),
        )

        fun newServer(keys: SessionKeys): FrameCipher = FrameCipher(
            txKey = SecretKeySpec(keys.s2cKey.copyOf(), "AES"),
            rxKey = SecretKeySpec(keys.c2sKey.copyOf(), "AES"),
        )

        private fun ulongToBe8(value: ULong): ByteArray {
            val buf = ByteBuffer.allocate(8)
            buf.putLong(value.toLong())
            return buf.array()
        }

        private fun be8ToULong(bytes: ByteArray, offset: Int = 0): ULong {
            return ByteBuffer.wrap(bytes, offset, 8).long.toULong()
        }

        private fun buildNonce(seqBe8: ByteArray): ByteArray {
            val nonce = ByteArray(12)
            // First 4 bytes remain 0x00, followed by 8-byte big-endian sequence number.
            System.arraycopy(seqBe8, 0, nonce, 4, 8)
            return nonce
        }

        private fun isValidFrameKind(frameKind: Byte): Boolean =
            frameKind == BifrostConstants.FRAME_KIND_CONTROL ||
                frameKind == BifrostConstants.FRAME_KIND_FILE_CHUNK ||
                frameKind == BifrostConstants.FRAME_KIND_SCREEN_FRAME ||
                frameKind == BifrostConstants.FRAME_KIND_CAMERA_FRAME
    }

    fun sealFrame(frameKind: Byte, body: ByteArray): ByteArray = synchronized(txLock) {
        if (!isValidFrameKind(frameKind)) {
            throw BifrostCryptoException("Unsupported frame kind: 0x%02x".format(frameKind))
        }
        if (txSeq == ULong.MAX_VALUE) {
            throw BifrostCryptoException("TX sequence number exhausted")
        }

        val plaintextLen = 1 + body.size
        val wireLen = SEQ_BYTES + plaintextLen + GCM_TAG_BYTES
        if (wireLen > BifrostConstants.MAX_FRAME_BYTES) {
            throw BifrostCryptoException("Frame exceeds MAX_FRAME_BYTES: $wireLen")
        }

        val seqBe8 = ulongToBe8(txSeq)
        val nonce = buildNonce(seqBe8)

        val plaintext = ByteArray(plaintextLen)
        plaintext[0] = frameKind
        System.arraycopy(body, 0, plaintext, 1, body.size)

        val ciphertextWithTag = try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, txKey, GCMParameterSpec(GCM_TAG_BITS, nonce))
            cipher.updateAAD(seqBe8)
            cipher.doFinal(plaintext)
        } catch (e: GeneralSecurityException) {
            throw BifrostCryptoException("AES-256-GCM encryption failed", e)
        }

        txSeq += 1uL

        val wire = ByteArray(SEQ_BYTES + ciphertextWithTag.size)
        System.arraycopy(seqBe8, 0, wire, 0, SEQ_BYTES)
        System.arraycopy(ciphertextWithTag, 0, wire, SEQ_BYTES, ciphertextWithTag.size)
        return wire
    }

    fun openFrame(wireBytes: ByteArray): Pair<Byte, ByteArray> = synchronized(rxLock) {
        if (wireBytes.size < MIN_WIRE_FRAME_BYTES) {
            throw BifrostCryptoException("Wire frame too short: ${wireBytes.size} bytes")
        }
        if (wireBytes.size > BifrostConstants.MAX_FRAME_BYTES) {
            throw BifrostCryptoException("Wire frame exceeds MAX_FRAME_BYTES: ${wireBytes.size}")
        }

        val seqBe8 = wireBytes.copyOfRange(0, SEQ_BYTES)
        val wireSeq = be8ToULong(seqBe8)
        if (wireSeq != expectedRxSeq) {
            throw BifrostCryptoException(
                "Out-of-order or replayed frame: expected seq=$expectedRxSeq, got seq=$wireSeq"
            )
        }

        val nonce = buildNonce(seqBe8)
        val plaintext = try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, rxKey, GCMParameterSpec(GCM_TAG_BITS, nonce))
            cipher.updateAAD(seqBe8)
            cipher.doFinal(wireBytes, SEQ_BYTES, wireBytes.size - SEQ_BYTES)
        } catch (e: GeneralSecurityException) {
            throw BifrostCryptoException("AES-256-GCM authentication/decryption failed", e)
        }

        if (plaintext.isEmpty()) {
            throw BifrostCryptoException("Decrypted frame plaintext is empty")
        }

        val frameKind = plaintext[0]
        if (!isValidFrameKind(frameKind)) {
            throw BifrostCryptoException("Unknown frame kind: 0x%02x".format(frameKind))
        }

        expectedRxSeq += 1uL
        val body = plaintext.copyOfRange(1, plaintext.size)
        return frameKind to body
    }
}
