package com.bifrost.app.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.provider.OpenableColumns
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleService
import androidx.lifecycle.lifecycleScope
import com.bifrost.app.MainActivity
import com.bifrost.app.R
import com.bifrost.app.clipboard.ClipboardCaptureActivity
import com.bifrost.app.clipboard.ClipboardController
import com.bifrost.app.clipboard.ClipboardTracker
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.FileChunkFrame
import com.bifrost.app.protocol.PacketEnvelope
import com.bifrost.app.protocol.PacketPayload
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.lang.ref.WeakReference
import java.security.MessageDigest
import java.util.UUID

/**
 * Single persistent foreground service (`connectedDevice|dataSync`) managing:
 * - Encrypted WebSocket mesh connection
 * - Screen-state gated battery telemetry (unregisters ACTION_BATTERY_CHANGED when screen OFF!)
 * - Dual-mode Android 14/15+ clipboard sync
 * - Streaming 64 KiB file drops (sender & receiver)
 * - Bi-directional notification forwarding
 */
class BifrostForegroundService : LifecycleService() {
    companion object {
        private const val TAG = "BifrostService"
        private const val CHANNEL_SERVICE = "bifrost_service"
        private const val CHANNEL_TRANSFERS = "bifrost_transfers"
        private const val NOTIF_ID_SERVICE = 9477
        private const val NOTIF_ID_TRANSFER_BASE = 9500

        const val ACTION_START = "com.bifrost.app.action.START"
        const val ACTION_STOP = "com.bifrost.app.action.STOP"
        const val ACTION_RECONNECT = "com.bifrost.app.action.RECONNECT"
        const val ACTION_TOGGLE_PAUSE = "com.bifrost.app.action.TOGGLE_PAUSE"
        const val ACTION_RELOAD_CLIPBOARD_MODE = "com.bifrost.app.action.RELOAD_CLIPBOARD_MODE"
        const val ACTION_PUSH_TEXT = "com.bifrost.app.action.PUSH_TEXT"
        const val ACTION_SEND_FILE = "com.bifrost.app.action.SEND_FILE"
        const val EXTRA_TEXT = "extra_text"
        const val EXTRA_FILE_URI = "extra_file_uri"
        const val EXTRA_TARGET_DEVICE_ID = "extra_target_device_id"

        @Volatile
        private var instanceRef: WeakReference<BifrostForegroundService>? = null

        fun startService(context: Context) {
            val intent = Intent(context, BifrostForegroundService::class.java).apply {
                action = ACTION_START
            }
            ContextCompat.startForegroundService(context, intent)
        }

        fun stopService(context: Context) {
            val intent = Intent(context, BifrostForegroundService::class.java).apply {
                action = ACTION_STOP
            }
            context.startService(intent)
        }

        fun reconnect(context: Context) {
            val intent = Intent(context, BifrostForegroundService::class.java).apply {
                action = ACTION_RECONNECT
            }
            ContextCompat.startForegroundService(context, intent)
        }

        fun togglePause(context: Context) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.toggleSyncPaused()
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_TOGGLE_PAUSE
                }
                context.startService(intent)
            }
        }

        fun reloadClipboardMode(context: Context) {
            instanceRef?.get()?.reloadClipboardController()
        }

        fun captureClipboardNow(context: Context): Boolean {
            return instanceRef?.get()?.clipboardController?.captureCurrentClipboard() ?: false
        }

        fun pushSharedText(context: Context, text: String) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.clipboardController?.publishExplicitText(text)
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_PUSH_TEXT
                    putExtra(EXTRA_TEXT, text)
                }
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun sendSharedFile(context: Context, uri: Uri, targetDeviceId: String?) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.launchSendFile(uri, targetDeviceId)
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_SEND_FILE
                    putExtra(EXTRA_FILE_URI, uri.toString())
                    putExtra(EXTRA_TARGET_DEVICE_ID, targetDeviceId)
                }
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun forwardNotificationPosted(payload: PacketPayload.NotificationPost) {
            instanceRef?.get()?.sendNotificationPosted(payload)
        }

        fun forwardNotificationDismissed(notifKey: String) {
            instanceRef?.get()?.sendNotificationDismissed(notifKey)
        }
    }

    private lateinit var notificationManager: NotificationManager
    private lateinit var wsClient: BifrostWebSocketClient
    private lateinit var transferManager: BifrostIncomingTransferManager
    private var clipboardTracker: ClipboardTracker? = null
    private var clipboardController: ClipboardController? = null

    private var screenOn: Boolean = true
    private var batteryPercent: Int? = null
    private var isCharging: Boolean? = null
    private var lastReportedBattery: Int? = null
    private var lastReportedCharging: Boolean? = null
    private var batteryReceiverRegistered = false
    private var screenReceiverRegistered = false

    private val screenReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_SCREEN_ON -> {
                    screenOn = true
                    wsClient.setScreenOn(true)
                    registerBatteryReceiver()
                    sendPresenceUpdate()
                }
                Intent.ACTION_SCREEN_OFF -> {
                    screenOn = false
                    wsClient.setScreenOn(false)
                    // Zero Doze wakeups: unregister ACTION_BATTERY_CHANGED while screen is OFF!
                    unregisterBatteryReceiver()
                    sendPresenceUpdate()
                }
            }
        }
    }

    private val batteryReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != Intent.ACTION_BATTERY_CHANGED) return
            val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
            val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, 100)
            val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)

            val pct = if (level >= 0 && scale > 0) ((level * 100) / scale).coerceIn(0, 100) else null
            val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
                status == BatteryManager.BATTERY_STATUS_FULL

            batteryPercent = pct
            isCharging = charging

            if (pct != lastReportedBattery || charging != lastReportedCharging) {
                lastReportedBattery = pct
                lastReportedCharging = charging
                sendPresenceUpdate()
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        instanceRef = WeakReference(this)
        BifrostRepository.init(applicationContext)

        notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        createNotificationChannels()

        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        screenOn = pm.isInteractive

        transferManager = BifrostIncomingTransferManager(applicationContext)

        wsClient = BifrostWebSocketClient(
            context = applicationContext,
            scope = lifecycleScope,
            callbacks = object : BifrostWebSocketClient.Callbacks {
                override fun onConnectionStateChanged(state: ConnectionState) {
                    BifrostRepository.updateConnectionState(state)
                    updateForegroundNotification()
                }

                override fun onHandshakeCompleted(endpoint: String, serverDeviceId: String) {
                    BifrostRepository.addLog("Connected to $serverDeviceId ($endpoint)")
                    sendPresenceUpdate()
                    updateForegroundNotification()
                }

                override fun onControlEnvelope(envelope: PacketEnvelope) {
                    handleIncomingEnvelope(envelope)
                }

                override fun onFileChunk(chunk: FileChunkFrame) {
                    handleIncomingChunk(chunk)
                }

                override fun nextLamportTs(): Long {
                    return clipboardTracker?.tickLamport() ?: 1L
                }

                override fun localDeviceId(): String {
                    return BifrostRepository.settings.value.deviceId
                }
            },
        )
        wsClient.setScreenOn(screenOn)

        registerScreenReceiver()
        if (screenOn) {
            registerBatteryReceiver()
        }

        startForegroundWithTypes(buildServiceNotification())
        BifrostRepository.updateServiceRunning(true)

        lifecycleScope.launch(Dispatchers.IO) {
            val loaded = BifrostRepository.loadSettings(applicationContext)
            BifrostRepository.setServiceEnabledPersisted(applicationContext, true)
            initClipboardStack(loaded)
            wsClient.start(loaded.endpoints, loaded.pairingKey)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        when (intent?.action) {
            ACTION_STOP -> {
                lifecycleScope.launch(Dispatchers.IO) {
                    BifrostRepository.setServiceEnabledPersisted(applicationContext, false)
                }
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_RECONNECT -> {
                lifecycleScope.launch(Dispatchers.IO) {
                    val settings = BifrostRepository.loadSettings(applicationContext)
                    initClipboardStack(settings)
                    wsClient.start(settings.endpoints, settings.pairingKey)
                }
            }
            ACTION_TOGGLE_PAUSE -> {
                toggleSyncPaused()
            }
            ACTION_RELOAD_CLIPBOARD_MODE -> {
                reloadClipboardController()
            }
            ACTION_PUSH_TEXT -> {
                val text = intent.getStringExtra(EXTRA_TEXT)
                if (!text.isNullOrEmpty()) {
                    clipboardController?.publishExplicitText(text)
                }
            }
            ACTION_SEND_FILE -> {
                val uriStr = intent.getStringExtra(EXTRA_FILE_URI)
                val targetId = intent.getStringExtra(EXTRA_TARGET_DEVICE_ID)
                if (!uriStr.isNullOrBlank()) {
                    launchSendFile(Uri.parse(uriStr), targetId)
                }
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        if (instanceRef?.get() === this) {
            instanceRef = null
        }
        unregisterBatteryReceiver()
        unregisterScreenReceiver()
        clipboardController?.stop()
        wsClient.stop()
        transferManager.cancelAll()
        BifrostRepository.updateServiceRunning(false)
        super.onDestroy()
    }

    private fun initClipboardStack(settings: BifrostSettings) {
        if (clipboardTracker == null) {
            clipboardTracker = ClipboardTracker(settings.deviceId)
        }
        if (clipboardController == null) {
            clipboardController = ClipboardController(
                context = applicationContext,
                scope = lifecycleScope,
                tracker = clipboardTracker!!,
                onOutboundClipboard = { lamportTs, payload ->
                    if (!BifrostRepository.syncPaused.value) {
                        val env = PacketEnvelope.newBroadcast(
                            originId = BifrostRepository.settings.value.deviceId,
                            lamportTs = lamportTs,
                            payload = payload,
                        )
                        if (wsClient.sendControlEnvelope(env)) {
                            BifrostRepository.addLog("Sent clipboard (${payload.mimeType}, ${payload.byteLen} B)")
                        }
                    }
                },
                onModeUpdated = { status ->
                    BifrostRepository.updateClipboardModeStatus(status)
                    sendPresenceUpdate()
                },
            )
        }
        clipboardController?.start(settings.clipboardModePref)
    }

    fun reloadClipboardController() {
        val pref = BifrostRepository.settings.value.clipboardModePref
        clipboardController?.start(pref)
    }

    fun toggleSyncPaused() {
        val next = !BifrostRepository.syncPaused.value
        BifrostRepository.updateSyncPaused(next)
        BifrostRepository.addLog(if (next) "Sync paused" else "Sync resumed")
        sendPresenceUpdate()
        updateForegroundNotification()
    }

    private fun sendPresenceUpdate() {
        if (!wsClient.isConnected()) return
        val s = BifrostRepository.settings.value
        val mode = clipboardController?.activeMode
            ?: BifrostRepository.clipboardModeStatus.value.activeMode
        val payload = PacketPayload.PresenceUpdate(
            deviceId = s.deviceId,
            deviceName = s.deviceName,
            platform = BifrostConstants.PLATFORM_ANDROID,
            appVersion = BifrostConstants.APP_VERSION,
            batteryPercent = batteryPercent,
            isCharging = isCharging,
            screenOn = screenOn,
            clipboardMode = mode,
            syncPaused = BifrostRepository.syncPaused.value,
        )
        val env = PacketEnvelope.newBroadcast(
            originId = s.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = payload,
        )
        wsClient.sendControlEnvelope(env)
    }

    private fun handleIncomingEnvelope(envelope: PacketEnvelope) {
        clipboardTracker?.observeRemoteLamport(envelope.lamportTs)

        when (val payload = envelope.payload) {
            is PacketPayload.PresenceUpdate -> {
                if (payload.deviceId != BifrostRepository.settings.value.deviceId) {
                    BifrostRepository.upsertPeer(
                        PeerInfo(
                            deviceId = payload.deviceId,
                            deviceName = payload.deviceName,
                            platform = payload.platform,
                            appVersion = payload.appVersion,
                            batteryPercent = payload.batteryPercent,
                            isCharging = payload.isCharging,
                            screenOn = payload.screenOn,
                            clipboardMode = payload.clipboardMode,
                            syncPaused = payload.syncPaused,
                        )
                    )
                    updateForegroundNotification()
                }
            }
            is PacketPayload.PeerDisconnected -> {
                BifrostRepository.removePeer(payload.deviceId)
                BifrostRepository.addLog("Peer disconnected: ${payload.deviceId}")
                updateForegroundNotification()
            }
            is PacketPayload.ClipboardUpdate -> {
                if (BifrostRepository.syncPaused.value) return
                val tracker = clipboardTracker ?: return
                try {
                    val clipToWrite = tracker.onRemoteUpdate(
                        originId = envelope.originId,
                        remoteLamportTs = envelope.lamportTs,
                        payload = payload,
                    )
                    if (clipToWrite != null) {
                        clipboardController?.writeRemoteClipboard(clipToWrite)
                        BifrostRepository.addLog(
                            "Received clipboard from ${envelope.originId} (${payload.mimeType})"
                        )
                    }
                } catch (t: Throwable) {
                    Log.w(TAG, "Rejected invalid remote clipboard: ${t.message}")
                }
            }
            is PacketPayload.FileOffer -> {
                if (BifrostRepository.syncPaused.value) {
                    sendFileAck(envelope.originId, payload.transferId, false, false, "sync_paused")
                    return
                }
                lifecycleScope.launch(Dispatchers.IO) {
                    try {
                        val progress = transferManager.handleOffer(envelope.originId, payload)
                        BifrostRepository.upsertTransfer(progress)
                        BifrostRepository.addLog("Receiving file: ${payload.fileName}")
                    } catch (t: Throwable) {
                        Log.e(TAG, "Failed to accept file_offer: ${t.message}")
                        sendFileAck(envelope.originId, payload.transferId, false, false, t.message)
                    }
                }
            }
            is PacketPayload.FileComplete -> {
                lifecycleScope.launch(Dispatchers.IO) {
                    val originId = transferManager.originForTransfer(payload.transferId)
                        ?: envelope.originId
                    try {
                        val (completed, senderId) = transferManager.handleComplete(payload.transferId)
                        BifrostRepository.upsertTransfer(
                            TransferProgressState(
                                transferId = completed.transferId,
                                fileName = completed.fileName,
                                direction = "receiving",
                                transferredBytes = completed.totalBytes,
                                totalBytes = completed.totalBytes,
                                completed = true,
                            )
                        )
                        BifrostRepository.addLog("Saved ${completed.fileName} -> ${completed.displayLocation}")
                        sendFileAck(senderId, completed.transferId, true, true, null)
                        showTransferCompleteNotification(completed.fileName, completed.displayLocation)
                    } catch (t: Throwable) {
                        Log.e(TAG, "File verification failed: ${t.message}")
                        BifrostRepository.upsertTransfer(
                            TransferProgressState(
                                transferId = payload.transferId,
                                fileName = payload.transferId.take(8),
                                direction = "receiving",
                                transferredBytes = 0L,
                                totalBytes = 0L,
                                completed = false,
                                error = t.message ?: "Verification failed",
                            )
                        )
                        sendFileAck(originId, payload.transferId, false, false, t.message)
                    }
                }
            }
            is PacketPayload.FileCancel -> {
                transferManager.handleCancel(payload.transferId)
                BifrostRepository.addLog("Transfer cancelled: ${payload.transferId.take(8)}")
            }
            is PacketPayload.FileAck -> {
                val status = if (payload.verified) "verified" else "failed (${payload.error})"
                BifrostRepository.addLog("File ACK from ${envelope.originId}: $status")
            }
            is PacketPayload.NotificationDismiss -> {
                BifrostNotificationListenerService.dismissByKey(payload.notifKey)
                BifrostRepository.addLog("Dismissed notification on phone")
            }
            is PacketPayload.Pong, is PacketPayload.Ping, is PacketPayload.NotificationPost -> {
                // Ping already replied in BifrostWebSocketClient; NotificationPost is Android->Desktop
            }
        }
    }

    private fun handleIncomingChunk(chunk: FileChunkFrame) {
        try {
            val progress = transferManager.handleChunk(chunk)
            BifrostRepository.upsertTransfer(progress)
        } catch (t: Throwable) {
            Log.e(TAG, "Chunk error for ${chunk.transferId}: ${t.message}")
            val originId = transferManager.originForTransfer(chunk.transferId.toString())
            if (originId != null) {
                sendFileAck(originId, chunk.transferId.toString(), false, false, t.message)
            }
        }
    }

    private fun sendFileAck(
        targetDeviceId: String,
        transferId: String,
        completed: Boolean,
        verified: Boolean,
        error: String?,
    ) {
        val env = PacketEnvelope.newUnicast(
            originId = BifrostRepository.settings.value.deviceId,
            targetId = targetDeviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = PacketPayload.FileAck(
                transferId = transferId,
                completed = completed,
                verified = verified,
                error = error,
            ),
        )
        wsClient.sendControlEnvelope(env)
    }

    fun launchSendFile(uri: Uri, targetDeviceId: String?) {
        lifecycleScope.launch(Dispatchers.IO) {
            if (!wsClient.isConnected()) {
                BifrostRepository.addLog("Cannot send file: not connected")
                return@launch
            }
            val transferUuid = UUID.randomUUID()
            val transferId = transferUuid.toString()
            val (fileName, mimeType) = resolveFileMeta(uri)

            try {
                // Pass 1: streaming SHA-256 + exact byte count (O(64 KiB) RAM)
                val fullDigest = MessageDigest.getInstance("SHA-256")
                val buf = ByteArray(BifrostConstants.DEFAULT_CHUNK_SIZE)
                var totalBytes = 0L
                contentResolver.openInputStream(uri)?.use { stream ->
                    while (true) {
                        val read = stream.read(buf)
                        if (read <= 0) break
                        fullDigest.update(buf, 0, read)
                        totalBytes += read.toLong()
                    }
                } ?: throw IllegalStateException("Unable to read URI: $uri")

                val fileShaHex = BifrostCrypto.toHexLower(fullDigest.digest())
                val chunkSize = BifrostConstants.DEFAULT_CHUNK_SIZE
                val totalChunks = if (totalBytes == 0L) {
                    0L
                } else {
                    (totalBytes + chunkSize - 1L) / chunkSize.toLong()
                }

                val offer = PacketPayload.FileOffer(
                    transferId = transferId,
                    fileName = fileName,
                    mimeType = mimeType,
                    totalBytes = totalBytes,
                    chunkSize = chunkSize,
                    totalChunks = totalChunks,
                    fileSha256 = fileShaHex,
                )

                val localId = BifrostRepository.settings.value.deviceId
                val offerEnv = if (targetDeviceId != null) {
                    PacketEnvelope.newUnicast(
                        originId = localId,
                        targetId = targetDeviceId,
                        lamportTs = clipboardTracker?.tickLamport() ?: 1L,
                        payload = offer,
                    )
                } else {
                    PacketEnvelope.newBroadcast(
                        originId = localId,
                        lamportTs = clipboardTracker?.tickLamport() ?: 1L,
                        payload = offer,
                    )
                }

                if (!wsClient.sendControlEnvelope(offerEnv)) {
                    throw IllegalStateException("Failed to send file_offer")
                }

                BifrostRepository.upsertTransfer(
                    TransferProgressState(
                        transferId = transferId,
                        fileName = fileName,
                        direction = "sending",
                        transferredBytes = 0L,
                        totalBytes = totalBytes,
                    )
                )
                BifrostRepository.addLog("Sending $fileName ($totalBytes B)...")

                // Pass 2: stream 64 KiB binary chunks (0x02)
                var chunkIndex = 0L
                var sentBytes = 0L
                if (totalBytes > 0L) {
                    contentResolver.openInputStream(uri)?.use { stream ->
                        while (true) {
                            val read = readFully(stream, buf)
                            if (read <= 0) break
                            val slice = if (read == buf.size) buf.copyOf() else buf.copyOf(read)
                            val chunkFrame = FileChunkFrame(
                                transferId = transferUuid,
                                chunkIndex = chunkIndex,
                                chunkSha256 = BifrostCrypto.sha256(slice),
                                data = slice,
                            )
                            if (!wsClient.sendFileChunk(chunkFrame)) {
                                throw IllegalStateException("Connection dropped during file send")
                            }
                            chunkIndex += 1L
                            sentBytes += read.toLong()
                            BifrostRepository.upsertTransfer(
                                TransferProgressState(
                                    transferId = transferId,
                                    fileName = fileName,
                                    direction = "sending",
                                    transferredBytes = sentBytes,
                                    totalBytes = totalBytes,
                                )
                            )
                        }
                    } ?: throw IllegalStateException("Unable to re-open URI for streaming")
                }

                val completePayload = PacketPayload.FileComplete(transferId = transferId)
                val completeEnv = if (targetDeviceId != null) {
                    PacketEnvelope.newUnicast(
                        originId = localId,
                        targetId = targetDeviceId,
                        lamportTs = clipboardTracker?.tickLamport() ?: 1L,
                        payload = completePayload,
                    )
                } else {
                    PacketEnvelope.newBroadcast(
                        originId = localId,
                        lamportTs = clipboardTracker?.tickLamport() ?: 1L,
                        payload = completePayload,
                    )
                }
                wsClient.sendControlEnvelope(completeEnv)

                BifrostRepository.upsertTransfer(
                    TransferProgressState(
                        transferId = transferId,
                        fileName = fileName,
                        direction = "sending",
                        transferredBytes = totalBytes,
                        totalBytes = totalBytes,
                        completed = true,
                    )
                )
                BifrostRepository.addLog("Sent $fileName")
            } catch (t: Throwable) {
                Log.e(TAG, "File send failed: ${t.message}", t)
                BifrostRepository.upsertTransfer(
                    TransferProgressState(
                        transferId = transferId,
                        fileName = fileName,
                        direction = "sending",
                        transferredBytes = 0L,
                        totalBytes = 0L,
                        completed = false,
                        error = t.message ?: "Send failed",
                    )
                )
                BifrostRepository.addLog("Send failed ($fileName): ${t.message}")
            }
        }
    }

    private fun readFully(stream: java.io.InputStream, buf: ByteArray): Int {
        var offset = 0
        while (offset < buf.size) {
            val n = stream.read(buf, offset, buf.size - offset)
            if (n <= 0) break
            offset += n
        }
        return offset
    }

    private fun resolveFileMeta(uri: Uri): Pair<String, String> {
        var name = "bifrost_file"
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) {
                    name = c.getString(idx)?.takeIf { it.isNotBlank() } ?: name
                }
            }
        }
        val mime = contentResolver.getType(uri) ?: "application/octet-stream"
        return name to mime
    }

    private fun sendNotificationPosted(payload: PacketPayload.NotificationPost) {
        if (BifrostRepository.syncPaused.value || !wsClient.isConnected()) return
        val env = PacketEnvelope.newBroadcast(
            originId = BifrostRepository.settings.value.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = payload,
        )
        wsClient.sendControlEnvelope(env)
    }

    private fun sendNotificationDismissed(notifKey: String) {
        if (BifrostRepository.syncPaused.value || !wsClient.isConnected()) return
        val env = PacketEnvelope.newBroadcast(
            originId = BifrostRepository.settings.value.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = PacketPayload.NotificationDismiss(notifKey = notifKey),
        )
        wsClient.sendControlEnvelope(env)
    }

    private fun registerScreenReceiver() {
        if (screenReceiverRegistered) return
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
        }
        ContextCompat.registerReceiver(
            this,
            screenReceiver,
            filter,
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        screenReceiverRegistered = true
    }

    private fun unregisterScreenReceiver() {
        if (!screenReceiverRegistered) return
        runCatching { unregisterReceiver(screenReceiver) }
        screenReceiverRegistered = false
    }

    private fun registerBatteryReceiver() {
        if (batteryReceiverRegistered) return
        val sticky = ContextCompat.registerReceiver(
            this,
            batteryReceiver,
            IntentFilter(Intent.ACTION_BATTERY_CHANGED),
            ContextCompat.RECEIVER_EXPORTED,
        )
        batteryReceiverRegistered = true
        if (sticky != null) {
            batteryReceiver.onReceive(this, sticky)
        }
    }

    private fun unregisterBatteryReceiver() {
        if (!batteryReceiverRegistered) return
        runCatching { unregisterReceiver(batteryReceiver) }
        batteryReceiverRegistered = false
    }

    private fun createNotificationChannels() {
        val serviceChannel = NotificationChannel(
            CHANNEL_SERVICE,
            "Bifrost Mesh Sync",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Persistent low-power connection for clipboard, files, and notifications"
            setShowBadge(false)
        }
        val transferChannel = NotificationChannel(
            CHANNEL_TRANSFERS,
            "Bifrost File Transfers",
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = "Notifications when files arrive in Downloads/Bifrost"
        }
        notificationManager.createNotificationChannel(serviceChannel)
        notificationManager.createNotificationChannel(transferChannel)
    }

    private fun startForegroundWithTypes(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIF_ID_SERVICE,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIF_ID_SERVICE,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIF_ID_SERVICE, notification)
        }
    }

    private fun updateForegroundNotification() {
        runCatching {
            notificationManager.notify(NOTIF_ID_SERVICE, buildServiceNotification())
        }
    }

    private fun buildServiceNotification(): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val clipIntent = Intent(this, ClipboardCaptureActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION
        }
        val clipPending = PendingIntent.getActivity(
            this,
            1,
            clipIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val pauseIntent = Intent(this, BifrostForegroundService::class.java).apply {
            action = ACTION_TOGGLE_PAUSE
        }
        val pausePending = PendingIntent.getService(
            this,
            2,
            pauseIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val paused = BifrostRepository.syncPaused.value
        val peerCount = BifrostRepository.peers.value.size
        val statusText = when (val st = BifrostRepository.connectionState.value) {
            is ConnectionState.Connected -> {
                val base = "Connected • $peerCount peer(s)"
                if (paused) "$base (Paused)" else base
            }
            is ConnectionState.Connecting -> "Connecting to ${st.endpoint}..."
            is ConnectionState.WaitingForNetwork -> "Waiting for network..."
            ConnectionState.Disconnected -> "Disconnected"
        }

        return NotificationCompat.Builder(this, CHANNEL_SERVICE)
            .setSmallIcon(R.drawable.ic_bifrost_notification)
            .setContentTitle("Bifrost")
            .setContentText(statusText)
            .setOngoing(true)
            .setSilent(true)
            .setContentIntent(openPending)
            .addAction(0, "Sync Clipboard", clipPending)
            .addAction(0, if (paused) "Resume" else "Pause", pausePending)
            .build()
    }

    private fun showTransferCompleteNotification(fileName: String, location: String) {
        val notif = NotificationCompat.Builder(this, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_bifrost_notification)
            .setContentTitle("Received $fileName")
            .setContentText("Saved to $location")
            .setAutoCancel(true)
            .build()
        notificationManager.notify(
            NOTIF_ID_TRANSFER_BASE + (fileName.hashCode() and 0x3FF),
            notif,
        )
    }
}
