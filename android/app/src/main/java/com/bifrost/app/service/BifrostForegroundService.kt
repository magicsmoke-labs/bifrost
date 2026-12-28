package com.bifrost.app.service

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.projection.MediaProjectionManager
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
import com.bifrost.app.clipboard.ClipboardMime
import com.bifrost.app.clipboard.ClipboardTracker
import com.bifrost.app.clipboard.ScreenshotObserver
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.media.RemoteCameraController
import com.bifrost.app.media.RemoteInputInjector
import com.bifrost.app.media.ScreenCapturePermissionActivity
import com.bifrost.app.media.ScreenMirrorStreamer
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.FileChunkFrame
import com.bifrost.app.protocol.PacketEnvelope
import com.bifrost.app.protocol.PacketPayload
import com.bifrost.app.protocol.TransportKind
import com.bifrost.app.protocol.VideoStreamFrame
import com.bifrost.app.protocol.WifiDirectCredentials
import com.bifrost.app.shizuku.ShizukuHelper
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.InputStream
import java.lang.ref.WeakReference
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Single persistent foreground service managing Bifrost v2:
 * - Encrypted WebSocket mesh with LAN-first dual-path racing & fast failover
 * - Screen-state gated battery telemetry (zero Doze wakeups when screen OFF)
 * - Dual-mode Android 14/15/16 clipboard sync (16 MiB cap) + HyperOS ScreenshotObserver
 * - Streaming 64 KiB file drops (sender & receiver)
 * - Bi-directional notification forwarding + inline quick-reply + media & call sync
 * - Screen mirroring (`0x03`), remote input injection, remote camera (`0x04`), Find My Device, URL handoff
 * - Android 14/15/16 safe dynamic foreground service type upgrades (`mediaProjection`, `camera`)
 */
