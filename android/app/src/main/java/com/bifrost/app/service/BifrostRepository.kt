package com.bifrost.app.service

import android.content.Context
import android.os.Build
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import com.bifrost.app.BuildConfig
import com.bifrost.app.clipboard.ClipboardController
import com.bifrost.app.clipboard.RootClipboardBridge
import com.bifrost.app.clipboard.xposed.LsposedStatus
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.nfc.NfcTapManager
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.protocol.TransportKind
import com.bifrost.app.protocol.WifiDirectCredentials
import com.bifrost.app.shizuku.ShizukuHelper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private val Context.bifrostDataStore: DataStore<Preferences> by preferencesDataStore(name = "bifrost_settings")

enum class ClipboardModePreference(val id: String, val label: String) {
    AUTO("auto", "Auto (LSPosed -> Shizuku -> Root -> Fallback)"),
    SHIZUKU("shizuku", "Shizuku (Non-Root ADB Shell)"),
    PRIVILEGED_ROOT("privileged_root", "Privileged Root (su + app_process)"),
    STANDARD_FALLBACK("standard_fallback", "Standard Non-Root Fallback");

    companion object {
        fun fromId(id: String?): ClipboardModePreference =
            entries.firstOrNull { it.id == id } ?: AUTO
    }
}

sealed interface ConnectionState {
    data object Disconnected : ConnectionState
    data class Connecting(val endpoint: String) : ConnectionState
    data class Connected(val endpoint: String, val serverDeviceId: String) : ConnectionState
    data class WaitingForNetwork(val reason: String = "No active network") : ConnectionState
}

data class PeerInfo(
    val deviceId: String,
    val deviceName: String,
    val platform: String,
    val appVersion: String,
    val batteryPercent: Int? = null,
    val isCharging: Boolean? = null,
    val screenOn: Boolean = true,
    val clipboardMode: String = "",
    val syncPaused: Boolean = false,
    val transportKind: TransportKind? = null,
    val rttMs: Int? = null,
)

data class TransferProgressState(
    val transferId: String,
    val fileName: String,
    val direction: String, // "sending" | "receiving"
    val transferredBytes: Long,
    val totalBytes: Long,
    val completed: Boolean = false,
    val error: String? = null,
) {
    val progressFraction: Float
        get() = if (totalBytes <= 0L) {
            if (completed) 1f else 0f
        } else {
            (transferredBytes.toFloat() / totalBytes.toFloat()).coerceIn(0f, 1f)
        }
}

data class ReceivedFileRecord(
    val fileName: String,
    val path: String,
    val sizeBytes: Long,
    val sha256: String,
)

data class ClipboardModeStatus(
    val activeMode: String = ClipboardController.MODE_STANDARD_FALLBACK,
    val rootAvailable: Boolean = false,
    val lsposedActive: Boolean = false,
    val shizukuInstalled: Boolean = false,
    val shizukuRunning: Boolean = false,
    val shizukuGranted: Boolean = false,
)

data class ActivityLogEntry(
    val timestamp: String,
    val message: String,
)

data class BifrostSettings(
    val deviceId: String = "",
    val deviceName: String = Build.MODEL ?: "Android Device",
    val endpoints: List<String> = listOf("ws://192.168.1.10:${BifrostConstants.DEFAULT_PORT}${BifrostConstants.WS_PATH}"),
    val pairingKey: String = "",
    val clipboardModePref: ClipboardModePreference = ClipboardModePreference.AUTO,
    val screenshotAutoSync: Boolean = true,
    val serviceEnabled: Boolean = false,
    val wifiDirect: WifiDirectCredentials? = null,
)

