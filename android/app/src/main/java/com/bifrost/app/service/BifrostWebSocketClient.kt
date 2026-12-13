package com.bifrost.app.service

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.util.Log
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.crypto.FrameCipher
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.BifrostJson
import com.bifrost.app.protocol.FileChunkFrame
import com.bifrost.app.protocol.HandshakeMessage
import com.bifrost.app.protocol.PacketEnvelope
import com.bifrost.app.protocol.PacketPayload
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

/**
 * Battery-optimized encrypted WebSocket client implementing the Bifrost v1 wire protocol:
 * - Mutual X25519 + PSK + HKDF-SHA256 3-step handshake (10s timeout)
 * - Directional AES-256-GCM binary framing with strict monotonic 64-bit sequence numbers
 * - Multi-endpoint round-robin failover (LAN + Tailscale)
 * - ConnectivityManager.NetworkCallback gating (zero wakeups when offline)
 * - Exponential backoff (2s..120s)
 * - Adaptive encrypted protocol ping/pong (60s screen-on, 120s screen-off)
 */
class BifrostWebSocketClient(
    private val context: Context,
    private val scope: CoroutineScope,
    private val callbacks: Callbacks,
) {
    interface Callbacks {
        fun onConnectionStateChanged(state: ConnectionState)
        fun onHandshakeCompleted(endpoint: String, serverDeviceId: String)
        fun onControlEnvelope(envelope: PacketEnvelope)
        fun onFileChunk(chunk: FileChunkFrame)
        fun nextLamportTs(): Long
        fun localDeviceId(): String
    }

    companion object {
        private const val TAG = "BifrostWS"
        private const val INITIAL_BACKOFF_MS = 2_000L
        private const val MAX_BACKOFF_MS = 120_000L
        private const val HEARTBEAT_SCREEN_ON_MS = 60_000L
        private const val HEARTBEAT_SCREEN_OFF_MS = 120_000L
        private const val MAX_SEEN_MSG_IDS = 4_096
        private const val MAX_SEND_QUEUE_BYTES = 4L * 1024L * 1024L
    }

    private val okHttpClient = OkHttpClient.Builder()
        .connectTimeout(8, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS) // Long-lived WebSocket
        .writeTimeout(15, TimeUnit.SECONDS)
        .retryOnConnectionFailure(false)
        .build()

    private val connectivityManager =
        context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager

    private val networkAvailable = MutableStateFlow(checkNetworkNow())
    private var networkCallbackRegistered = false

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            networkAvailable.value = true
        }

        override fun onLost(network: Network) {
            networkAvailable.value = checkNetworkNow()
        }

        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            networkAvailable.value = checkNetworkNow()
        }
    }

    private var connectionLoopJob: Job? = null
    private var heartbeatJob: Job? = null
    private val pingSeq = AtomicLong(0L)

    @Volatile
    private var screenOn: Boolean = true

    @Volatile
    private var activeWebSocket: WebSocket? = null

    @Volatile
    private var activeCipher: FrameCipher? = null

    @Volatile
    private var handshakeComplete: Boolean = false

    private val seenLock = Any()
    private val seenMsgIds = LinkedHashSet<String>()

    fun setScreenOn(isOn: Boolean) {
        screenOn = isOn
    }

    fun isConnected(): Boolean = handshakeComplete && activeWebSocket != null && activeCipher != null

    fun start(endpoints: List<String>, pairingKey: String) {
        stop()
        if (endpoints.isEmpty() || pairingKey.isBlank()) {
            callbacks.onConnectionStateChanged(ConnectionState.Disconnected)
            return
        }

        registerNetworkCallback()
        connectionLoopJob = scope.launch(Dispatchers.IO) {
            var endpointIdx = 0
            var backoffMs = INITIAL_BACKOFF_MS

            while (isActive) {
                if (!networkAvailable.value) {
                    callbacks.onConnectionStateChanged(ConnectionState.WaitingForNetwork())
                    networkAvailable.first { it }
                    backoffMs = INITIAL_BACKOFF_MS
                }

                val endpoint = endpoints[endpointIdx % endpoints.size]
                endpointIdx++

                val sessionStartMs = System.currentTimeMillis()
                val handshakeSucceeded = runSingleSession(endpoint, pairingKey)

                val sessionDurationMs = System.currentTimeMillis() - sessionStartMs
                backoffMs = if (handshakeSucceeded && sessionDurationMs > 15_000L) {
                    INITIAL_BACKOFF_MS
                } else {
                    (backoffMs * 2L).coerceAtMost(MAX_BACKOFF_MS)
                }

                if (isActive) {
                    callbacks.onConnectionStateChanged(ConnectionState.Disconnected)
                    delay(backoffMs)
                }
            }
        }
    }

    fun stop() {
        connectionLoopJob?.cancel()
        connectionLoopJob = null
        heartbeatJob?.cancel()
        heartbeatJob = null
        handshakeComplete = false
        activeCipher = null
        runCatching { activeWebSocket?.close(1000, "Service stopped") }
        activeWebSocket = null
        unregisterNetworkCallback()
        synchronized(seenLock) { seenMsgIds.clear() }
        callbacks.onConnectionStateChanged(ConnectionState.Disconnected)
    }

    fun sendControlEnvelope(envelope: PacketEnvelope): Boolean {
        val ws = activeWebSocket ?: return false
        val cipher = activeCipher ?: return false
        if (!handshakeComplete) return false

        return try {
            val jsonBytes = BifrostJson.encodeToString(PacketEnvelope.serializer(), envelope)
                .toByteArray(Charsets.UTF_8)
            val encrypted = cipher.sealFrame(BifrostConstants.FRAME_KIND_CONTROL, jsonBytes)
            ws.send(encrypted.toByteString())
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to encrypt/send control envelope", t)
            ws.close(BifrostConstants.CLOSE_PROTOCOL_VIOLATION, "Encrypt failure")
            false
        }
    }

    suspend fun sendFileChunk(chunk: FileChunkFrame): Boolean {
        val ws = activeWebSocket ?: return false
        val cipher = activeCipher ?: return false
        if (!handshakeComplete) return false

        // Backpressure so streaming large files stays O(chunkSize) RAM on Android.
        var waited = 0
        while (ws.queueSize() > MAX_SEND_QUEUE_BYTES && waited < 200) {
            delay(25L)
            waited++
            if (!handshakeComplete || activeWebSocket !== ws) return false
        }

        return try {
            val body = chunk.encodeBody()
            val encrypted = cipher.sealFrame(BifrostConstants.FRAME_KIND_FILE_CHUNK, body)
            ws.send(encrypted.toByteString())
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to encrypt/send file chunk", t)
            ws.close(BifrostConstants.CLOSE_PROTOCOL_VIOLATION, "Chunk encrypt failure")
            false
        }
    }

    private suspend fun runSingleSession(endpoint: String, pairingKey: String): Boolean {
        callbacks.onConnectionStateChanged(ConnectionState.Connecting(endpoint))

        val localDeviceId = callbacks.localDeviceId()
        val psk = BifrostCrypto.derivePsk(pairingKey)
        val clientPriv = BifrostCrypto.generateX25519PrivateKey()
        val clientPub = BifrostCrypto.x25519PublicFromPrivate(clientPriv)
        val clientNonce = BifrostCrypto.randomBytes(32)

        val sessionClosed = CompletableDeferred<Boolean>()
        val handshakeDone = CompletableDeferred<Boolean>()

        val request = try {
            Request.Builder().url(endpoint).build()
        } catch (t: Throwable) {
            Log.e(TAG, "Invalid WebSocket URL: $endpoint", t)
            return false
        }

        val listener = object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                activeWebSocket = webSocket
                handshakeComplete = false
                activeCipher = null

                val hello = HandshakeMessage.Hello(
                    version = BifrostConstants.PROTOCOL_VERSION,
                    clientDeviceId = localDeviceId,
                    clientPub = BifrostCrypto.toHexLower(clientPub),
                    clientNonce = BifrostCrypto.toHexLower(clientNonce),
                )
                val helloJson = BifrostJson.encodeToString(HandshakeMessage.serializer(), hello)
                webSocket.send(helloJson)
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                if (handshakeComplete) {
                    Log.w(TAG, "Protocol violation: received Text frame after handshake lock")
                    webSocket.close(
                        BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                        "Text frame prohibited after handshake",
                    )
                    return
                }

                try {
                    val msg = BifrostJson.decodeFromString(HandshakeMessage.serializer(), text)
                    if (msg !is HandshakeMessage.HelloAck) {
                        webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Expected hello_ack")
                        handshakeDone.complete(false)
                        return
                    }
                    if (msg.version != BifrostConstants.PROTOCOL_VERSION) {
                        webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Unsupported version")
                        handshakeDone.complete(false)
                        return
                    }
                    if (msg.serverDeviceId.isBlank() || msg.serverDeviceId == localDeviceId) {
                        webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Invalid server_device_id")
                        handshakeDone.complete(false)
                        return
                    }

                    val serverPub = BifrostCrypto.fromHex(msg.serverPub, 32)
                    val serverNonce = BifrostCrypto.fromHex(msg.serverNonce, 32)
                    val serverTag = BifrostCrypto.fromHex(msg.serverTag, 32)

                    val ecdhShared = BifrostCrypto.x25519SharedSecret(clientPriv, serverPub)
                    val keys = BifrostCrypto.deriveSessionKeys(
                        ecdhShared = ecdhShared,
                        psk = psk,
                        clientNonce = clientNonce,
                        serverNonce = serverNonce,
                    )
                    val transcript = BifrostCrypto.computeTranscriptHash(
                        clientDeviceId = localDeviceId,
                        serverDeviceId = msg.serverDeviceId,
                        clientPub = clientPub,
                        serverPub = serverPub,
                        clientNonce = clientNonce,
                        serverNonce = serverNonce,
                    )
                    val validServer = BifrostCrypto.verifyAuthTag(
                        authKey = keys.authKey,
                        label = BifrostCrypto.SERVER_CONFIRM_LABEL,
                        transcript = transcript,
                        expectedTag = serverTag,
                    )
                    if (!validServer) {
                        Log.w(TAG, "Handshake failed: invalid server_tag (wrong PSK?)")
                        webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Invalid server_tag")
                        handshakeDone.complete(false)
                        return
                    }

                    val clientTag = BifrostCrypto.computeAuthTag(
                        authKey = keys.authKey,
                        label = BifrostCrypto.CLIENT_CONFIRM_LABEL,
                        transcript = transcript,
                    )
                    val confirm = HandshakeMessage.AuthConfirm(
                        clientTag = BifrostCrypto.toHexLower(clientTag),
                    )
                    val confirmJson = BifrostJson.encodeToString(
                        HandshakeMessage.serializer(),
                        confirm,
                    )
                    webSocket.send(confirmJson)

                    // Lock connection into encrypted binary-only mode.
                    activeCipher = FrameCipher.newClient(keys)
                    handshakeComplete = true
                    handshakeDone.complete(true)

                    callbacks.onConnectionStateChanged(
                        ConnectionState.Connected(endpoint, msg.serverDeviceId)
                    )
                    callbacks.onHandshakeCompleted(endpoint, msg.serverDeviceId)
                    startAdaptiveHeartbeat(webSocket)
                } catch (t: Throwable) {
                    Log.e(TAG, "Handshake error: ${t.message}")
                    webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Handshake failed")
                    handshakeDone.complete(false)
                }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                if (!handshakeComplete) {
                    webSocket.close(
                        BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                        "Binary frame before handshake",
                    )
                    return
                }
                if (bytes.size > BifrostConstants.MAX_FRAME_BYTES) {
                    webSocket.close(
                        BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                        "Frame exceeds MAX_FRAME_BYTES",
                    )
                    return
                }

                val cipher = activeCipher ?: return
                try {
                    val (frameKind, body) = cipher.openFrame(bytes.toByteArray())
                    when (frameKind) {
                        BifrostConstants.FRAME_KIND_CONTROL -> {
                            val jsonText = body.toString(Charsets.UTF_8)
                            val envelope = BifrostJson.decodeFromString(
                                PacketEnvelope.serializer(),
                                jsonText,
                            )
                            handleDecodedEnvelope(envelope)
                        }
                        BifrostConstants.FRAME_KIND_FILE_CHUNK -> {
                            val chunk = FileChunkFrame.decodeBody(body)
                            callbacks.onFileChunk(chunk)
                        }
                        else -> {
                            webSocket.close(
                                BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                                "Invalid frame_kind",
                            )
                        }
                    }
                } catch (t: Throwable) {
                    Log.e(TAG, "Frame decryption/decode error: ${t.message}")
                    webSocket.close(
                        BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                        "Frame decode failed",
                    )
                }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                webSocket.close(code, reason)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                cleanupSession(webSocket)
                handshakeDone.complete(false)
                sessionClosed.complete(handshakeComplete)
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                Log.w(TAG, "WebSocket failure on $endpoint: ${t.message}")
                cleanupSession(webSocket)
                handshakeDone.complete(false)
                sessionClosed.complete(false)
            }
        }

        val ws = okHttpClient.newWebSocket(request, listener)
        activeWebSocket = ws

        val hsResult = withTimeoutOrNull(BifrostConstants.HANDSHAKE_TIMEOUT_MS) {
            handshakeDone.await()
        }
        if (hsResult != true) {
            ws.close(BifrostConstants.CLOSE_AUTH_FAILED, "Handshake timeout")
            cleanupSession(ws)
            return false
        }

        // Wait until the active session closes or scope cancels.
        try {
            sessionClosed.await()
        } finally {
            cleanupSession(ws)
        }
        return true
    }

    private fun handleDecodedEnvelope(envelope: PacketEnvelope) {
        if (envelope.originId == callbacks.localDeviceId()) {
            return
        }
        synchronized(seenLock) {
            if (!seenMsgIds.add(envelope.msgId)) {
                return
            }
            while (seenMsgIds.size > MAX_SEEN_MSG_IDS) {
                val oldest = seenMsgIds.iterator().next()
                seenMsgIds.remove(oldest)
            }
        }

        if (envelope.payload is PacketPayload.Ping) {
            val pong = PacketEnvelope.newUnicast(
                originId = callbacks.localDeviceId(),
                targetId = envelope.originId,
                lamportTs = callbacks.nextLamportTs(),
                payload = PacketPayload.Pong(
                    seq = envelope.payload.seq,
                    pingSentAtMs = envelope.payload.sentAtMs,
                ),
            )
            sendControlEnvelope(pong)
            return
        }

        callbacks.onControlEnvelope(envelope)
    }

    private fun startAdaptiveHeartbeat(ws: WebSocket) {
        heartbeatJob?.cancel()
        heartbeatJob = scope.launch(Dispatchers.IO) {
            while (isActive && activeWebSocket === ws && handshakeComplete) {
                val intervalMs = if (screenOn) HEARTBEAT_SCREEN_ON_MS else HEARTBEAT_SCREEN_OFF_MS
                delay(intervalMs)
                if (!isActive || activeWebSocket !== ws || !handshakeComplete) break

                val seq = pingSeq.incrementAndGet()
                val pingEnv = PacketEnvelope.newBroadcast(
                    originId = callbacks.localDeviceId(),
                    lamportTs = callbacks.nextLamportTs(),
                    payload = PacketPayload.Ping(
                        seq = seq,
                        sentAtMs = System.currentTimeMillis(),
                    ),
                )
                if (!sendControlEnvelope(pingEnv)) {
                    break
                }
            }
        }
    }

    private fun cleanupSession(ws: WebSocket) {
        if (activeWebSocket === ws) {
            heartbeatJob?.cancel()
            heartbeatJob = null
            handshakeComplete = false
            activeCipher = null
            activeWebSocket = null
        }
    }

    private fun checkNetworkNow(): Boolean {
        return try {
            val net = connectivityManager.activeNetwork ?: return false
            val caps = connectivityManager.getNetworkCapabilities(net) ?: return false
            caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) ||
                caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) ||
                caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) ||
                caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
        } catch (_: Throwable) {
            true
        }
    }

    private fun registerNetworkCallback() {
        if (networkCallbackRegistered) return
        runCatching {
            val req = NetworkRequest.Builder()
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .build()
            connectivityManager.registerNetworkCallback(req, networkCallback)
            networkCallbackRegistered = true
        }
    }

    private fun unregisterNetworkCallback() {
        if (!networkCallbackRegistered) return
        runCatching {
            connectivityManager.unregisterNetworkCallback(networkCallback)
        }
        networkCallbackRegistered = false
    }
}
