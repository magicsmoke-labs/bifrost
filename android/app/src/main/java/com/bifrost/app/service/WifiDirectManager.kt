package com.bifrost.app.service

import android.Manifest
import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiNetworkSpecifier
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pInfo
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import com.bifrost.app.protocol.BifrostConstants
import java.net.Inet4Address

sealed interface WifiDirectLinkState {
    data object Off : WifiDirectLinkState
    data class Connecting(val ssid: String) : WifiDirectLinkState
    data class Connected(
        val ssid: String,
        val hostIp: String,
        val port: Int,
        val endpointUrl: String,
    ) : WifiDirectLinkState
    data class HostingGroup(
        val ssid: String,
        val passphrase: String,
        val groupOwnerIp: String,
    ) : WifiDirectLinkState
    data class Error(val message: String) : WifiDirectLinkState
}

/**
 * Manages router-free Wi-Fi Direct peer-to-peer connectivity on Android:
 *
 * 1. **Client mode (`connectToDesktop`)**: Uses Android 10+ `WifiNetworkSpecifier` with
 *    `NET_CAPABILITY_INTERNET` removed so Android joins the desktop's 5 GHz Wi-Fi Direct
 *    Autonomous Group Owner (`DIRECT-xx-Bifrost`) while keeping 5G/LTE cellular data intact!
 *    Automatically resolves the PC's live gateway IP from `LinkProperties` (DHCP server / gateway
 *    route) and provides the bound `Network` handle so OkHttp routes directly over Wi-Fi Direct.
 *
 * 2. **Host mode (`startLocalP2pGroup`)**: Uses `WifiP2pManager.createGroup` (5 GHz preferred on
 *    API 29+) so Android can host an autonomous Wi-Fi Direct group (`192.168.49.1`) for desktops
 *    without a Wi-Fi Direct Autonomous GO driver.
 */