object BifrostRepository {
    private val KEY_DEVICE_ID = stringPreferencesKey("device_id")
    private val KEY_DEVICE_NAME = stringPreferencesKey("device_name")
    private val KEY_ENDPOINTS = stringPreferencesKey("endpoints_json")
    private val KEY_PAIRING_KEY = stringPreferencesKey("pairing_key")
    private val KEY_CLIPBOARD_MODE = stringPreferencesKey("clipboard_mode_pref")
    private val KEY_SCREENSHOT_AUTO_SYNC = booleanPreferencesKey("screenshot_auto_sync")
    private val KEY_SERVICE_ENABLED = booleanPreferencesKey("service_enabled")
    private val KEY_WFD_SSID = stringPreferencesKey("wfd_ssid")
    private val KEY_WFD_PASS = stringPreferencesKey("wfd_passphrase")
    private val KEY_WFD_HOST = stringPreferencesKey("wfd_host")
    private val KEY_WFD_PORT = intPreferencesKey("wfd_port")

    private val repoScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    private var initialized = false

    @Volatile
    private var appContextRef: Context? = null

    private val _settings = MutableStateFlow(BifrostSettings())
    val settings: StateFlow<BifrostSettings> = _settings.asStateFlow()

    private val _serviceRunning = MutableStateFlow(false)
    val serviceRunning: StateFlow<Boolean> = _serviceRunning.asStateFlow()

    private val _connectionState = MutableStateFlow<ConnectionState>(ConnectionState.Disconnected)
    val connectionState: StateFlow<ConnectionState> = _connectionState.asStateFlow()

    private val _peers = MutableStateFlow<List<PeerInfo>>(emptyList())
    val peers: StateFlow<List<PeerInfo>> = _peers.asStateFlow()

    private val _activeTransfers = MutableStateFlow<Map<String, TransferProgressState>>(emptyMap())
    val activeTransfers: StateFlow<Map<String, TransferProgressState>> = _activeTransfers.asStateFlow()

    private val _syncPaused = MutableStateFlow(false)
    val syncPaused: StateFlow<Boolean> = _syncPaused.asStateFlow()

    private val _clipboardModeStatus = MutableStateFlow(ClipboardModeStatus())
    val clipboardModeStatus: StateFlow<ClipboardModeStatus> = _clipboardModeStatus.asStateFlow()

    private val _activityLog = MutableStateFlow<List<ActivityLogEntry>>(emptyList())
    val activityLog: StateFlow<List<ActivityLogEntry>> = _activityLog.asStateFlow()

    private val _ringActive = MutableStateFlow(false)
    val ringActive: StateFlow<Boolean> = _ringActive.asStateFlow()

    private val _lastOpenedUrl = MutableStateFlow<String?>(null)
    val lastOpenedUrl: StateFlow<String?> = _lastOpenedUrl.asStateFlow()

    private val _wifiDirectState = MutableStateFlow<WifiDirectLinkState>(WifiDirectLinkState.Off)
    val wifiDirectState: StateFlow<WifiDirectLinkState> = _wifiDirectState.asStateFlow()

    // E2E / Telemetry state fields (also persisted to files/e2e_state.json in BuildConfig.DEBUG)
    @Volatile
    var reconnectCount: Int = 0
        private set

    @Volatile
    var lastReceivedClipboardSha256: String? = null
        private set

    @Volatile
    var lastReceivedClipboardMime: String? = null
        private set

    @Volatile
    var lastReceivedClipboardText: String? = null
        private set

    @Volatile
    var lastSentFileSha256: String? = null
        private set

    private val receivedFilesLock = Any()
    private val receivedFilesList = ArrayList<ReceivedFileRecord>()

    private val peerMap = LinkedHashMap<String, PeerInfo>()
    private val peerLock = Any()
    private val e2eWriteLock = Any()

    fun init(context: Context) {
        val appContext = context.applicationContext
        appContextRef = appContext
        if (initialized) return
        synchronized(this) {
            if (initialized) return
            initialized = true
        }
        repoScope.launch {
            ShizukuHelper.init(appContext)
            loadSettings(appContext)
            refreshPrivilegeProbe()
        }
    }