class BifrostForegroundService : LifecycleService() {
    companion object {
        private const val TAG = "BifrostService"
        private const val CHANNEL_SERVICE = "bifrost_service"
        private const val CHANNEL_TRANSFERS = "bifrost_transfers"
        private const val CHANNEL_TRANSFER_PROGRESS = "bifrost_transfer_progress"
        private const val NOTIF_ID_SERVICE = 9477
        private const val NOTIF_ID_TRANSFER_BASE = 9500
        private const val NOTIF_ID_TRANSFER_PROGRESS_BASE = 10500
        private const val TRANSFER_NOTIF_THROTTLE_MS = 250L

        const val ACTION_START = "com.bifrost.app.action.START"
        const val ACTION_STOP = "com.bifrost.app.action.STOP"
        const val ACTION_RECONNECT = "com.bifrost.app.action.RECONNECT"
        const val ACTION_TOGGLE_PAUSE = "com.bifrost.app.action.TOGGLE_PAUSE"
        const val ACTION_RELOAD_CLIPBOARD_MODE = "com.bifrost.app.action.RELOAD_CLIPBOARD_MODE"
        const val ACTION_RELOAD_SCREENSHOT_OBSERVER = "com.bifrost.app.action.RELOAD_SCREENSHOT_OBSERVER"
        const val ACTION_PUSH_TEXT = "com.bifrost.app.action.PUSH_TEXT"
        const val ACTION_PUSH_PNG = "com.bifrost.app.action.PUSH_PNG"
        const val ACTION_SEND_FILE = "com.bifrost.app.action.SEND_FILE"
        const val ACTION_STOP_RING = "com.bifrost.app.action.STOP_RING"
        const val ACTION_CONNECT_WIFI_DIRECT = "com.bifrost.app.action.CONNECT_WIFI_DIRECT"
        const val ACTION_HOST_WIFI_DIRECT = "com.bifrost.app.action.HOST_WIFI_DIRECT"
        const val ACTION_DISCONNECT_WIFI_DIRECT = "com.bifrost.app.action.DISCONNECT_WIFI_DIRECT"
        const val ACTION_DEBUG_DROP_CONNECTION = "com.bifrost.app.action.DEBUG_DROP_CONNECTION"
        const val ACTION_DEBUG_SEND_LOCAL_FILE = "com.bifrost.app.action.DEBUG_SEND_LOCAL_FILE"

        const val EXTRA_TEXT = "extra_text"
        const val EXTRA_PNG_BYTES = "extra_png_bytes"
        const val EXTRA_FILE_URI = "extra_file_uri"
        const val EXTRA_LOCAL_FILE_PATH = "extra_local_file_path"
        const val EXTRA_FILE_NAME = "extra_file_name"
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

        fun stopRinging(context: Context) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.stopRingAlert()
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_STOP_RING
                }
                context.startService(intent)
            }
        }

        fun connectWifiDirect(context: Context) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.connectWifiDirectFromSettings()
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_CONNECT_WIFI_DIRECT
                }
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun hostWifiDirectGroup(context: Context) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.wifiDirectManager.startLocalP2pGroup()
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_HOST_WIFI_DIRECT
                }
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun disconnectWifiDirect(context: Context) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.wifiDirectManager.disconnect()
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_DISCONNECT_WIFI_DIRECT
                }
                context.startService(intent)
            }
        }

        fun reloadClipboardMode(context: Context) {
            instanceRef?.get()?.reloadClipboardController()
        }

        fun reloadScreenshotObserver(context: Context) {
            instanceRef?.get()?.reloadScreenshotAutoSync()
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

        fun pushExplicitPng(context: Context, pngBytes: ByteArray) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.clipboardController?.publishExplicitPng(pngBytes)
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_PUSH_PNG
                    putExtra(EXTRA_PNG_BYTES, pngBytes)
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

        fun sendLocalFileForDebug(
            context: Context,
            filePath: String,
            fileName: String,
            targetDeviceId: String?,
        ) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.launchSendLocalFile(File(filePath), fileName, targetDeviceId)
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_DEBUG_SEND_LOCAL_FILE
                    putExtra(EXTRA_LOCAL_FILE_PATH, filePath)
                    putExtra(EXTRA_FILE_NAME, fileName)
                    putExtra(EXTRA_TARGET_DEVICE_ID, targetDeviceId)
                }
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun dropConnectionForDebug(context: Context) {
            val svc = instanceRef?.get()
            if (svc != null) {
                svc.wsClient.forceDropConnection()
            } else {
                val intent = Intent(context, BifrostForegroundService::class.java).apply {
                    action = ACTION_DEBUG_DROP_CONNECTION
                }
                context.startService(intent)
            }
        }

        fun onMediaProjectionGranted(
            context: Context,
            resultCode: Int,
            data: Intent,
            sessionId: String,
            maxWidth: Int,
            fps: Int,
            quality: Int,
        ) {
            instanceRef?.get()?.startScreenMirrorWithProjection(
                resultCode = resultCode,
                data = data,
                sessionId = sessionId,
                maxWidth = maxWidth,
                fps = fps,
                quality = quality,
            )
        }

        fun onMediaProjectionDenied(sessionId: String, reason: String) {
            instanceRef?.get()?.sendScreenStatus(
                sessionId = sessionId,
                active = false,
                error = reason,
            )
        }

        fun forwardNotificationPosted(payload: PacketPayload.NotificationPost) {
            instanceRef?.get()?.sendBroadcastPayload(payload)
        }

        fun forwardNotificationDismissed(notifKey: String) {
            instanceRef?.get()?.sendBroadcastPayload(
                PacketPayload.NotificationDismiss(notifKey = notifKey)
            )
        }

        fun forwardMediaState(payload: PacketPayload.MediaState) {
            instanceRef?.get()?.sendBroadcastPayload(payload)
        }

        fun forwardCallState(payload: PacketPayload.CallState) {
            instanceRef?.get()?.sendBroadcastPayload(payload)
        }
    }

    private lateinit var notificationManager: NotificationManager
    private lateinit var wsClient: BifrostWebSocketClient
    private lateinit var transferManager: BifrostIncomingTransferManager
    private val incomingTransferExecutor = java.util.concurrent.Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "bifrost-rx-transfer").apply { isDaemon = true }
    }
    private lateinit var ringAlertManager: RingAlertManager
    private lateinit var screenMirrorStreamer: ScreenMirrorStreamer
    private lateinit var remoteInputInjector: RemoteInputInjector
    private lateinit var remoteCameraController: RemoteCameraController
    private lateinit var wifiDirectManager: WifiDirectManager

    private class TransferNotifTracker(
        val startedAtMs: Long,
        var lastNotifMs: Long = 0L,
        var lastSampleMs: Long = startedAtMs,
        var lastSampleBytes: Long = 0L,
        var smoothedBytesPerSec: Double = 0.0,
    )

    private val transferNotifTrackers = ConcurrentHashMap<String, TransferNotifTracker>()

    private var clipboardTracker: ClipboardTracker? = null
    private var clipboardController: ClipboardController? = null
    private var screenshotObserver: ScreenshotObserver? = null
    private var connectJob: Job? = null

    private var screenOn: Boolean = true
    private var batteryPercent: Int? = null
    private var isCharging: Boolean? = null
    private var lastReportedBattery: Int? = null
    private var lastReportedCharging: Boolean? = null
    private var batteryReceiverRegistered = false
    private var screenReceiverRegistered = false

    @Volatile
    private var mediaProjectionFgsActive: Boolean = false

    @Volatile
    private var cameraFgsActive: Boolean = false

    @Volatile
    private var connectedServerDeviceId: String? = null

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
        ShizukuHelper.init(applicationContext)
        ShizukuHelper.addOnServiceReadyListener {
            BifrostRepository.refreshPrivilegeProbe()
            reloadClipboardController()
        }

        notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        createNotificationChannels()

        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        screenOn = pm.isInteractive

        transferManager = BifrostIncomingTransferManager(applicationContext)
        ringAlertManager = RingAlertManager(applicationContext)

        screenMirrorStreamer = ScreenMirrorStreamer(
            context = applicationContext,
            scope = lifecycleScope,
            onFrameReady = { frame ->
                wsClient.sendVideoFrame(BifrostConstants.FRAME_KIND_SCREEN_FRAME, frame)
            },
            onStopped = { sessionId, error ->
                mediaProjectionFgsActive = false
                refreshForegroundServiceTypes()
                sendScreenStatus(sessionId, active = false, error = error)
            },
        )

        remoteInputInjector = RemoteInputInjector(
            context = applicationContext,
            isRootAvailable = { BifrostRepository.clipboardModeStatus.value.rootAvailable },
            isShizukuAvailable = { ShizukuHelper.status.value.ready },
        )

        remoteCameraController = RemoteCameraController(
            context = applicationContext,
            lifecycleOwner = this,
            onPreviewFrame = { frame ->
                wsClient.sendVideoFrame(BifrostConstants.FRAME_KIND_CAMERA_FRAME, frame)
            },
            onPhotoCaptured = { file, _ ->
                lifecycleScope.launch(Dispatchers.IO) {
                    launchSendLocalFile(file, file.name, targetDeviceId = null)
                    runCatching {
                        val bmp = BitmapFactory.decodeFile(file.absolutePath)
                        if (bmp != null) {
                            try {
                                val pngBytes = ByteArrayOutputStream().use { baos ->
                                    bmp.compress(Bitmap.CompressFormat.PNG, 100, baos)
                                    baos.toByteArray()
                                }
                                clipboardController?.publishExplicitPng(pngBytes)
                            } finally {
                                bmp.recycle()
                            }
                        }
                    }
                }
            },
            onStatusChanged = { sessionId, facing, active, error ->
                if (!active) {
                    cameraFgsActive = false
                    refreshForegroundServiceTypes()
                }
                sendCameraStatus(sessionId, facing, active, error)
            },
        )

        wsClient = BifrostWebSocketClient(
            context = applicationContext,
            scope = lifecycleScope,
            callbacks = object : BifrostWebSocketClient.Callbacks {
                override fun onConnectionStateChanged(state: ConnectionState) {
                    if ((state is ConnectionState.Disconnected || state is ConnectionState.WaitingForNetwork) &&
                        remoteCameraController.isActive
                    ) {
                        remoteCameraController.stopPreview(notify = false)
                        cameraFgsActive = false
                        refreshForegroundServiceTypes()
                    }
                    BifrostRepository.updateConnectionState(state, wsClient.reconnectCount())
                    updateForegroundNotification()
                }

                override fun onHandshakeCompleted(
                    endpoint: String,
                    serverDeviceId: String,
                    transportKind: TransportKind,
                ) {
                    connectedServerDeviceId = serverDeviceId
                    BifrostRepository.updateReconnectCount(wsClient.reconnectCount())
                    BifrostRepository.addLog("Connected to $serverDeviceId via ${transportKind.wireName}")
                    sendPresenceUpdate()
                    updateForegroundNotification()
                }

                override fun onRttMeasured(rttMs: Int) {
                    val serverId = connectedServerDeviceId
                    if (serverId != null) {
                        BifrostRepository.updatePeerRtt(serverId, rttMs, wsClient.currentTransportKind)
                    }
                    sendPresenceUpdate()
                }

                override fun onControlEnvelope(envelope: PacketEnvelope) {
                    handleIncomingEnvelope(envelope)
                }

                override fun onFileChunk(chunk: FileChunkFrame) {
                    handleIncomingChunk(chunk)
                }

                override fun onVideoFrame(frameKind: Byte, frame: VideoStreamFrame) {
                    // Android is primarily a video sender; incoming video frames are safely ignored.
                }

                override fun nextLamportTs(): Long {
                    return clipboardTracker?.tickLamport() ?: 1L
                }

                override fun localDeviceId(): String {
                    return BifrostRepository.settings.value.deviceId
                }

                override fun lastClipboardSha256(): String? {
                    return clipboardTracker?.currentState()?.sha256
                }
            },
        )
        wsClient.setScreenOn(screenOn)

        wifiDirectManager = WifiDirectManager(
            context = applicationContext,
            callbacks = object : WifiDirectManager.Callbacks {
                override fun onStateChanged(state: WifiDirectLinkState) {
                    BifrostRepository.updateWifiDirectState(state)
                    when (state) {
                        is WifiDirectLinkState.Connected -> {
                            BifrostRepository.addLog("Wi-Fi Direct linked: ${state.ssid} (${state.hostIp})")
                        }
                        is WifiDirectLinkState.HostingGroup -> {
                            BifrostRepository.addLog("Hosting 5 GHz Wi-Fi Direct: ${state.ssid}")
                        }
                        is WifiDirectLinkState.Error -> {
                            BifrostRepository.addLog("Wi-Fi Direct: ${state.message}")
                        }
                        else -> Unit
                    }
                    updateForegroundNotification()
                }

                override fun onDirectNetworkReady(network: android.net.Network, endpointUrl: String) {
                    wsClient.setWifiDirectLink(network, endpointUrl)
                    // Force an immediate reconnect so any stalled LAN dial or backoff sleep
                    // switches over to the bound Wi-Fi Direct link right away.
                    scheduleConnect(forceReconnect = true)
                }

                override fun onDirectNetworkLost() {
                    wsClient.setWifiDirectLink(null, null)
                }
            },
        )

        registerScreenReceiver()
        if (screenOn) {
            registerBatteryReceiver()
        }

        startForegroundWithTypes(buildServiceNotification())
        BifrostRepository.updateServiceRunning(true)

        scheduleConnect(forceReconnect = false)
    }

    private fun scheduleConnect(forceReconnect: Boolean) {
        if (!forceReconnect && connectJob?.isActive == true) {
            return
        }
        connectJob?.cancel()
        connectJob = lifecycleScope.launch(Dispatchers.IO) {
            val loaded = BifrostRepository.loadSettings(applicationContext)
            BifrostRepository.setServiceEnabledPersisted(applicationContext, true)
            initClipboardStack(loaded)
            wsClient.start(loaded.endpoints, loaded.pairingKey, forceReconnect = forceReconnect)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        when (intent?.action) {
            ACTION_START -> {
                scheduleConnect(forceReconnect = false)
            }
            ACTION_STOP -> {
                connectJob?.cancel()
                lifecycleScope.launch(Dispatchers.IO) {
                    BifrostRepository.setServiceEnabledPersisted(applicationContext, false)
                }
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_RECONNECT -> {
                scheduleConnect(forceReconnect = true)
            }
            ACTION_TOGGLE_PAUSE -> {
                toggleSyncPaused()
            }
            ACTION_RELOAD_CLIPBOARD_MODE -> {
                reloadClipboardController()
            }
            ACTION_RELOAD_SCREENSHOT_OBSERVER -> {
                reloadScreenshotAutoSync()
            }
            ACTION_PUSH_TEXT -> {
                val text = intent.getStringExtra(EXTRA_TEXT)
                if (!text.isNullOrEmpty()) {
                    clipboardController?.publishExplicitText(text)
                }
            }
            ACTION_PUSH_PNG -> {
                val png = intent.getByteArrayExtra(EXTRA_PNG_BYTES)
                if (png != null && png.isNotEmpty()) {
                    clipboardController?.publishExplicitPng(png)
                }
            }
            ACTION_SEND_FILE -> {
                val uriStr = intent.getStringExtra(EXTRA_FILE_URI)
                val targetId = intent.getStringExtra(EXTRA_TARGET_DEVICE_ID)
                if (!uriStr.isNullOrBlank()) {
                    launchSendFile(Uri.parse(uriStr), targetId)
                }
            }
            ACTION_DEBUG_SEND_LOCAL_FILE -> {
                val path = intent.getStringExtra(EXTRA_LOCAL_FILE_PATH)
                val name = intent.getStringExtra(EXTRA_FILE_NAME) ?: "debug.bin"
                val targetId = intent.getStringExtra(EXTRA_TARGET_DEVICE_ID)
                if (!path.isNullOrBlank()) {
                    launchSendLocalFile(File(path), name, targetId)
                }
            }
            ACTION_STOP_RING -> {
                stopRingAlert()
            }
            ACTION_CONNECT_WIFI_DIRECT -> {
                connectWifiDirectFromSettings()
            }
            ACTION_HOST_WIFI_DIRECT -> {
                wifiDirectManager.startLocalP2pGroup()
            }
            ACTION_DISCONNECT_WIFI_DIRECT -> {
                wifiDirectManager.disconnect()
            }
            ACTION_DEBUG_DROP_CONNECTION -> {
                wsClient.forceDropConnection()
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
        screenshotObserver?.stop()
        screenshotObserver = null
        screenMirrorStreamer.stop(notify = false)
        remoteCameraController.shutdown()
        remoteInputInjector.close()
        ringAlertManager.stopRinging()
        BifrostRepository.updateRingActive(false)
        wifiDirectManager.disconnect()
        clipboardController?.stop()
        ShizukuHelper.unbindUserService()
        wsClient.stop()
        transferManager.cancelAll()
        cancelAllTransferProgressNotifications()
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
        applyScreenshotObserverState(settings.screenshotAutoSync)
    }

    private fun applyScreenshotObserverState(enabled: Boolean) {
        if (enabled) {
            if (screenshotObserver == null) {
                screenshotObserver = ScreenshotObserver(
                    context = applicationContext,
                    scope = lifecycleScope,
                    onScreenshotCaptured = { pngBytes, alias ->
                        if (!BifrostRepository.syncPaused.value) {
                            val pushed = clipboardController?.publishExplicitPng(pngBytes, alias) ?: false
                            if (pushed) {
                                BifrostRepository.addLog("Auto-synced screenshot (${pngBytes.size} B)")
                            }
                        }
                    },
                )
            }
            screenshotObserver?.start()
        } else {
            screenshotObserver?.stop()
        }
    }

    fun reloadClipboardController() {
        val pref = BifrostRepository.settings.value.clipboardModePref
        clipboardController?.start(pref)
    }

    fun reloadScreenshotAutoSync() {
        val enabled = BifrostRepository.settings.value.screenshotAutoSync
        applyScreenshotObserverState(enabled)
    }

    fun toggleSyncPaused() {
        val next = !BifrostRepository.syncPaused.value
        BifrostRepository.updateSyncPaused(next)
        BifrostRepository.addLog(if (next) "Sync paused" else "Sync resumed")
        sendPresenceUpdate()
        updateForegroundNotification()
    }

    private fun stopRingAlert() {
        ringAlertManager.stopRinging()
        BifrostRepository.updateRingActive(false)
        BifrostRepository.addLog("Stopped Find My Device ring")
    }

    private fun connectWifiDirectFromSettings() {
        lifecycleScope.launch(Dispatchers.IO) {
            val loaded = BifrostRepository.loadSettings(applicationContext)
            val creds = loaded.wifiDirect
            if (creds == null || creds.ssid.isBlank() || creds.passphrase.isBlank()) {
                BifrostRepository.updateWifiDirectState(
                    WifiDirectLinkState.Error(
                        "No Wi-Fi Direct credentials saved yet. Enable Wi-Fi Direct on Desktop and scan its QR code."
                    )
                )
                return@launch
            }
            wifiDirectManager.connectToDesktop(
                ssid = creds.ssid,
                passphrase = creds.passphrase,
                fallbackHost = creds.host,
                port = creds.port,
            )
        }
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
            transportKind = wsClient.currentTransportKind,
            rttMs = wsClient.currentRttMs,
        )
        val env = PacketEnvelope.newBroadcast(
            originId = s.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = payload,
        )
        wsClient.sendControlEnvelope(env, bufferOnDisconnect = false)
    }

    private fun sendBroadcastPayload(payload: PacketPayload) {
        if (BifrostRepository.syncPaused.value) return
        val env = PacketEnvelope.newBroadcast(
            originId = BifrostRepository.settings.value.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = payload,
        )
        wsClient.sendControlEnvelope(env)
    }

    private fun sendScreenStatus(sessionId: String, active: Boolean, error: String?) {
        val env = PacketEnvelope.newBroadcast(
            originId = BifrostRepository.settings.value.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = PacketPayload.ScreenControl(
                sessionId = sessionId,
                action = "status",
                active = active,
                error = error,
            ),
        )
        wsClient.sendControlEnvelope(env, bufferOnDisconnect = false)
    }

    private fun sendCameraStatus(
        sessionId: String,
        facing: String,
        active: Boolean,
        error: String?,
    ) {
        val env = PacketEnvelope.newBroadcast(
            originId = BifrostRepository.settings.value.deviceId,
            lamportTs = clipboardTracker?.tickLamport() ?: 1L,
            payload = PacketPayload.CameraControl(
                sessionId = sessionId,
                action = "status",
                facing = facing,
                active = active,
                error = error,
            ),
        )
        wsClient.sendControlEnvelope(env, bufferOnDisconnect = false)
    }

    private fun startScreenMirrorWithProjection(
        resultCode: Int,
        data: Intent,
        sessionId: String,
        maxWidth: Int,
        fps: Int,
        quality: Int,
    ) {
        try {
            // Android 14/15/16 requires upgrading startForeground type to MEDIA_PROJECTION
            // ONLY AFTER Activity.RESULT_OK is obtained, and BEFORE getMediaProjection().
            mediaProjectionFgsActive = true
            refreshForegroundServiceTypes()

            val mpm = getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
            val projection = mpm.getMediaProjection(resultCode, data)
            if (projection == null) {
                mediaProjectionFgsActive = false
                refreshForegroundServiceTypes()
                sendScreenStatus(sessionId, active = false, error = "getMediaProjection returned null")
                return
            }
            screenMirrorStreamer.startWithMediaProjection(
                projection = projection,
                sessionId = sessionId,
                maxWidth = maxWidth,
                fps = fps,
                quality = quality,
            )
            sendScreenStatus(sessionId, active = true, error = null)
            BifrostRepository.addLog("Started screen mirroring")
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to start MediaProjection mirror: ${t.message}", t)
            mediaProjectionFgsActive = false
            refreshForegroundServiceTypes()
            sendScreenStatus(sessionId, active = false, error = t.message ?: "Screen capture failed")
        }
    }

    private fun handleIncomingEnvelope(envelope: PacketEnvelope) {
        clipboardTracker?.observeRemoteLamport(envelope.lamportTs)

        when (val payload = envelope.payload) {
            is PacketPayload.PresenceUpdate -> {
                if (payload.deviceId != BifrostRepository.settings.value.deviceId) {
                    val effectiveTransport = payload.transportKind
                        ?: if (payload.deviceId == connectedServerDeviceId) wsClient.currentTransportKind else null
                    val effectiveRtt = payload.rttMs
                        ?: if (payload.deviceId == connectedServerDeviceId) wsClient.currentRttMs else null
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
                            transportKind = effectiveTransport,
                            rttMs = effectiveRtt,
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
                        val textPreview = if (clipToWrite.mime == ClipboardMime.PLAIN_TEXT) {
                            clipToWrite.bytes.toString(Charsets.UTF_8)
                        } else {
                            null
                        }
                        BifrostRepository.recordReceivedClipboard(
                            sha256 = clipToWrite.sha256Hex,
                            mime = clipToWrite.mime.mimeType,
                            text = textPreview,
                        )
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
                incomingTransferExecutor.execute {
                    try {
                        val progress = transferManager.handleOffer(envelope.originId, payload)
                        BifrostRepository.upsertTransfer(progress)
                        showTransferProgressNotification(
                            transferId = progress.transferId,
                            fileName = progress.fileName,
                            direction = "receiving",
                            transferredBytes = 0L,
                            totalBytes = progress.totalBytes,
                            force = true,
                        )
                        BifrostRepository.addLog("Receiving file: ${payload.fileName}")
                    } catch (t: Throwable) {
                        Log.e(TAG, "Failed to accept file_offer: ${t.message}")
                        cancelTransferProgressNotification(payload.transferId)
                        sendFileAck(envelope.originId, payload.transferId, false, false, t.message)
                    }
                }
            }
            is PacketPayload.FileComplete -> {
                incomingTransferExecutor.execute {
                    val originId = transferManager.originForTransfer(payload.transferId)
                        ?: envelope.originId
                    try {
                        val (completed, senderId) = transferManager.handleComplete(payload.transferId)
                        cancelTransferProgressNotification(completed.transferId)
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
                        BifrostRepository.recordReceivedFile(
                            ReceivedFileRecord(
                                fileName = completed.fileName,
                                path = completed.displayLocation,
                                sizeBytes = completed.totalBytes,
                                sha256 = completed.sha256Hex,
                            )
                        )
                        BifrostRepository.addLog("Saved ${completed.fileName} -> ${completed.displayLocation}")
                        sendFileAck(senderId, completed.transferId, true, true, null)
                        showTransferCompleteNotification(completed)
                    } catch (t: Throwable) {
                        Log.e(TAG, "File verification failed: ${t.message}")
                        cancelTransferProgressNotification(payload.transferId)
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
                incomingTransferExecutor.execute {
                    transferManager.handleCancel(payload.transferId)
                    cancelTransferProgressNotification(payload.transferId)
                    BifrostRepository.addLog("Transfer cancelled: ${payload.transferId.take(8)}")
                }
            }
            is PacketPayload.FileAck -> {
                val status = if (payload.verified) "verified" else "failed (${payload.error})"
                BifrostRepository.addLog("File ACK from ${envelope.originId}: $status")
            }
            is PacketPayload.NotificationDismiss -> {
                BifrostNotificationListenerService.dismissByKey(payload.notifKey)
                BifrostRepository.addLog("Dismissed notification on phone")
            }
            is PacketPayload.NotificationAction -> {
                val ok = BifrostNotificationListenerService.executeNotificationAction(
                    notifKey = payload.notifKey,
                    actionId = payload.actionId,
                    replyText = payload.replyText,
                )
                BifrostRepository.addLog(
                    if (ok) "Sent quick reply from ${envelope.originId}"
                    else "Quick reply unavailable for notification"
                )
            }
            is PacketPayload.ScreenControl -> {
                handleScreenControl(payload)
            }
            is PacketPayload.InputEvent -> {
                lifecycleScope.launch(Dispatchers.IO) {
                    remoteInputInjector.inject(payload)
                }
            }
            is PacketPayload.CameraControl -> {
                handleCameraControl(payload)
            }
            is PacketPayload.MediaCommand -> {
                BifrostNotificationListenerService.executeMediaCommand(
                    command = payload.command,
                    volumePercent = payload.volumePercent,
                )
            }
            is PacketPayload.CallState -> {
                BifrostNotificationListenerService.handleRemoteCallAction(
                    callId = payload.callId,
                    state = payload.state,
                )
            }
            is PacketPayload.RingDevice -> {
                if (payload.enable) {
                    ringAlertManager.startRinging(payload.reason)
                    BifrostRepository.updateRingActive(true)
                    BifrostRepository.addLog("Ringing device (${payload.reason})")
                } else {
                    stopRingAlert()
                }
            }
            is PacketPayload.OpenUrl -> {
                handleOpenUrl(payload.url)
            }
            is PacketPayload.StateSyncRequest -> {
                sendPresenceUpdate()
                val currentClip = clipboardTracker?.buildCurrentClipboardUpdate()
                if (currentClip != null &&
                    !BifrostRepository.syncPaused.value &&
                    currentClip.second.sha256 != payload.lastClipboardSha256
                ) {
                    val env = PacketEnvelope.newUnicast(
                        originId = BifrostRepository.settings.value.deviceId,
                        targetId = envelope.originId,
                        lamportTs = currentClip.first,
                        payload = currentClip.second,
                    )
                    wsClient.sendControlEnvelope(env, bufferOnDisconnect = false)
                }
            }
            is PacketPayload.WifiDirectOffer -> {
                lifecycleScope.launch(Dispatchers.IO) {
                    if (payload.active && payload.ssid.isNotBlank() && payload.passphrase.isNotBlank()) {
                        val creds = WifiDirectCredentials(
                            ssid = payload.ssid,
                            passphrase = payload.passphrase,
                            host = payload.host.ifBlank { "192.168.137.1" },
                            port = if (payload.port in 1..65535) payload.port else BifrostConstants.DEFAULT_PORT,
                        )
                        BifrostRepository.saveWifiDirectCredentials(applicationContext, creds)
                        BifrostRepository.addLog("Received Wi-Fi Direct info from ${envelope.originId}: ${creds.ssid}")
                    } else if (!payload.active) {
                        BifrostRepository.addLog("Peer ${envelope.originId} stopped Wi-Fi Direct")
                    }
                }
            }
            is PacketPayload.Pong,
            is PacketPayload.Ping,
            is PacketPayload.NotificationPost,
            is PacketPayload.MediaState,
            -> {
                // Handled elsewhere or Android->Desktop only
            }
        }
    }

    private fun handleScreenControl(payload: PacketPayload.ScreenControl) {
        when (payload.action) {
            "start" -> {
                if (BifrostRepository.clipboardModeStatus.value.rootAvailable &&
                    BifrostRepository.settings.value.clipboardModePref == ClipboardModePreference.PRIVILEGED_ROOT
                ) {
                    screenMirrorStreamer.startWithRootScreencap(
                        sessionId = payload.sessionId,
                        maxWidth = payload.maxWidth,
                        fps = payload.fps,
                        quality = payload.quality,
                    )
                    sendScreenStatus(payload.sessionId, active = true, error = null)
                } else {
                    val intent = ScreenCapturePermissionActivity.createIntent(
                        context = applicationContext,
                        sessionId = payload.sessionId,
                        maxWidth = payload.maxWidth,
                        fps = payload.fps,
                        quality = payload.quality,
                    )
                    runCatching { startActivity(intent) }.onFailure {
                        sendScreenStatus(payload.sessionId, active = false, error = it.message)
                    }
                }
            }
            "configure" -> {
                screenMirrorStreamer.updateConfig(payload.maxWidth, payload.fps, payload.quality)
            }
            "stop" -> {
                screenMirrorStreamer.stop(notify = true)
            }
        }
    }

    private fun handleCameraControl(payload: PacketPayload.CameraControl) {
        when (payload.action) {
            "start_preview" -> {
                if (!remoteCameraController.hasCameraPermission()) {
                    sendCameraStatus(payload.sessionId, payload.facing, false, "CAMERA permission not granted")
                    return
                }
                cameraFgsActive = true
                refreshForegroundServiceTypes()
                remoteCameraController.startPreview(payload.sessionId, payload.facing, payload.quality)
            }
            "switch_camera" -> {
                remoteCameraController.switchCamera(payload.sessionId, payload.facing)
            }
            "capture_photo" -> {
                remoteCameraController.capturePhoto(payload.sessionId)
            }
            "stop_preview" -> {
                remoteCameraController.stopPreview(notify = true)
            }
        }
    }

    private fun handleOpenUrl(rawUrl: String) {
        val trimmed = rawUrl.trim()
        val uri = runCatching { Uri.parse(trimmed) }.getOrNull()
        val scheme = uri?.scheme?.lowercase()
        if (uri == null || (scheme != "http" && scheme != "https")) {
            Log.w(TAG, "Rejected unsafe OpenUrl scheme: $trimmed")
            return
        }
        BifrostRepository.recordOpenedUrl(trimmed)
        BifrostRepository.addLog("Opening URL: $trimmed")
        val viewIntent = Intent(Intent.ACTION_VIEW, uri).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { startActivity(viewIntent) }.onFailure {
            Log.w(TAG, "Unable to launch browser for $trimmed: ${it.message}")
        }
    }

    private fun handleIncomingChunk(chunk: FileChunkFrame) {
        incomingTransferExecutor.execute {
            try {
                val progress = transferManager.handleChunk(chunk)
                BifrostRepository.upsertTransfer(progress)
                showTransferProgressNotification(
                    transferId = progress.transferId,
                    fileName = progress.fileName,
                    direction = "receiving",
                    transferredBytes = progress.transferredBytes,
                    totalBytes = progress.totalBytes,
                    force = progress.transferredBytes >= progress.totalBytes,
                )
            } catch (t: Throwable) {
                Log.e(TAG, "Chunk error for ${chunk.transferId}: ${t.message}")
                cancelTransferProgressNotification(chunk.transferId.toString())
                val originId = transferManager.originForTransfer(chunk.transferId.toString())
                if (originId != null) {
                    sendFileAck(originId, chunk.transferId.toString(), false, false, t.message)
                }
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
        val (fileName, mimeType) = resolveFileMeta(uri)
        launchSendStream(
            fileName = fileName,
            mimeType = mimeType,
            targetDeviceId = targetDeviceId,
            openStream = { contentResolver.openInputStream(uri) },
        )
    }

    fun launchSendLocalFile(file: File, fileName: String, targetDeviceId: String?) {
        val mimeType = if (fileName.endsWith(".jpg", ignoreCase = true) ||
            fileName.endsWith(".jpeg", ignoreCase = true)
        ) {
            "image/jpeg"
        } else if (fileName.endsWith(".png", ignoreCase = true)) {
            "image/png"
        } else {
            "application/octet-stream"
        }
        launchSendStream(
            fileName = fileName,
            mimeType = mimeType,
            targetDeviceId = targetDeviceId,
            openStream = { if (file.isFile) FileInputStream(file) else null },
        )
    }

    private fun launchSendStream(
        fileName: String,
        mimeType: String,
        targetDeviceId: String?,
        openStream: () -> InputStream?,
    ) {
        lifecycleScope.launch(Dispatchers.IO) {
            if (!wsClient.isConnected()) {
                BifrostRepository.addLog("Cannot send file: not connected")
                return@launch
            }
            val transferUuid = UUID.randomUUID()
            val transferId = transferUuid.toString()

            try {
                val fullDigest = MessageDigest.getInstance("SHA-256")
                val buf = ByteArray(BifrostConstants.DEFAULT_CHUNK_SIZE)
                var totalBytes = 0L
                openStream()?.let { BufferedInputStream(it, BifrostConstants.DEFAULT_CHUNK_SIZE) }?.use { stream ->
                    while (true) {
                        val read = stream.read(buf)
                        if (read <= 0) break
                        fullDigest.update(buf, 0, read)
                        totalBytes += read.toLong()
                    }
                } ?: throw IllegalStateException("Unable to open stream for $fileName")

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

                if (!wsClient.sendControlEnvelope(offerEnv, bufferOnDisconnect = false)) {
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
                showTransferProgressNotification(
                    transferId = transferId,
                    fileName = fileName,
                    direction = "sending",
                    transferredBytes = 0L,
                    totalBytes = totalBytes,
                    force = true,
                )
                BifrostRepository.addLog("Sending $fileName ($totalBytes B)...")

                var chunkIndex = 0L
                var sentBytes = 0L
                if (totalBytes > 0L) {
                    openStream()?.let { BufferedInputStream(it, BifrostConstants.DEFAULT_CHUNK_SIZE) }?.use { stream ->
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
                            showTransferProgressNotification(
                                transferId = transferId,
                                fileName = fileName,
                                direction = "sending",
                                transferredBytes = sentBytes,
                                totalBytes = totalBytes,
                                force = sentBytes >= totalBytes,
                            )
                        }
                    } ?: throw IllegalStateException("Unable to re-open stream for $fileName")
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
                wsClient.sendControlEnvelope(completeEnv, bufferOnDisconnect = false)

                cancelTransferProgressNotification(transferId)
                showOutgoingTransferCompleteNotification(transferId, fileName, totalBytes)
                BifrostRepository.recordSentFileSha256(fileShaHex)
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
                cancelTransferProgressNotification(transferId)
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

    private fun readFully(stream: InputStream, buf: ByteArray): Int {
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
            description = "Notifications when files finish transferring"
        }
        val transferProgressChannel = NotificationChannel(
            CHANNEL_TRANSFER_PROGRESS,
            "Bifrost Transfer Progress",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Live progress bar and speed during active file transfers"
            setSound(null, null)
            enableVibration(false)
            setShowBadge(false)
        }
        notificationManager.createNotificationChannel(serviceChannel)
        notificationManager.createNotificationChannel(transferChannel)
        notificationManager.createNotificationChannel(transferProgressChannel)
    }

    private fun refreshForegroundServiceTypes() {
        runCatching {
            startForegroundWithTypes(buildServiceNotification())
        }.onFailure {
            Log.w(TAG, "Failed to update foreground service types: ${it.message}")
        }
    }

    private fun startForegroundWithTypes(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            var typeFlags = ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
            if (mediaProjectionFgsActive) {
                typeFlags = typeFlags or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
            }
            if (cameraFgsActive &&
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
                ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
            ) {
                typeFlags = typeFlags or ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
            }
            startForeground(NOTIF_ID_SERVICE, notification, typeFlags)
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
                val base = "Connected (${wsClient.currentTransportKind.wireName}) • $peerCount peer(s)"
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

    private fun transferNotifSlot(transferId: String): Int =
        (transferId.hashCode() and 0x7FFF_FFFF) % 1000

    private fun showTransferProgressNotification(
        transferId: String,
        fileName: String,
        direction: String,
        transferredBytes: Long,
        totalBytes: Long,
        force: Boolean = false,
    ) {
        val now = System.currentTimeMillis()
        val tracker = transferNotifTrackers.computeIfAbsent(transferId) {
            TransferNotifTracker(startedAtMs = now)
        }

        val speedBytesPerSec = synchronized(tracker) {
            if (!force && now - tracker.lastNotifMs < TRANSFER_NOTIF_THROTTLE_MS) {
                return
            }
            val sampleDtMs = now - tracker.lastSampleMs
            if (sampleDtMs >= 200L) {
                val deltaBytes = (transferredBytes - tracker.lastSampleBytes).coerceAtLeast(0L)
                val instantBps = (deltaBytes.toDouble() * 1000.0) / sampleDtMs.toDouble()
                tracker.smoothedBytesPerSec = if (tracker.smoothedBytesPerSec <= 1.0) {
                    instantBps
                } else {
                    tracker.smoothedBytesPerSec * 0.45 + instantBps * 0.55
                }
                tracker.lastSampleMs = now
                tracker.lastSampleBytes = transferredBytes
            } else if (tracker.smoothedBytesPerSec <= 1.0 && transferredBytes > 0L) {
                val elapsedMs = (now - tracker.startedAtMs).coerceAtLeast(50L)
                tracker.smoothedBytesPerSec =
                    (transferredBytes.toDouble() * 1000.0) / elapsedMs.toDouble()
            }
            tracker.lastNotifMs = now
            tracker.smoothedBytesPerSec
        }

        val pct = if (totalBytes > 0L) {
            ((transferredBytes * 100L) / totalBytes).toInt().coerceIn(0, 100)
        } else {
            0
        }
        val verb = if (direction == "sending") "Sending" else "Receiving"
        val speedPart = formatSpeedBytesPerSec(speedBytesPerSec)
        val detail = buildString {
            append("$pct%")
            if (totalBytes > 0L) {
                append(" • ${formatBytesHuman(transferredBytes)} / ${formatBytesHuman(totalBytes)}")
            }
            if (speedPart != null) {
                append(" • $speedPart")
            }
        }

        val openAppIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val slot = transferNotifSlot(transferId)
        val openPending = PendingIntent.getActivity(
            this,
            NOTIF_ID_TRANSFER_PROGRESS_BASE + slot,
            openAppIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notif = NotificationCompat.Builder(this, CHANNEL_TRANSFER_PROGRESS)
            .setSmallIcon(R.drawable.ic_bifrost_notification)
            .setContentTitle("$verb $fileName")
            .setContentText(detail)
            .setProgress(100, pct, totalBytes <= 0L)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setContentIntent(openPending)
            .build()

        runCatching {
            notificationManager.notify(NOTIF_ID_TRANSFER_PROGRESS_BASE + slot, notif)
        }
    }

    private fun cancelTransferProgressNotification(transferId: String) {
        transferNotifTrackers.remove(transferId)
        val slot = transferNotifSlot(transferId)
        runCatching {
            notificationManager.cancel(NOTIF_ID_TRANSFER_PROGRESS_BASE + slot)
        }
    }

    private fun cancelAllTransferProgressNotifications() {
        val ids = transferNotifTrackers.keys.toList()
        for (id in ids) {
            cancelTransferProgressNotification(id)
        }
    }

    private fun showTransferCompleteNotification(completed: CompletedIncomingFile) {
        val slot = transferNotifSlot(completed.transferId)
        val notifId = NOTIF_ID_TRANSFER_BASE + slot

        val openIntent = if (completed.contentUri != null) {
            Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(completed.contentUri, completed.mimeType)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
        } else {
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            }
        }

        val pendingIntent = PendingIntent.getActivity(
            this,
            notifId,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val subtitle = if (completed.contentUri != null) {
            "Tap to open • ${formatBytesHuman(completed.totalBytes)} • ${completed.displayLocation}"
        } else {
            "Saved to ${completed.displayLocation}"
        }

        val notif = NotificationCompat.Builder(this, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_bifrost_notification)
            .setContentTitle("Received ${completed.fileName}")
            .setContentText(subtitle)
            .setContentIntent(pendingIntent)
            .setAutoCancel(true)
            .build()
        runCatching {
            notificationManager.notify(notifId, notif)
        }
    }

    private fun showOutgoingTransferCompleteNotification(
        transferId: String,
        fileName: String,
        totalBytes: Long,
    ) {
        val slot = transferNotifSlot(transferId)
        val notifId = NOTIF_ID_TRANSFER_BASE + slot
        val openAppIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pendingIntent = PendingIntent.getActivity(
            this,
            notifId,
            openAppIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_bifrost_notification)
            .setContentTitle("Sent $fileName")
            .setContentText("Transferred ${formatBytesHuman(totalBytes)}")
            .setContentIntent(pendingIntent)
            .setAutoCancel(true)
            .build()
        runCatching {
            notificationManager.notify(notifId, notif)
        }
    }

    private fun formatBytesHuman(bytes: Long): String {
        if (bytes < 1024L) return "$bytes B"
        val kb = bytes / 1024.0
        if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
        val mb = kb / 1024.0
        if (mb < 1024.0) return String.format(Locale.US, "%.1f MB", mb)
        return String.format(Locale.US, "%.2f GB", mb / 1024.0)
    }

    private fun formatSpeedBytesPerSec(bytesPerSec: Double): String? {
        if (bytesPerSec <= 1024.0) return null
        val mbps = bytesPerSec / (1024.0 * 1024.0)
        return if (mbps >= 1.0) {
            String.format(Locale.US, "%.1f MB/s", mbps)
        } else {
            String.format(Locale.US, "%.0f KB/s", bytesPerSec / 1024.0)
        }
    }
}