class WifiDirectManager(
    private val context: Context,
    private val callbacks: Callbacks,
) {
    interface Callbacks {
        fun onStateChanged(state: WifiDirectLinkState)
        fun onDirectNetworkReady(network: Network, endpointUrl: String)
        fun onDirectNetworkLost()
    }

    companion object {
        private const val TAG = "BifrostWFD"

        fun requiredPermissions(): Array<String> =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                arrayOf(Manifest.permission.NEARBY_WIFI_DEVICES)
            } else {
                arrayOf(Manifest.permission.ACCESS_FINE_LOCATION)
            }

        fun hasP2pPermissions(context: Context): Boolean =
            requiredPermissions().all { perm ->
                ContextCompat.checkSelfPermission(context, perm) == PackageManager.PERMISSION_GRANTED
            }
    }

    private val connectivityManager =
        context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager

    private val wifiP2pManager: WifiP2pManager? =
        runCatching { context.getSystemService(Context.WIFI_P2P_SERVICE) as? WifiP2pManager }.getOrNull()

    private val lock = Any()
    private var activeNetworkCallback: ConnectivityManager.NetworkCallback? = null
    private var activeNetwork: Network? = null
    private var activeSsid: String = ""
    private var activeFallbackHost: String = "192.168.137.1"
    private var activePort: Int = BifrostConstants.DEFAULT_PORT
    private var lastReportedEndpoint: String? = null

    private var p2pChannel: WifiP2pManager.Channel? = null
    private var p2pReceiverRegistered: Boolean = false

    private val p2pReceiver = object : BroadcastReceiver() {
        @SuppressLint("MissingPermission")
        override fun onReceive(ctx: Context, intent: Intent) {
            if (intent.action != WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION) return
            val mgr = wifiP2pManager ?: return
            val ch = p2pChannel ?: return
            if (!hasP2pPermissions(context)) return

            mgr.requestConnectionInfo(ch) { info: WifiP2pInfo? ->
                val goIp = info?.groupOwnerAddress?.hostAddress ?: "192.168.49.1"
                mgr.requestGroupInfo(ch) { group ->
                    if (group != null && group.isGroupOwner) {
                        val ssid = group.networkName ?: "DIRECT-Bifrost"
                        val pass = group.passphrase ?: ""
                        Log.i(TAG, "Android Wi-Fi Direct 5GHz group active: $ssid ($goIp)")
                        callbacks.onStateChanged(
                            WifiDirectLinkState.HostingGroup(
                                ssid = ssid,
                                passphrase = pass,
                                groupOwnerIp = goIp,
                            )
                        )
                    }
                }
            }
        }
    }

    fun connectToDesktop(
        ssid: String,
        passphrase: String,
        fallbackHost: String,
        port: Int,
    ) {
        val cleanSsid = ssid.trim()
        val cleanPass = passphrase.trim()
        val cleanHost = fallbackHost.trim().ifBlank { "192.168.137.1" }
        val effectivePort = if (port in 1..65535) port else BifrostConstants.DEFAULT_PORT

        if (cleanSsid.isEmpty() || cleanPass.length < 8) {
            callbacks.onStateChanged(
                WifiDirectLinkState.Error("Invalid Wi-Fi Direct credentials (scan Desktop QR with Wi-Fi Direct enabled)")
            )
            return
        }

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            callbacks.onStateChanged(
                WifiDirectLinkState.Error(
                    "Connect to '$cleanSsid' in Android Wi-Fi settings; Bifrost will use ws://$cleanHost:$effectivePort"
                )
            )
            return
        }

        disconnectInternal(notifyOff = false)

        synchronized(lock) {
            activeSsid = cleanSsid
            activeFallbackHost = cleanHost
            activePort = effectivePort
            lastReportedEndpoint = null
        }

        callbacks.onStateChanged(WifiDirectLinkState.Connecting(cleanSsid))

        try {
            val specifier = WifiNetworkSpecifier.Builder()
                .setSsid(cleanSsid)
                .setWpa2Passphrase(cleanPass)
                .build()

            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .setNetworkSpecifier(specifier)
                .build()

            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    val props = runCatching {
                        connectivityManager.getLinkProperties(network)
                    }.getOrNull()
                    handleDirectNetworkBound(network, props)
                }

                override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
                    handleDirectNetworkBound(network, linkProperties)
                }

                override fun onUnavailable() {
                    Log.w(TAG, "Wi-Fi Direct network unavailable for SSID=$cleanSsid")
                    synchronized(lock) {
                        activeNetworkCallback = null
                        activeNetwork = null
                        lastReportedEndpoint = null
                    }
                    callbacks.onDirectNetworkLost()
                    callbacks.onStateChanged(
                        WifiDirectLinkState.Error(
                            "Could not join '$cleanSsid'. Ensure Wi-Fi Direct is enabled on Desktop and tap Connect on the Android prompt."
                        )
                    )
                }

                override fun onLost(network: Network) {
                    val wasActive = synchronized(lock) {
                        if (activeNetwork == network) {
                            activeNetwork = null
                            lastReportedEndpoint = null
                            true
                        } else {
                            false
                        }
                    }
                    if (wasActive) {
                        Log.i(TAG, "Wi-Fi Direct network lost ($cleanSsid)")
                        callbacks.onDirectNetworkLost()
                        callbacks.onStateChanged(WifiDirectLinkState.Off)
                    }
                }
            }

            synchronized(lock) {
                activeNetworkCallback = callback
            }
            connectivityManager.requestNetwork(request, callback, 30_000)
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to request Wi-Fi Direct network: ${t.message}", t)
            callbacks.onStateChanged(
                WifiDirectLinkState.Error(t.message ?: "Failed to initiate Wi-Fi Direct connection")
            )
        }
    }

    private fun handleDirectNetworkBound(network: Network, linkProperties: LinkProperties?) {
        val (ssid, hostIp, port, endpointUrl, shouldNotify) = synchronized(lock) {
            activeNetwork = network
            val resolvedIp = resolveGatewayIpv4(linkProperties) ?: activeFallbackHost
            val url = "ws://$resolvedIp:$activePort${BifrostConstants.WS_PATH}"
            val changed = lastReportedEndpoint != url
            lastReportedEndpoint = url
            Tuple5(activeSsid, resolvedIp, activePort, url, changed)
        }

        if (shouldNotify) {
            Log.i(TAG, "Wi-Fi Direct link bound: ssid=$ssid endpoint=$endpointUrl")
            callbacks.onStateChanged(
                WifiDirectLinkState.Connected(
                    ssid = ssid,
                    hostIp = hostIp,
                    port = port,
                    endpointUrl = endpointUrl,
                )
            )
            callbacks.onDirectNetworkReady(network, endpointUrl)
        }
    }

    private fun resolveGatewayIpv4(props: LinkProperties?): String? {
        if (props == null) return null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val dhcp = props.dhcpServerAddress
            if (dhcp is Inet4Address && !dhcp.isLoopbackAddress && !dhcp.isAnyLocalAddress) {
                return dhcp.hostAddress
            }
        }
        for (route in props.routes) {
            val gw = route.gateway
            if (gw is Inet4Address && !gw.isLoopbackAddress && !gw.isAnyLocalAddress) {
                return gw.hostAddress
            }
        }
        return null
    }

    @SuppressLint("MissingPermission")
    fun startLocalP2pGroup() {
        val mgr = wifiP2pManager
        if (mgr == null) {
            callbacks.onStateChanged(WifiDirectLinkState.Error("Wi-Fi P2P hardware unavailable"))
            return
        }
        if (!hasP2pPermissions(context)) {
            callbacks.onStateChanged(
                WifiDirectLinkState.Error("Grant Nearby Wi-Fi Devices permission first to host a P2P group")
            )
            return
        }

        disconnectInternal(notifyOff = false)

        val channel = mgr.initialize(context, Looper.getMainLooper(), null)
        if (channel == null) {
            callbacks.onStateChanged(WifiDirectLinkState.Error("Failed to initialize Wi-Fi P2P channel"))
            return
        }
        synchronized(lock) {
            p2pChannel = channel
        }
        registerP2pReceiver()
        callbacks.onStateChanged(WifiDirectLinkState.Connecting("Starting 5 GHz P2P Group..."))

        val actionListener = object : WifiP2pManager.ActionListener {
            override fun onSuccess() {
                Log.i(TAG, "WifiP2pManager.createGroup succeeded")
                mgr.requestGroupInfo(channel) { group ->
                    if (group != null) {
                        callbacks.onStateChanged(
                            WifiDirectLinkState.HostingGroup(
                                ssid = group.networkName ?: "DIRECT-Bifrost",
                                passphrase = group.passphrase ?: "",
                                groupOwnerIp = "192.168.49.1",
                            )
                        )
                    }
                }
            }

            override fun onFailure(reason: Int) {
                val reasonLabel = when (reason) {
                    WifiP2pManager.P2P_UNSUPPORTED -> "Wi-Fi Direct P2P unsupported"
                    WifiP2pManager.BUSY -> "Wi-Fi P2P radio busy (retry in a moment)"
                    else -> "Wi-Fi P2P error ($reason)"
                }
                Log.w(TAG, "WifiP2pManager.createGroup failed: $reasonLabel")
                callbacks.onStateChanged(WifiDirectLinkState.Error(reasonLabel))
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val config = runCatching {
                WifiP2pConfig.Builder()
                    .setNetworkName("DIRECT-BF-Android")
                    .setPassphrase("bifrost-direct-5ghz")
                    .setGroupOperatingBand(WifiP2pConfig.GROUP_OWNER_BAND_5GHZ)
                    .build()
            }.getOrNull()
            if (config != null) {
                mgr.createGroup(channel, config, actionListener)
                return
            }
        }
        mgr.createGroup(channel, actionListener)
    }

    fun disconnect() {
        disconnectInternal(notifyOff = true)
    }

    private fun disconnectInternal(notifyOff: Boolean) {
        val cbToUnregister: ConnectivityManager.NetworkCallback?
        val hadNetwork: Boolean
        val chToRemove: WifiP2pManager.Channel?

        synchronized(lock) {
            cbToUnregister = activeNetworkCallback
            activeNetworkCallback = null
            hadNetwork = activeNetwork != null
            activeNetwork = null
            lastReportedEndpoint = null
            chToRemove = p2pChannel
            p2pChannel = null
        }

        if (cbToUnregister != null) {
            runCatching { connectivityManager.unregisterNetworkCallback(cbToUnregister) }
        }
        if (chToRemove != null) {
            unregisterP2pReceiver()
            runCatching { wifiP2pManager?.removeGroup(chToRemove, null) }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
                runCatching { chToRemove.close() }
            }
        }
        if (hadNetwork) {
            callbacks.onDirectNetworkLost()
        }
        if (notifyOff) {
            callbacks.onStateChanged(WifiDirectLinkState.Off)
        }
    }

    private fun registerP2pReceiver() {
        if (p2pReceiverRegistered) return
        val filter = IntentFilter(WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION)
        ContextCompat.registerReceiver(
            context,
            p2pReceiver,
            filter,
            ContextCompat.RECEIVER_EXPORTED,
        )
        p2pReceiverRegistered = true
    }

    private fun unregisterP2pReceiver() {
        if (!p2pReceiverRegistered) return
        runCatching { context.unregisterReceiver(p2pReceiver) }
        p2pReceiverRegistered = false
    }

    private data class Tuple5<A, B, C, D, E>(
        val first: A,
        val second: B,
        val third: C,
        val fourth: D,
        val fifth: E,
    )
}