    suspend fun loadSettings(context: Context): BifrostSettings {
        val appContext = context.applicationContext
        appContextRef = appContext
        val prefs = appContext.bifrostDataStore.data.first()

        var deviceId = prefs[KEY_DEVICE_ID].orEmpty()
        if (deviceId.isBlank()) {
            deviceId = "dev-android-${BifrostCrypto.toHexLower(BifrostCrypto.randomBytes(4))}"
            appContext.bifrostDataStore.edit { it[KEY_DEVICE_ID] = deviceId }
        }

        val deviceName = prefs[KEY_DEVICE_NAME]?.takeIf { it.isNotBlank() }
            ?: (Build.MODEL ?: "Android Device")
        val endpoints = parseEndpointsJson(prefs[KEY_ENDPOINTS])
        val pairingKey = prefs[KEY_PAIRING_KEY].orEmpty()
        val modePref = ClipboardModePreference.fromId(prefs[KEY_CLIPBOARD_MODE])
        val screenshotAutoSync = prefs[KEY_SCREENSHOT_AUTO_SYNC] ?: true
        val enabled = prefs[KEY_SERVICE_ENABLED] ?: false
        val wfdSsid = prefs[KEY_WFD_SSID].orEmpty()
        val wfdPass = prefs[KEY_WFD_PASS].orEmpty()
        val wfdHost = prefs[KEY_WFD_HOST].orEmpty()
        val wfdPort = prefs[KEY_WFD_PORT] ?: BifrostConstants.DEFAULT_PORT
        val wifiDirect = if (wfdSsid.isNotBlank() && wfdPass.isNotBlank()) {
            WifiDirectCredentials(
                ssid = wfdSsid,
                passphrase = wfdPass,
                host = wfdHost.ifBlank { "192.168.137.1" },
                port = wfdPort,
            )
        } else {
            null
        }

        val loaded = BifrostSettings(
            deviceId = deviceId,
            deviceName = deviceName,
            endpoints = endpoints,
            pairingKey = pairingKey,
            clipboardModePref = modePref,
            screenshotAutoSync = screenshotAutoSync,
            serviceEnabled = enabled,
            wifiDirect = wifiDirect,
        )
        _settings.value = loaded
        return loaded
    }

    suspend fun savePairingSettings(
        context: Context,
        deviceName: String,
        endpoints: List<String>,
        pairingKey: String,
        explicitDeviceId: String? = null,
        wifiDirect: WifiDirectCredentials? = null,
    ) {
        val appContext = context.applicationContext
        appContextRef = appContext
        val cleanEndpoints = endpoints.map { it.trim() }.filter { it.isNotBlank() }.distinct()
        val cleanName = deviceName.trim().ifBlank { Build.MODEL ?: "Android Device" }
        val cleanKey = pairingKey.trim()
        val cleanId = explicitDeviceId?.trim()?.takeIf { it.isNotBlank() }

        appContext.bifrostDataStore.edit { prefs ->
            if (cleanId != null) {
                prefs[KEY_DEVICE_ID] = cleanId
            }
            prefs[KEY_DEVICE_NAME] = cleanName
            prefs[KEY_ENDPOINTS] = serializeEndpointsJson(cleanEndpoints)
            prefs[KEY_PAIRING_KEY] = cleanKey
            if (wifiDirect != null && wifiDirect.ssid.isNotBlank() && wifiDirect.passphrase.isNotBlank()) {
                prefs[KEY_WFD_SSID] = wifiDirect.ssid.trim()
                prefs[KEY_WFD_PASS] = wifiDirect.passphrase.trim()
                prefs[KEY_WFD_HOST] = wifiDirect.host.trim().ifBlank { "192.168.137.1" }
                prefs[KEY_WFD_PORT] = wifiDirect.port
            }
        }

        val nextWfd = if (wifiDirect != null && wifiDirect.ssid.isNotBlank() && wifiDirect.passphrase.isNotBlank()) {
            wifiDirect.copy(
                ssid = wifiDirect.ssid.trim(),
                passphrase = wifiDirect.passphrase.trim(),
                host = wifiDirect.host.trim().ifBlank { "192.168.137.1" },
            )
        } else {
            _settings.value.wifiDirect
        }

        _settings.value = _settings.value.copy(
            deviceId = cleanId ?: _settings.value.deviceId,
            deviceName = cleanName,
            endpoints = cleanEndpoints,
            pairingKey = cleanKey,
            wifiDirect = nextWfd,
        )
        addLog("Saved pairing settings (${cleanEndpoints.size} endpoint(s))")
    }

