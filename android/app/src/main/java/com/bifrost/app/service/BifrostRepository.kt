package com.bifrost.app.service

import android.content.Context
import android.os.Build
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import com.bifrost.app.clipboard.ClipboardController
import com.bifrost.app.clipboard.RootClipboardBridge
import com.bifrost.app.clipboard.xposed.LsposedStatus
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.json.JSONArray
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private val Context.bifrostDataStore: DataStore<Preferences> by preferencesDataStore(name = "bifrost_settings")

enum class ClipboardModePreference(val id: String, val label: String) {
    AUTO("auto", "Auto (LSPosed -> Root -> Fallback)"),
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

data class ClipboardModeStatus(
    val activeMode: String = ClipboardController.MODE_STANDARD_FALLBACK,
    val rootAvailable: Boolean = false,
    val lsposedActive: Boolean = false,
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
    val serviceEnabled: Boolean = false,
)

object BifrostRepository {
    private val KEY_DEVICE_ID = stringPreferencesKey("device_id")
    private val KEY_DEVICE_NAME = stringPreferencesKey("device_name")
    private val KEY_ENDPOINTS = stringPreferencesKey("endpoints_json")
    private val KEY_PAIRING_KEY = stringPreferencesKey("pairing_key")
    private val KEY_CLIPBOARD_MODE = stringPreferencesKey("clipboard_mode_pref")
    private val KEY_SERVICE_ENABLED = booleanPreferencesKey("service_enabled")

    private val repoScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    private var initialized = false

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

    private val peerMap = LinkedHashMap<String, PeerInfo>()
    private val peerLock = Any()

    fun init(context: Context) {
        val appContext = context.applicationContext
        if (initialized) return
        synchronized(this) {
            if (initialized) return
            initialized = true
        }
        repoScope.launch {
            loadSettings(appContext)
            refreshPrivilegeProbe()
        }
    }

    suspend fun loadSettings(context: Context): BifrostSettings {
        val appContext = context.applicationContext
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
        val enabled = prefs[KEY_SERVICE_ENABLED] ?: false

        val loaded = BifrostSettings(
            deviceId = deviceId,
            deviceName = deviceName,
            endpoints = endpoints,
            pairingKey = pairingKey,
            clipboardModePref = modePref,
            serviceEnabled = enabled,
        )
        _settings.value = loaded
        return loaded
    }

    suspend fun savePairingSettings(
        context: Context,
        deviceName: String,
        endpoints: List<String>,
        pairingKey: String,
    ) {
        val appContext = context.applicationContext
        val cleanEndpoints = endpoints.map { it.trim() }.filter { it.isNotBlank() }.distinct()
        val cleanName = deviceName.trim().ifBlank { Build.MODEL ?: "Android Device" }
        val cleanKey = pairingKey.trim()

        appContext.bifrostDataStore.edit { prefs ->
            prefs[KEY_DEVICE_NAME] = cleanName
            prefs[KEY_ENDPOINTS] = serializeEndpointsJson(cleanEndpoints)
            prefs[KEY_PAIRING_KEY] = cleanKey
        }

        _settings.value = _settings.value.copy(
            deviceName = cleanName,
            endpoints = cleanEndpoints,
            pairingKey = cleanKey,
        )
        addLog("Saved pairing settings (${cleanEndpoints.size} endpoint(s))")
    }

    suspend fun saveClipboardModePreference(context: Context, pref: ClipboardModePreference) {
        val appContext = context.applicationContext
        appContext.bifrostDataStore.edit { it[KEY_CLIPBOARD_MODE] = pref.id }
        _settings.value = _settings.value.copy(clipboardModePref = pref)
        addLog("Clipboard mode preference set to ${pref.label}")
    }

    suspend fun setServiceEnabledPersisted(context: Context, enabled: Boolean) {
        context.applicationContext.bifrostDataStore.edit { it[KEY_SERVICE_ENABLED] = enabled }
        _settings.value = _settings.value.copy(serviceEnabled = enabled)
    }

    fun refreshPrivilegeProbe() {
        repoScope.launch {
            val lsposed = LsposedStatus.isLsposedActive()
            val root = RootClipboardBridge.probeRootAccess()
            val cur = _clipboardModeStatus.value
            _clipboardModeStatus.value = cur.copy(
                rootAvailable = root,
                lsposedActive = lsposed,
            )
        }
    }

    fun updateServiceRunning(running: Boolean) {
        _serviceRunning.value = running
        if (!running) {
            _connectionState.value = ConnectionState.Disconnected
            clearPeers()
        }
    }

    fun updateConnectionState(state: ConnectionState) {
        _connectionState.value = state
        if (state is ConnectionState.Disconnected || state is ConnectionState.WaitingForNetwork) {
            clearPeers()
        }
    }

    fun updateSyncPaused(paused: Boolean) {
        _syncPaused.value = paused
    }

    fun updateClipboardModeStatus(status: ClipboardModeStatus) {
        _clipboardModeStatus.value = status
    }

    fun upsertPeer(peer: PeerInfo) {
        synchronized(peerLock) {
            peerMap[peer.deviceId] = peer
            _peers.value = peerMap.values.toList()
        }
    }

    fun removePeer(deviceId: String) {
        synchronized(peerLock) {
            if (peerMap.remove(deviceId) != null) {
                _peers.value = peerMap.values.toList()
            }
        }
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
        // Keep only the 6 most recent transfers in UI state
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
