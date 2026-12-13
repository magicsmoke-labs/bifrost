package com.bifrost.app.clipboard

import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.PacketPayload
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.fail
import org.junit.Test
import java.util.Base64

class ClipboardTrackerTest {
    @Test
    fun suppressesSelfEchoAndReEncodedPngPixelAliasWithinTtl() {
        var nowMs = 1_000L
        val tracker = ClipboardTracker("dev-android", clockMs = { nowMs })

        val remotePngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 1, 2, 3, 4)
        val remoteHash = BifrostCrypto.sha256Hex(remotePngBytes)
        val remoteUpdate = PacketPayload.ClipboardUpdate(
            mimeType = "image/png",
            sha256 = remoteHash,
            byteLen = remotePngBytes.size,
            dataB64 = Base64.getEncoder().encodeToString(remotePngBytes),
        )

        val toWrite = tracker.onRemoteUpdate("dev-windows", 5L, remoteUpdate)
        assertNotNull(toWrite)
        assertEquals(6L, tracker.currentLamport())

        // OS adapter registers decoded RGBA8 pixel alias hash after writing PNG to OS clipboard
        val rgbaPixels = byteArrayOf(10, 20, 30, 255.toByte(), 40, 50, 60, 255.toByte())
        val pixelAlias = ClipboardTracker.computeRgbaPixelHash(2, 1, rgbaPixels)
        tracker.registerOsPixelAlias(pixelAlias)

        // 1) Exact byte echo must be suppressed without bumping Lamport clock
        assertNull(tracker.onLocalChange(ClipboardMime.IMAGE_PNG, remotePngBytes, pixelAlias))
        assertEquals(6L, tracker.currentLamport())

        // 2) OS re-encoded PNG (different compressed bytes, SAME decoded RGBA8 pixels) must also be suppressed!
        val reEncodedPngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 9, 9, 9, 9, 9)
        nowMs += 1_500L
        assertNull(tracker.onLocalChange(ClipboardMime.IMAGE_PNG, reEncodedPngBytes, pixelAlias))
        assertEquals(6L, tracker.currentLamport())

        // 3) After 5s TTL expires, a new local image with different hash is emitted normally
        nowMs += 6_000L
        val emitted = tracker.onLocalChange(ClipboardMime.IMAGE_PNG, reEncodedPngBytes, pixelAlias)
        assertNotNull(emitted)
        assertEquals(7L, emitted!!.first)
    }

    @Test
    fun enforcesEightMibLimitForLocalAndRemotePayloads() {
        val tracker = ClipboardTracker("dev-android")
        val oversized = ByteArray(BifrostConstants.MAX_CLIPBOARD_BYTES + 1) { 0x41 }

        // Local oversized payload is ignored
        assertNull(tracker.onLocalChange(ClipboardMime.PLAIN_TEXT, oversized))
        assertEquals(0L, tracker.currentLamport())

        // Remote oversized payload is rejected
        val badPayload = PacketPayload.ClipboardUpdate(
            mimeType = "text/plain",
            sha256 = BifrostCrypto.sha256Hex(oversized),
            byteLen = oversized.size,
            dataB64 = Base64.getEncoder().encodeToString(oversized),
        )
        try {
            tracker.onRemoteUpdate("dev-linux", 1L, badPayload)
            fail("Expected ClipboardValidationException for > 8 MiB payload")
        } catch (_: ClipboardValidationException) {
            // Expected
        }
    }

    @Test
    fun totalOrderingConvergesAcrossThreeNodesOnConcurrentTie() {
        val nodeA = ClipboardTracker("dev-a")
        val nodeB = ClipboardTracker("dev-b")
        val nodeC = ClipboardTracker("dev-c")

        // Concurrent local copies on A and B both get lamport_ts = 1
        val (tsA, payloadA) = nodeA.onLocalChange(ClipboardMime.PLAIN_TEXT, "from-A".toByteArray())!!
        val (tsB, payloadB) = nodeB.onLocalChange(ClipboardMime.PLAIN_TEXT, "from-B".toByteArray())!!
        assertEquals(1L, tsA)
        assertEquals(1L, tsB)

        // Node C receives A then B; Node A receives B; Node B receives A.
        // Because (1, "dev-b") > (1, "dev-a"), ALL THREE nodes MUST converge on "from-B"!
        val c1 = nodeC.onRemoteUpdate("dev-a", tsA, payloadA)
        val c2 = nodeC.onRemoteUpdate("dev-b", tsB, payloadB)
        assertNotNull(c1)
        assertNotNull(c2)

        val aFromB = nodeA.onRemoteUpdate("dev-b", tsB, payloadB)
        assertNotNull(aFromB)

        val bFromA = nodeB.onRemoteUpdate("dev-a", tsA, payloadA)
        assertNull("Node B already holds winning (1, dev-b), must reject losing (1, dev-a)", bFromA)

        assertEquals(payloadB.sha256, nodeA.currentState()!!.sha256)
        assertEquals(payloadB.sha256, nodeB.currentState()!!.sha256)
        assertEquals(payloadB.sha256, nodeC.currentState()!!.sha256)
    }
}