    suspend fun saveWifiDirectCredentials(
        context: Context,
        creds: WifiDirectCredentials?,
    ) {
        val appContext = context.applicationContext
        appContextRef = appContext
        appContext.bifrostDataStore.edit { prefs ->
            if (creds != null && creds.ssid.isNotBlank() && creds.passphrase.isNotBlank()) {
                prefs[KEY_WFD_SSID] = creds.ssid.trim()
                prefs[KEY_WFD_PASS] = creds.passphrase.trim()
                prefs[KEY_WFD_HOST] = creds.host.trim().ifBlank { "192.168.137.1" }
                prefs[KEY_WFD_PORT] = creds.port
            } else {
                prefs.remove(KEY_WFD_SSID)
                prefs.remove(KEY_WFD_PASS)
                prefs.remove(KEY_WFD_HOST)
                prefs.remove(KEY_WFD_PORT)
            }
        }
        val cleaned = creds?.takeIf { it.ssid.isNotBlank() && it.passphrase.isNotBlank() }?.copy(
            ssid = creds.ssid.trim(),
            passphrase = creds.passphrase.trim(),
            host = creds.host.trim().ifBlank { "192.168.137.1" },
        )
        _settings.value = _settings.value.copy(wifiDirect = cleaned)
        flushDebugE2eStateIfDebug()
    }

    fun updateWifiDirectState(state: WifiDirectLinkState) {
        _wifiDirectState.value = state
        flushDebugE2eStateIfDebug()
    }

    suspend fun saveClipboardModePreference(context: Context, pref: ClipboardModePreference) {
        val appContext = context.applicationContext
        appContext.bifrostDataStore.edit { it[KEY_CLIPBOARD_MODE] = pref.id }
        _settings.value = _settings.value.copy(clipboardModePref = pref)
        addLog("Clipboard mode preference set to ${pref.label}")
    }

    suspend fun saveScreenshotAutoSync(context: Context, enabled: Boolean) {
        val appContext = context.applicationContext
        appContext.bifrostDataStore.edit { it[KEY_SCREENSHOT_AUTO_SYNC] = enabled }
        _settings.value = _settings.value.copy(screenshotAutoSync = enabled)
        addLog("Screenshot auto-sync ${if (enabled) "enabled" else "disabled"}")
    }

    suspend fun setServiceEnabledPersisted(context: Context, enabled: Boolean) {
        context.applicationContext.bifrostDataStore.edit { it[KEY_SERVICE_ENABLED] = enabled }
        _settings.value = _settings.value.copy(serviceEnabled = enabled)
    }

    fun refreshPrivilegeProbe() {
        repoScope.launch {
            val lsposed = LsposedStatus.isLsposedActive()
            val shizuku = ShizukuHelper.refreshStatus()
            val root = RootClipboardBridge.probeRootAccess()
            val cur = _clipboardModeStatus.value
            _clipboardModeStatus.value = cur.copy(
                rootAvailable = root,
                lsposedActive = lsposed,
                shizukuInstalled = shizuku.installed,
                shizukuRunning = shizuku.binderAlive,
                shizukuGranted = shizuku.permissionGranted,
            )
            flushDebugE2eStateIfDebug()
        }
    }

    fun updateServiceRunning(running: Boolean) {
        _serviceRunning.value = running
        if (!running) {
            _connectionState.value = ConnectionState.Disconnected
            clearPeers()
        }
        flushDebugE2eStateIfDebug()
    }

    fun updateConnectionState(state: ConnectionState, reconnects: Int? = null) {
        if (reconnects != null) {
            reconnectCount = reconnects
        }
        _connectionState.value = state
        if (state is ConnectionState.Disconnected || state is ConnectionState.WaitingForNetwork) {
            clearPeers()
        }
        flushDebugE2eStateIfDebug()
    }

