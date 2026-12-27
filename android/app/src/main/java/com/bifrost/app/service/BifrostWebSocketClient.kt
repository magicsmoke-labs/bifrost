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
import com.bifrost.app.protocol.TransportKind
import com.bifrost.app.protocol.VideoStreamFrame
import com.bifrost.app.protocol.classifyEndpointTransport
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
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
import java.net.InetAddress
import java.net.Socket
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import javax.net.SocketFactory
import kotlin.random.Random

/**
 * Bifrost v2 bulletproof encrypted WebSocket client:
 * - Mutual X25519 + PSK + HKDF-SHA256 3-step handshake (accepts protocol version 1 or 2)
 * - Directional AES-256-GCM binary framing (`0x01`, `0x02`, `0x03`, `0x04`)
 * - Dual-path LAN-first endpoint racing (`lan` at 0ms, `tailscale`/`wan` staggered 300ms)
 * - TCP_NODELAY + SO_KEEPALIVE via custom SocketFactory
 * - Fast dead-peer detection: 15s screen-on / 60s screen-off Ping with strict 5s Pong timeout
 * - Fast jittered reconnect backoff: 250ms -> 500ms -> 1s -> 2s -> 5s cap (±20% jitter)
 * - Bounded 64-envelope outbound replay buffer (30s TTL) + automatic `state_sync_request` on reconnect
 * - ConnectivityManager.NetworkCallback triggering immediate endpoint re-evaluation on Wi-Fi/5G switch
 */