    fun updateReconnectCount(count: Int) {
        reconnectCount = count
        flushDebugE2eStateIfDebug()
    }

    fun updateSyncPaused(paused: Boolean) {
        _syncPaused.value = paused
    }

    fun updateClipboardModeStatus(status: ClipboardModeStatus) {
        _clipboardModeStatus.value = status
    }

    fun updateRingActive(active: Boolean) {
        _ringActive.value = active
        flushDebugE2eStateIfDebug()
    }

    fun recordOpenedUrl(url: String) {
        _lastOpenedUrl.value = url
        flushDebugE2eStateIfDebug()
    }

    fun recordReceivedClipboard(sha256: String, mime: String, text: String?) {
        lastReceivedClipboardSha256 = sha256
        lastReceivedClipboardMime = mime
        lastReceivedClipboardText = text
        flushDebugE2eStateIfDebug()
    }

    fun recordSentFileSha256(sha256: String) {
        lastSentFileSha256 = sha256
        flushDebugE2eStateIfDebug()
    }

    fun recordReceivedFile(record: ReceivedFileRecord) {
        synchronized(receivedFilesLock) {
            receivedFilesList.add(record)
            while (receivedFilesList.size > 32) {
                receivedFilesList.removeAt(0)
            }
        }
        flushDebugE2eStateIfDebug()
    }

    fun upsertPeer(peer: PeerInfo) {
        synchronized(peerLock) {
            peerMap[peer.deviceId] = peer
            _peers.value = peerMap.values.toList()
        }
        flushDebugE2eStateIfDebug()
    }

    fun updatePeerRtt(deviceId: String, rttMs: Int, transportKind: TransportKind?) {
        synchronized(peerLock) {
            val existing = peerMap[deviceId]
            if (existing != null) {
                peerMap[deviceId] = existing.copy(
                    rttMs = rttMs,
                    transportKind = transportKind ?: existing.transportKind,
                )
                _peers.value = peerMap.values.toList()
            }
        }
        flushDebugE2eStateIfDebug()
    }

    fun removePeer(deviceId: String) {
        synchronized(peerLock) {
            if (peerMap.remove(deviceId) != null) {
                _peers.value = peerMap.values.toList()
            }
        }
        flushDebugE2eStateIfDebug()
    }

    fun clearPeers() {
        synchronized(peerLock) {
            peerMap.clear()
            _peers.value = emptyList()
        }
    }

    fun upsertTransfer(state: TransferProgressState) {
        val updated = LinkedHashMap(_activeTransfers.value)
        updated[state.transferId] = state
        while (updated.size > 6) {
            val oldest = updated.keys.firstOrNull() ?: break
            updated.remove(oldest)
        }
        _activeTransfers.value = updated
    }

    fun addLog(message: String) {
        val fmt = SimpleDateFormat("HH:mm:ss", Locale.US)
        val entry = ActivityLogEntry(timestamp = fmt.format(Date()), message = message)
        val next = (_activityLog.value + entry).takeLast(50)
        _activityLog.value = next
    }

    fun dumpE2eStateToFile(context: Context): File {
        appContextRef = context.applicationContext
        val outFile = File(context.applicationContext.filesDir, "e2e_state.json")
        val json = buildE2eStateJson()
        synchronized(e2eWriteLock) {
            val tmp = File(context.applicationContext.filesDir, "e2e_state.json.tmp")
            tmp.writeText(json.toString(2), Charsets.UTF_8)
            if (!tmp.renameTo(outFile)) {
                outFile.writeText(json.toString(2), Charsets.UTF_8)
                tmp.delete()
            }
        }
        return outFile
    }

    fun flushDebugE2eStateIfDebug() {
        if (!BuildConfig.DEBUG) return
        val ctx = appContextRef ?: return
        runCatching { dumpE2eStateToFile(ctx) }
    }

    private fun buildE2eStateJson(): JSONObject {
        val st = _connectionState.value
        val connStateStr = when (st) {
            is ConnectionState.Connected -> "connected"
            is ConnectionState.Connecting -> "connecting"
            is ConnectionState.WaitingForNetwork -> "waiting_for_network"
            ConnectionState.Disconnected -> "disconnected"
        }

        val peersArr = JSONArray()
        val peersSnapshot = synchronized(peerLock) { peerMap.values.toList() }
        for (p in peersSnapshot) {
            peersArr.put(
                JSONObject()
                    .put("device_id", p.deviceId)
                    .put("device_name", p.deviceName)
                    .put("platform", p.platform)
                    .put("transport_kind", p.transportKind?.wireName ?: JSONObject.NULL)
                    .put("rtt_ms", p.rttMs ?: JSONObject.NULL)
            )
        }

        val filesArr = JSONArray()
        val filesSnapshot = synchronized(receivedFilesLock) { receivedFilesList.toList() }
        for (f in filesSnapshot) {
            filesArr.put(
                JSONObject()
                    .put("file_name", f.fileName)
                    .put("path", f.path)
                    .put("size_bytes", f.sizeBytes)
                    .put("sha256", f.sha256)
            )
        }

        val wfdSaved = _settings.value.wifiDirect
        val wfdSavedJson = if (wfdSaved != null) {
            JSONObject()
                .put("ssid", wfdSaved.ssid)
                .put("host", wfdSaved.host)
                .put("port", wfdSaved.port)
        } else {
            JSONObject.NULL
        }
        val wfdStateStr = when (val st = _wifiDirectState.value) {
            WifiDirectLinkState.Off -> "off"
            is WifiDirectLinkState.Connecting -> "connecting:${st.ssid}"
            is WifiDirectLinkState.Connected -> "connected:${st.endpointUrl}"
            is WifiDirectLinkState.HostingGroup -> "hosting:${st.ssid}"
            is WifiDirectLinkState.Error -> "error:${st.message}"
        }

        return JSONObject()
            .put("device_id", _settings.value.deviceId)
            .put("connection_state", connStateStr)
            .put("reconnect_count", reconnectCount)
            .put("connected_peers", peersArr)
            .put("last_received_clipboard_sha256", lastReceivedClipboardSha256 ?: JSONObject.NULL)
            .put("last_received_clipboard_mime", lastReceivedClipboardMime ?: JSONObject.NULL)
            .put("last_received_clipboard_text", lastReceivedClipboardText ?: JSONObject.NULL)
            .put("last_sent_file_sha256", lastSentFileSha256 ?: JSONObject.NULL)
            .put("received_files", filesArr)
            .put("ring_active", _ringActive.value)
            .put("last_opened_url", _lastOpenedUrl.value ?: JSONObject.NULL)
            .put("wifi_direct_saved", wfdSavedJson)
            .put("wifi_direct_state", wfdStateStr)
            .put("shizuku_installed", _clipboardModeStatus.value.shizukuInstalled)
            .put("shizuku_running", _clipboardModeStatus.value.shizukuRunning)
            .put("shizuku_granted", _clipboardModeStatus.value.shizukuGranted)
            .put("clipboard_mode", _clipboardModeStatus.value.activeMode)
            .put("nfc_staged", NfcTapManager.stagedItem.value?.label ?: JSONObject.NULL)
            .put("nfc_last_feedback", NfcTapManager.lastTapFeedback.value ?: JSONObject.NULL)
    }

    private fun parseEndpointsJson(raw: String?): List<String> {
        if (raw.isNullOrBlank()) {
            return listOf("ws://192.168.1.10:${BifrostConstants.DEFAULT_PORT}${BifrostConstants.WS_PATH}")
        }
        return try {
            val arr = JSONArray(raw)
            buildList {
                for (i in 0 until arr.length()) {
                    val v = arr.optString(i).trim()
                    if (v.isNotBlank()) add(v)
                }
            }
        } catch (_: Throwable) {
            emptyList()
        }
    }

    private fun serializeEndpointsJson(endpoints: List<String>): String {
        val arr = JSONArray()
        endpoints.forEach { arr.put(it) }
        return arr.toString()
    }
}