class BifrostWebSocketClient(
    private val context: Context,
    private val scope: CoroutineScope,
    private val callbacks: Callbacks,
) {
    interface Callbacks {
        fun onConnectionStateChanged(state: ConnectionState)
        fun onHandshakeCompleted(
            endpoint: String,
            serverDeviceId: String,
            transportKind: TransportKind,
        )
        fun onRttMeasured(rttMs: Int)
        fun onControlEnvelope(envelope: PacketEnvelope)
        fun onFileChunk(chunk: FileChunkFrame)
        fun onVideoFrame(frameKind: Byte, frame: VideoStreamFrame)
        fun nextLamportTs(): Long
        fun localDeviceId(): String
        fun lastClipboardSha256(): String?
    }

    companion object {
        private const val TAG = "BifrostWS"
        private const val INITIAL_BACKOFF_MS = 250L
        private const val MAX_BACKOFF_MS = 5_000L
        private const val HEARTBEAT_SCREEN_ON_MS = 20_000L
        private const val HEARTBEAT_SCREEN_OFF_MS = 60_000L
        private const val PONG_TIMEOUT_MS = 15_000L
        private const val TAILSCALE_STAGGER_MS = 750L
        private const val LAN_STAGGER_WHEN_WFD_MS = 250L
        private const val NETWORK_DEBOUNCE_MS = 1_500L
        private const val MAX_SEEN_MSG_IDS = 4_096
        private const val MAX_SEND_QUEUE_BYTES = 8L * 1024L * 1024L
        private const val MAX_VIDEO_QUEUE_BYTES = 1L * 1024L * 1024L
        private const val SOCKET_BUFFER_BYTES = 2 * 1024 * 1024
        private const val REPLAY_BUFFER_CAPACITY = 64
        private const val REPLAY_BUFFER_TTL_MS = 30_000L
    }

    private class KeepAliveSocketFactory(
        private val delegate: SocketFactory = getDefault(),
    ) : SocketFactory() {
        private fun configure(s: Socket): Socket = s.apply {
            runCatching { keepAlive = true }
            runCatching { tcpNoDelay = true }
            runCatching { sendBufferSize = SOCKET_BUFFER_BYTES }
            runCatching { receiveBufferSize = SOCKET_BUFFER_BYTES }
        }

        override fun createSocket(): Socket = configure(delegate.createSocket())
        override fun createSocket(host: String?, port: Int): Socket =
            configure(delegate.createSocket(host, port))

        override fun createSocket(
            host: String?,
            port: Int,
            localHost: InetAddress?,
            localPort: Int,
        ): Socket = configure(delegate.createSocket(host, port, localHost, localPort))

        override fun createSocket(host: InetAddress?, port: Int): Socket =
            configure(delegate.createSocket(host, port))

        override fun createSocket(
            address: InetAddress?,
            port: Int,
            localAddress: InetAddress?,
            localPort: Int,
        ): Socket = configure(delegate.createSocket(address, port, localAddress, localPort))
    }

    private data class BufferedEnvelope(
        val envelope: PacketEnvelope,
        val enqueuedAtMs: Long,
    )

    private data class ActiveSession(
        val connGen: Long,
        val ws: WebSocket,
        val cipher: FrameCipher,
        val endpoint: String,
        val serverDeviceId: String,
        val transportKind: TransportKind,
        val sessionClosed: CompletableDeferred<Boolean>,
    )

    private val okHttpClient = buildHttpClient(SocketFactory.getDefault())

    private fun buildHttpClient(socketFactory: SocketFactory): OkHttpClient =
        OkHttpClient.Builder()
            .socketFactory(KeepAliveSocketFactory(socketFactory))
            .connectTimeout(6, TimeUnit.SECONDS)
            .readTimeout(0, TimeUnit.MILLISECONDS)
            .writeTimeout(15, TimeUnit.SECONDS)
            .pingInterval(25, TimeUnit.SECONDS)
            .retryOnConnectionFailure(false)
            .build()

    @Volatile
    private var wifiDirectNetwork: Network? = null

    @Volatile
    private var wifiDirectEndpoint: String? = null

    @Volatile
    private var wifiDirectHttpClient: OkHttpClient? = null

    private val connectivityManager =
        context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager

    private val networkAvailable = MutableStateFlow(checkNetworkNow())
    private val networkEpoch = AtomicLong(0L)
    private var networkCallbackRegistered = false

    @Volatile
    private var lastWifiUpgradeAttemptNetwork: Network? = null

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            networkAvailable.value = true
            onNetworkChanged("onAvailable")
        }

        override fun onLost(network: Network) {
            if (lastWifiUpgradeAttemptNetwork == network) {
                lastWifiUpgradeAttemptNetwork = null
            }
            networkAvailable.value = checkNetworkNow()
            onNetworkChanged("onLost")
        }

        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            networkAvailable.value = checkNetworkNow()
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
                currentTransportKind == TransportKind.TAILSCALE &&
                lastWifiUpgradeAttemptNetwork != network &&
                configuredEndpoints.any { classifyEndpointTransport(it) == TransportKind.LAN }
            ) {
                // Only attempt a Tailscale -> LAN upgrade once per Wi-Fi network instance
                // so RSSI/bandwidth capability callbacks never flap a healthy Tailscale session.
                lastWifiUpgradeAttemptNetwork = network
                onNetworkChanged("wifi_upgrade")
            }
        }
    }

    private val lifecycleLock = Any()
    private var connectionLoopJob: Job? = null
    private var heartbeatJob: Job? = null
    private var networkDebounceJob: Job? = null
    private val pingSeq = AtomicLong(0L)
    private val socketGenSeq = AtomicLong(0L)
    private val reconnectCounter = AtomicInteger(0)
    private val hasConnectedOnce = AtomicInteger(0)

    @Volatile
    private var activeSocketGen: Long = 0L

    @Volatile
    private var screenOn: Boolean = true

    @Volatile
    private var configuredEndpoints: List<String> = emptyList()

    @Volatile
    private var configuredPairingKey: String = ""

    @Volatile
    private var activeWebSocket: WebSocket? = null

    @Volatile
    private var activeCipher: FrameCipher? = null

    @Volatile
    private var handshakeComplete: Boolean = false

    @Volatile
    var currentTransportKind: TransportKind = TransportKind.LAN
        private set

    @Volatile
    var currentRttMs: Int? = null
        private set

    @Volatile
    private var lastRxActivityMs: Long = 0L

    @Volatile
    private var pendingPongDeferred: CompletableDeferred<Long>? = null

    private val txLock = Any()
    private val seenLock = Any()
    private val seenMsgIds = LinkedHashSet<String>()

    private val replayLock = Any()
    private val replayBuffer = ArrayDeque<BufferedEnvelope>(REPLAY_BUFFER_CAPACITY)

    fun setScreenOn(isOn: Boolean) {
        screenOn = isOn
    }

    /**
     * Binds or clears a live Android Wi-Fi Direct [Network] handle and direct WebSocket URL.
     * When set, Bifrost immediately prioritizes the direct P2P link (even with zero LAN/cellular)
     * and upgrades any existing slower Tailscale/LAN session onto Wi-Fi Direct.
     */
    fun setWifiDirectLink(network: Network?, endpointUrl: String?) {
        val cleanUrl = endpointUrl?.trim()?.takeIf { it.isNotBlank() }
        val changed = wifiDirectNetwork !== network || wifiDirectEndpoint != cleanUrl
        val oldClient = wifiDirectHttpClient
        wifiDirectNetwork = network
        wifiDirectEndpoint = cleanUrl
        wifiDirectHttpClient = if (network != null && cleanUrl != null) {
            buildHttpClient(network.socketFactory)
        } else {
            null
        }
        if (oldClient != null && oldClient !== wifiDirectHttpClient) {
            runCatching { oldClient.connectionPool.evictAll() }
            runCatching { oldClient.dispatcher.executorService.shutdown() }
        }
        networkAvailable.value = checkNetworkNow()
        if (!changed) return

        networkEpoch.incrementAndGet()
        if (network != null && cleanUrl != null) {
            Log.i(TAG, "Wi-Fi Direct link ready ($cleanUrl); switching transport to Wi-Fi Direct")
            if (isConnected() && currentTransportKind != TransportKind.WIFI_DIRECT) {
                forceDropConnection()
            }
        } else {
            Log.i(TAG, "Wi-Fi Direct link cleared")
            if (isConnected() && currentTransportKind == TransportKind.WIFI_DIRECT) {
                forceDropConnection()
            }
        }
    }

    fun isConnected(): Boolean = handshakeComplete && activeWebSocket != null && activeCipher != null

    fun reconnectCount(): Int = reconnectCounter.get()

    fun forceDropConnection() {
        val ws = activeWebSocket
        if (ws != null) {
            Log.i(TAG, "Forcing active WebSocket drop")
            runCatching { ws.cancel() }
        }
    }

    fun start(endpoints: List<String>, pairingKey: String, forceReconnect: Boolean = false) {
        val ordered = orderEndpointsLanFirst(endpoints)
        synchronized(lifecycleLock) {
            if (!forceReconnect &&
                connectionLoopJob?.isActive == true &&
                configuredEndpoints == ordered &&
                configuredPairingKey == pairingKey
            ) {
                return
            }

            val hasConfig = (ordered.isNotEmpty() || wifiDirectEndpoint != null) && pairingKey.isNotBlank()
            stopLocked(emitDisconnected = !hasConfig)
            configuredEndpoints = ordered
            configuredPairingKey = pairingKey
            lastWifiUpgradeAttemptNetwork = null
            if (!hasConfig) {
                return
            }

            hasConnectedOnce.set(0)
            reconnectCounter.set(0)
            registerNetworkCallback()

            connectionLoopJob = scope.launch(Dispatchers.IO) {
                var backoffMs = INITIAL_BACKOFF_MS

                while (isActive) {
                    if (!networkAvailable.value) {
                        if (activeSocketGen == 0L) {
                            callbacks.onConnectionStateChanged(ConnectionState.WaitingForNetwork())
                        }
                        networkAvailable.first { it }
                        backoffMs = INITIAL_BACKOFF_MS
                    }

                    val epochBefore = networkEpoch.get()
                    val sessionStartMs = System.currentTimeMillis()
                    val effectiveEndpoints = buildEffectiveEndpoints(ordered)
                    if (effectiveEndpoints.isEmpty()) {
                        delay(500L)
                        continue
                    }
                    val session = raceAndConnect(effectiveEndpoints, pairingKey)

                    if (session != null) {
                        if (hasConnectedOnce.getAndSet(1) == 1) {
                            reconnectCounter.incrementAndGet()
                        }
                        try {
                            session.sessionClosed.await()
                        } finally {
                            cleanupSession(session.ws, session.connGen)
                        }
                        val durationMs = System.currentTimeMillis() - sessionStartMs
                        backoffMs = if (durationMs > 5_000L) {
                            INITIAL_BACKOFF_MS
                        } else {
                            (backoffMs * 2L).coerceAtMost(MAX_BACKOFF_MS)
                        }
                    } else {
                        backoffMs = (backoffMs * 2L).coerceAtMost(MAX_BACKOFF_MS)
                    }

                    if (isActive) {
                        // Only report Disconnected when no newer socket generation is active.
                        if (activeSocketGen == 0L) {
                            callbacks.onConnectionStateChanged(ConnectionState.Disconnected)
                        }
                        // If network changed while connecting/disconnecting, retry immediately.
                        if (networkEpoch.get() != epochBefore && networkAvailable.value) {
                            backoffMs = INITIAL_BACKOFF_MS
                        } else {
                            delay(applyJitter(backoffMs))
                        }
                    }
                }
            }
        }
    }

    fun stop() {
        synchronized(lifecycleLock) {
            stopLocked(emitDisconnected = true)
        }
    }

    private fun stopLocked(emitDisconnected: Boolean) {
        connectionLoopJob?.cancel()
        connectionLoopJob = null
        heartbeatJob?.cancel()
        heartbeatJob = null
        networkDebounceJob?.cancel()
        networkDebounceJob = null
        pendingPongDeferred?.cancel()
        pendingPongDeferred = null
        lastWifiUpgradeAttemptNetwork = null
        val wsToClose = synchronized(txLock) {
            activeSocketGen = 0L
            handshakeComplete = false
            activeCipher = null
            currentRttMs = null
            val ws = activeWebSocket
            activeWebSocket = null
            ws
        }
        runCatching { wsToClose?.close(1000, "Service stopped") }
        unregisterNetworkCallback()
        synchronized(seenLock) { seenMsgIds.clear() }
        synchronized(replayLock) { replayBuffer.clear() }
        if (emitDisconnected) {
            callbacks.onConnectionStateChanged(ConnectionState.Disconnected)
        }
    }

    fun sendControlEnvelope(
        envelope: PacketEnvelope,
        bufferOnDisconnect: Boolean = true,
    ): Boolean {
        val jsonBytes = try {
            BifrostJson.encodeToString(PacketEnvelope.serializer(), envelope)
                .toByteArray(Charsets.UTF_8)
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to serialize control envelope", t)
            return false
        }

        val ok = synchronized(txLock) {
            val ws = activeWebSocket
            val cipher = activeCipher
            if (ws == null || cipher == null || !handshakeComplete) {
                false
            } else {
                try {
                    val encrypted = cipher.sealFrame(BifrostConstants.FRAME_KIND_CONTROL, jsonBytes)
                    ws.send(encrypted.toByteString())
                } catch (t: Throwable) {
                    Log.e(TAG, "Failed to encrypt/send control envelope", t)
                    ws.close(BifrostConstants.CLOSE_PROTOCOL_VIOLATION, "Encrypt failure")
                    false
                }
            }
        }
        if (!ok && bufferOnDisconnect && isReplayable(envelope.payload)) {
            enqueueForReplay(envelope)
        }
        return ok
    }

    suspend fun sendFileChunk(chunk: FileChunkFrame): Boolean {
        val initialWs = activeWebSocket ?: return false
        if (!handshakeComplete) return false

        var waited = 0
        while (initialWs.queueSize() > MAX_SEND_QUEUE_BYTES && waited < 1000) {
            delay(5L)
            waited++
            if (!handshakeComplete || activeWebSocket !== initialWs) return false
        }

        val body = chunk.encodeBody()
        return synchronized(txLock) {
            val ws = activeWebSocket
            val cipher = activeCipher
            if (ws == null || cipher == null || !handshakeComplete || ws !== initialWs) {
                false
            } else {
                try {
                    val encrypted = cipher.sealFrame(BifrostConstants.FRAME_KIND_FILE_CHUNK, body)
                    ws.send(encrypted.toByteString())
                } catch (t: Throwable) {
                    Log.e(TAG, "Failed to encrypt/send file chunk", t)
                    ws.close(BifrostConstants.CLOSE_PROTOCOL_VIOLATION, "Chunk encrypt failure")
                    false
                }
            }
        }
    }

    /**
     * Sends a Screen (`0x03`) or Camera (`0x04`) video frame, dropping immediately if the
     * WebSocket outbound buffer is congested so control messages stay low-latency.
     */
    fun sendVideoFrame(frameKind: Byte, frame: VideoStreamFrame): Boolean {
        val body = frame.encodeBody()
        return synchronized(txLock) {
            val ws = activeWebSocket
            val cipher = activeCipher
            if (ws == null || cipher == null || !handshakeComplete) {
                false
            } else if (ws.queueSize() > MAX_VIDEO_QUEUE_BYTES) {
                false
            } else {
                try {
                    val encrypted = cipher.sealFrame(frameKind, body)
                    ws.send(encrypted.toByteString())
                } catch (t: Throwable) {
                    Log.w(TAG, "Failed to send video frame (0x%02x): ${t.message}".format(frameKind))
                    false
                }
            }
        }
    }

    private fun onNetworkChanged(reason: String) {
        networkEpoch.incrementAndGet()
        if (!screenOn && reason == "onCapabilitiesChanged") {
            return
        }
        // Debounce rapid Android NetworkCallback bursts by 1.5s before touching an active socket.
        networkDebounceJob?.cancel()
        networkDebounceJob = scope.launch(Dispatchers.IO) {
            delay(NETWORK_DEBOUNCE_MS)
            val availableNow = checkNetworkNow()
            networkAvailable.value = availableNow
            if (!availableNow) {
                forceDropConnection()
            } else if (reason == "wifi_upgrade" &&
                currentTransportKind == TransportKind.TAILSCALE &&
                configuredEndpoints.any { classifyEndpointTransport(it) == TransportKind.LAN }
            ) {
                Log.i(TAG, "Network stabilized on Wi-Fi; upgrading from ${currentTransportKind.wireName} to LAN")
                forceDropConnection()
            }
        }
    }

    private fun buildEffectiveEndpoints(configured: List<String>): List<String> {
        val wfdUrl = wifiDirectEndpoint
        return if (!wfdUrl.isNullOrBlank()) {
            (listOf(wfdUrl) + configured).distinct()
        } else {
            configured
        }
    }

    private fun orderEndpointsLanFirst(endpoints: List<String>): List<String> {
        val clean = endpoints.map { it.trim() }.filter { it.isNotBlank() }.distinct()
        val wfd = clean.filter { classifyEndpointTransport(it) == TransportKind.WIFI_DIRECT }
        val lan = clean.filter { classifyEndpointTransport(it) == TransportKind.LAN }
        val tailscale = clean.filter { classifyEndpointTransport(it) == TransportKind.TAILSCALE }
        val other = clean.filter {
            val kind = classifyEndpointTransport(it)
            kind != TransportKind.WIFI_DIRECT && kind != TransportKind.LAN && kind != TransportKind.TAILSCALE
        }
        return wfd + lan + tailscale + other
    }

    private suspend fun raceAndConnect(
        endpoints: List<String>,
        pairingKey: String,
    ): ActiveSession? {
        val activeWfdUrl = wifiDirectEndpoint
        val activeWfdClient = wifiDirectHttpClient
        val hasWfd = activeWfdUrl != null && activeWfdClient != null
        val hasFastLocal = hasWfd || endpoints.any {
            val k = classifyEndpointTransport(it)
            k == TransportKind.WIFI_DIRECT || k == TransportKind.LAN
        }
        if (activeSocketGen == 0L) {
            callbacks.onConnectionStateChanged(ConnectionState.Connecting(endpoints.first()))
        }

        val winner = CompletableDeferred<ActiveSession?>()
        val raceClaimed = AtomicBoolean(false)
        val pendingCount = AtomicInteger(endpoints.size)
        val attemptJobs = mutableListOf<Job>()
        val openedSockets = mutableListOf<WebSocket>()
        val socketsLock = Any()

        endpoints.forEach { endpoint ->
            val isBoundWfd = hasWfd && endpoint == activeWfdUrl
            val transportKind = if (isBoundWfd) {
                TransportKind.WIFI_DIRECT
            } else {
                classifyEndpointTransport(endpoint)
            }
            val staggerMs = when {
                isBoundWfd -> 0L
                hasWfd && transportKind == TransportKind.LAN -> LAN_STAGGER_WHEN_WFD_MS
                hasFastLocal && transportKind != TransportKind.LAN && transportKind != TransportKind.WIFI_DIRECT -> TAILSCALE_STAGGER_MS
                else -> 0L
            }
            val clientForAttempt = if (isBoundWfd) {
                requireNotNull(activeWfdClient)
            } else {
                okHttpClient
            }

            val job = scope.launch(Dispatchers.IO) {
                if (staggerMs > 0L) {
                    delay(staggerMs)
                }
                if (raceClaimed.get() || winner.isCompleted || !isActive) {
                    if (pendingCount.decrementAndGet() == 0 && !winner.isCompleted) {
                        winner.complete(null)
                    }
                    return@launch
                }

                val candidate = attemptHandshake(
                    client = clientForAttempt,
                    endpoint = endpoint,
                    pairingKey = pairingKey,
                    transportKind = transportKind,
                    raceClaimed = raceClaimed,
                    onSocketCreated = { ws ->
                        synchronized(socketsLock) { openedSockets.add(ws) }
                    },
                )

                if (candidate != null) {
                    if (winner.complete(candidate)) {
                        // Immediately close/cancel every sibling in-flight probe socket.
                        synchronized(socketsLock) {
                            openedSockets.forEach { other ->
                                if (other !== candidate.ws) {
                                    runCatching { other.cancel() }
                                }
                            }
                        }
                    } else {
                        runCatching { candidate.ws.close(1000, "Race lost") }
                    }
                } else {
                    if (pendingCount.decrementAndGet() == 0 && !winner.isCompleted) {
                        winner.complete(null)
                    }
                }
            }
            attemptJobs.add(job)
        }

        val won = winner.await()
        attemptJobs.forEach { it.cancel() }
        synchronized(socketsLock) {
            openedSockets.forEach { other ->
                if (won == null || other !== won.ws) {
                    runCatching { other.cancel() }
                }
            }
        }

        if (won != null) {
            if (won.transportKind == TransportKind.LAN) {
                lastWifiUpgradeAttemptNetwork = null
            }

            // Active session was already atomically installed under txLock BEFORE AuthConfirm
            // was sent on the wire, so no early server binary frames (seq=1) could be dropped.
            if (activeSocketGen == won.connGen && activeWebSocket === won.ws) {
                callbacks.onConnectionStateChanged(
                    ConnectionState.Connected(won.endpoint, won.serverDeviceId)
                )
                callbacks.onHandshakeCompleted(won.endpoint, won.serverDeviceId, won.transportKind)

                // Flush bounded outbound replay buffer, then trigger state reconciliation.
                flushReplayBuffer()
                sendStateSyncRequest()
                startAdaptiveHeartbeat(won.ws, won.connGen)
            }
        }

        return won
    }

    private suspend fun attemptHandshake(
        client: OkHttpClient,
        endpoint: String,
        pairingKey: String,
        transportKind: TransportKind,
        raceClaimed: AtomicBoolean,
        onSocketCreated: (WebSocket) -> Unit,
    ): ActiveSession? {
        val connGen = socketGenSeq.incrementAndGet()
        val localDeviceId = callbacks.localDeviceId()
        val psk = BifrostCrypto.derivePsk(pairingKey)
        val clientPriv = BifrostCrypto.generateX25519PrivateKey()
        val clientPub = BifrostCrypto.x25519PublicFromPrivate(clientPriv)
        val clientNonce = BifrostCrypto.randomBytes(32)

        val request = try {
            Request.Builder().url(endpoint).build()
        } catch (t: Throwable) {
            Log.e(TAG, "Invalid WebSocket URL: $endpoint", t)
            return null
        }

        val sessionClosed = CompletableDeferred<Boolean>()
        val handshakeResult = CompletableDeferred<ActiveSession?>()

        val localCipher = AtomicReference<FrameCipher?>(null)
        val localHandshakeDone = AtomicBoolean(false)

        val listener = object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                if (raceClaimed.get()) {
                    webSocket.close(1000, "Race already won")
                    handshakeResult.complete(null)
                    return
                }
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
                if (localHandshakeDone.get()) {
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
                        handshakeResult.complete(null)
                        return
                    }
                    if (msg.version < BifrostConstants.MIN_SUPPORTED_PROTOCOL_VERSION ||
                        msg.version > BifrostConstants.PROTOCOL_VERSION
                    ) {
                        webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Unsupported version")
                        handshakeResult.complete(null)
                        return
                    }
                    if (msg.serverDeviceId.isBlank() || msg.serverDeviceId == localDeviceId) {
                        webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Invalid server_device_id")
                        handshakeResult.complete(null)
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
                        handshakeResult.complete(null)
                        return
                    }

                    // Atomically claim the dual-path race BEFORE sending AuthConfirm so two
                    // overlapping probes (LAN + Tailscale) never authenticate the same device_id.
                    if (!raceClaimed.compareAndSet(false, true)) {
                        webSocket.close(1000, "Race already won")
                        handshakeResult.complete(null)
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

                    val cipher = FrameCipher.newClient(keys)
                    localCipher.set(cipher)
                    localHandshakeDone.set(true)

                    // Atomically install active session BEFORE sending AuthConfirm so the
                    // server's immediate encrypted PresenceUpdate (seq=1) is never dropped.
                    val previousWs = synchronized(txLock) {
                        val prev = activeWebSocket
                        activeSocketGen = connGen
                        activeWebSocket = webSocket
                        activeCipher = cipher
                        currentTransportKind = transportKind
                        currentRttMs = null
                        lastRxActivityMs = System.currentTimeMillis()
                        handshakeComplete = true
                        prev
                    }
                    if (previousWs != null && previousWs !== webSocket) {
                        runCatching { previousWs.close(1000, "Superseded by newer session") }
                    }

                    webSocket.send(confirmJson)

                    handshakeResult.complete(
                        ActiveSession(
                            connGen = connGen,
                            ws = webSocket,
                            cipher = cipher,
                            endpoint = endpoint,
                            serverDeviceId = msg.serverDeviceId,
                            transportKind = transportKind,
                            sessionClosed = sessionClosed,
                        )
                    )
                } catch (t: Throwable) {
                    Log.e(TAG, "Handshake error on $endpoint: ${t.message}")
                    webSocket.close(BifrostConstants.CLOSE_AUTH_FAILED, "Handshake failed")
                    handshakeResult.complete(null)
                }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                if (!localHandshakeDone.get()) {
                    webSocket.close(
                        BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                        "Binary frame before handshake",
                    )
                    return
                }
                if (activeSocketGen != connGen || activeWebSocket !== webSocket) {
                    return
                }
                if (bytes.size > BifrostConstants.MAX_FRAME_BYTES) {
                    webSocket.close(
                        BifrostConstants.CLOSE_PROTOCOL_VIOLATION,
                        "Frame exceeds MAX_FRAME_BYTES",
                    )
                    return
                }

                val cipher = localCipher.get() ?: return
                try {
                    val (frameKind, body) = cipher.openFrame(bytes.toByteArray())
                    lastRxActivityMs = System.currentTimeMillis()
                    when (frameKind) {
                        BifrostConstants.FRAME_KIND_CONTROL -> {
                            val jsonText = body.toString(Charsets.UTF_8)
                            val envelope = BifrostJson.decodeFromString(
                                PacketEnvelope.serializer(),
                                jsonText,
                            )
                            runCatching {
                                handleDecodedEnvelope(envelope)
                            }.onFailure { err ->
                                Log.e(TAG, "Callback error handling ${envelope.payload::class.simpleName}: ${err.message}", err)
                            }
                        }
                        BifrostConstants.FRAME_KIND_FILE_CHUNK -> {
                            val chunk = FileChunkFrame.decodeBody(body)
                            callbacks.onFileChunk(chunk)
                        }
                        BifrostConstants.FRAME_KIND_SCREEN_FRAME,
                        BifrostConstants.FRAME_KIND_CAMERA_FRAME,
                        -> {
                            val frame = VideoStreamFrame.decodeBody(body)
                            callbacks.onVideoFrame(frameKind, frame)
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
                handshakeResult.complete(null)
                // Ignore superseded socket generations so stale probes never flip UI state.
                if (activeSocketGen != 0L && activeSocketGen != connGen) {
                    sessionClosed.complete(false)
                    return
                }
                cleanupSession(webSocket, connGen)
                sessionClosed.complete(localHandshakeDone.get())
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                handshakeResult.complete(null)
                if (activeSocketGen != 0L && activeSocketGen != connGen) {
                    sessionClosed.complete(false)
                    return
                }
                Log.w(TAG, "WebSocket failure on $endpoint (gen=$connGen): ${t.message}")
                cleanupSession(webSocket, connGen)
                sessionClosed.complete(false)
            }
        }

        val ws = client.newWebSocket(request, listener)
        onSocketCreated(ws)

        val hsResult = withTimeoutOrNull(BifrostConstants.HANDSHAKE_TIMEOUT_MS) {
            handshakeResult.await()
        }
        if (hsResult == null) {
            runCatching { ws.close(BifrostConstants.CLOSE_AUTH_FAILED, "Handshake timeout") }
            return null
        }
        return hsResult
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

        when (val payload = envelope.payload) {
            is PacketPayload.Ping -> {
                val pong = PacketEnvelope.newUnicast(
                    originId = callbacks.localDeviceId(),
                    targetId = envelope.originId,
                    lamportTs = callbacks.nextLamportTs(),
                    payload = PacketPayload.Pong(
                        seq = payload.seq,
                        pingSentAtMs = payload.sentAtMs,
                    ),
                )
                sendControlEnvelope(pong, bufferOnDisconnect = false)
                return
            }
            is PacketPayload.Pong -> {
                val now = System.currentTimeMillis()
                val rtt = (now - payload.pingSentAtMs).coerceIn(0L, 60_000L).toInt()
                currentRttMs = rtt
                pendingPongDeferred?.complete(payload.seq)
                callbacks.onRttMeasured(rtt)
                return
            }
            else -> Unit
        }

        callbacks.onControlEnvelope(envelope)
    }

    private fun startAdaptiveHeartbeat(ws: WebSocket, connGen: Long) {
        heartbeatJob?.cancel()
        heartbeatJob = scope.launch(Dispatchers.IO) {
            // Send an initial quick Ping shortly after connect to measure RTT immediately.
            delay(500L)
            while (isActive && activeSocketGen == connGen && activeWebSocket === ws && handshakeComplete) {
                val pingSentAt = System.currentTimeMillis()
                val seq = pingSeq.incrementAndGet()
                val pongWaiter = CompletableDeferred<Long>()
                pendingPongDeferred = pongWaiter

                val pingEnv = PacketEnvelope.newBroadcast(
                    originId = callbacks.localDeviceId(),
                    lamportTs = callbacks.nextLamportTs(),
                    payload = PacketPayload.Ping(
                        seq = seq,
                        sentAtMs = pingSentAt,
                    ),
                )
                if (!sendControlEnvelope(pingEnv, bufferOnDisconnect = false)) {
                    break
                }

                // Strict 5s pong / activity timeout for fast dead-peer detection.
                val pongResult = withTimeoutOrNull(PONG_TIMEOUT_MS) {
                    pongWaiter.await()
                }
                if (pongResult == null && lastRxActivityMs < pingSentAt) {
                    Log.w(TAG, "Dead peer detected: no Pong or incoming frame within ${PONG_TIMEOUT_MS}ms")
                    runCatching { ws.cancel() }
                    break
                }

                val intervalMs = if (screenOn) HEARTBEAT_SCREEN_ON_MS else HEARTBEAT_SCREEN_OFF_MS
                delay(intervalMs)
            }
        }
    }

    private fun isReplayable(payload: PacketPayload): Boolean = when (payload) {
        is PacketPayload.Ping,
        is PacketPayload.Pong,
        is PacketPayload.StateSyncRequest,
        -> false
        else -> true
    }

    private fun enqueueForReplay(envelope: PacketEnvelope) {
        val now = System.currentTimeMillis()
        synchronized(replayLock) {
            pruneReplayLocked(now)
            while (replayBuffer.size >= REPLAY_BUFFER_CAPACITY) {
                replayBuffer.removeFirst()
            }
            replayBuffer.addLast(BufferedEnvelope(envelope, now))
        }
    }

    private fun flushReplayBuffer() {
        val now = System.currentTimeMillis()
        val toSend = synchronized(replayLock) {
            pruneReplayLocked(now)
            val copy = replayBuffer.map { it.envelope }
            replayBuffer.clear()
            copy
        }
        for (env in toSend) {
            if (!sendControlEnvelope(env, bufferOnDisconnect = true)) {
                break
            }
        }
    }

    private fun pruneReplayLocked(nowMs: Long) {
        while (replayBuffer.isNotEmpty() && nowMs - replayBuffer.first().enqueuedAtMs > REPLAY_BUFFER_TTL_MS) {
            replayBuffer.removeFirst()
        }
    }

    private fun sendStateSyncRequest() {
        val env = PacketEnvelope.newBroadcast(
            originId = callbacks.localDeviceId(),
            lamportTs = callbacks.nextLamportTs(),
            payload = PacketPayload.StateSyncRequest(
                lastKnownLamportTs = callbacks.nextLamportTs(),
                lastClipboardSha256 = callbacks.lastClipboardSha256(),
            ),
        )
        sendControlEnvelope(env, bufferOnDisconnect = false)
    }

    private fun applyJitter(baseMs: Long): Long {
        val delta = (baseMs * 0.2).toLong().coerceAtLeast(1L)
        val jitter = Random.nextLong(-delta, delta + 1L)
        return (baseMs + jitter).coerceAtLeast(100L)
    }

    private fun cleanupSession(ws: WebSocket, connGen: Long) {
        synchronized(txLock) {
            if (activeSocketGen == connGen && activeWebSocket === ws) {
                heartbeatJob?.cancel()
                heartbeatJob = null
                pendingPongDeferred?.cancel()
                pendingPongDeferred = null
                activeSocketGen = 0L
                handshakeComplete = false
                activeCipher = null
                activeWebSocket = null
            }
        }
    }

    private fun checkNetworkNow(): Boolean {
        if (wifiDirectNetwork != null) return true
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
