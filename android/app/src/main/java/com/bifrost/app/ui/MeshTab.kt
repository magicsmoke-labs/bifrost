package com.bifrost.app.ui

import android.content.Intent
import android.provider.Settings
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Laptop
import androidx.compose.material.icons.filled.Nfc
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.UploadFile
import androidx.compose.material.icons.filled.WifiTethering
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.bifrost.app.nfc.NfcHardwareStatus
import com.bifrost.app.nfc.NfcTapManager
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ConnectionState
import com.bifrost.app.service.PeerInfo
import com.bifrost.app.service.TransferProgressState
import com.bifrost.app.service.WifiDirectLinkState
import com.bifrost.app.service.WifiDirectManager
import com.bifrost.app.ui.theme.Continuity
import com.bifrost.app.ui.theme.GlassCard
import com.bifrost.app.ui.theme.GlassPill
import com.bifrost.app.ui.theme.IconTile
import com.bifrost.app.ui.theme.SectionHeader
import com.bifrost.app.ui.theme.continuitySwitchColors
import com.bifrost.app.ui.theme.glassCardColors

@Composable
fun MeshTab(
    onPickFileToSend: (targetDeviceId: String?) -> Unit,
    onPickFileForNfcTap: () -> Unit = {},
) {
    val context = LocalContext.current
    val serviceRunning by BifrostRepository.serviceRunning.collectAsState()
    val connectionState by BifrostRepository.connectionState.collectAsState()
    val syncPaused by BifrostRepository.syncPaused.collectAsState()
    val peers by BifrostRepository.peers.collectAsState()
    val transfers by BifrostRepository.activeTransfers.collectAsState()
    val clipStatus by BifrostRepository.clipboardModeStatus.collectAsState()
    val settings by BifrostRepository.settings.collectAsState()
    val logs by BifrostRepository.activityLog.collectAsState()
    val ringActive by BifrostRepository.ringActive.collectAsState()
    val wifiDirectState by BifrostRepository.wifiDirectState.collectAsState()
    val nfcStaged by NfcTapManager.stagedItem.collectAsState()
    val nfcWriteReq by NfcTapManager.writeRequest.collectAsState()
    val nfcReaderActive by NfcTapManager.readerActive.collectAsState()
    val nfcFeedback by NfcTapManager.lastTapFeedback.collectAsState()
    val nfcHardware = NfcTapManager.hardwareStatus(context)

    val hostP2pPermLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestMultiplePermissions(),
    ) { granted ->
        if (granted.values.all { it }) {
            BifrostForegroundService.hostWifiDirectGroup(context)
        } else {
            Toast.makeText(
                context,
                "Nearby Wi-Fi Devices permission is required to host a Wi-Fi Direct group",
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    var selectedTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    if (selectedTargetId != null && peers.none { it.deviceId == selectedTargetId }) {
        selectedTargetId = null
    }

    val heroColor = when {
        syncPaused && connectionState is ConnectionState.Connected -> Continuity.Amber
        connectionState is ConnectionState.Connected -> Continuity.Green
        connectionState is ConnectionState.Connecting -> Continuity.Amber
        else -> Continuity.Gray
    }
    val animatedHero by animateColorAsState(heroColor, tween(500), label = "heroColor")

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item(key = "ring") {
            AnimatedVisibility(
                visible = ringActive,
                enter = fadeIn() + expandVertically(),
                exit = fadeOut() + shrinkVertically(),
            ) {
                GlassCard(
                    modifier = Modifier.fillMaxWidth(),
                    colors = glassCardColors(Continuity.Red.copy(alpha = 0.16f)),
                    borderColor = Continuity.Red.copy(alpha = 0.35f),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(
                            modifier = Modifier
                                .size(34.dp)
                                .background(Continuity.Red.copy(alpha = 0.25f), CircleShape),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                Icons.Filled.NotificationsActive,
                                contentDescription = null,
                                tint = Color(0xFFFFDAD6),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                        Spacer(Modifier.width(12.dp))
                        Text(
                            text = "Find My Device is ringing!",
                            style = MaterialTheme.typography.titleSmall,
                            color = Color(0xFFFFDAD6),
                            modifier = Modifier.weight(1f),
                        )
                        Button(
                            onClick = { BifrostForegroundService.stopRinging(context) },
                            colors = ButtonDefaults.buttonColors(containerColor = Continuity.Red),
                        ) {
                            Text("Stop")
                        }
                    }
                }
            }
        }

        // "This phone" Continuity hero card — service & connection control
        item(key = "hero") {
            GlassCard(modifier = Modifier.fillMaxWidth()) {
                Box {
                    // Ambient status glow
                    Box(
                        modifier = Modifier
                            .offset(x = (-30).dp, y = (-40).dp)
                            .size(160.dp)
                            .background(
                                Brush.radialGradient(
                                    listOf(animatedHero.copy(alpha = 0.22f), Color.Transparent),
                                ),
                                CircleShape,
                            ),
                    )
                    Column(modifier = Modifier.padding(18.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Box {
                                IconTile(
                                    icon = Icons.Filled.PhoneAndroid,
                                    tint = Continuity.TextPrimary,
                                    size = 48.dp,
                                )
                                Box(
                                    modifier = Modifier
                                        .align(Alignment.BottomEnd)
                                        .offset(x = 3.dp, y = 3.dp)
                                        .size(15.dp)
                                        .background(Continuity.Base, CircleShape),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Box(
                                        Modifier
                                            .size(9.dp)
                                            .background(animatedHero, CircleShape),
                                    )
                                }
                            }
                            Spacer(Modifier.width(14.dp))
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = when (val st = connectionState) {
                                        is ConnectionState.Connected -> "Connected to ${st.serverDeviceId}"
                                        is ConnectionState.Connecting -> "Connecting..."
                                        is ConnectionState.WaitingForNetwork -> "Waiting for Network"
                                        ConnectionState.Disconnected -> "Mesh Offline"
                                    },
                                    style = MaterialTheme.typography.titleMedium,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Spacer(modifier = Modifier.height(2.dp))
                                Text(
                                    text = when (val st = connectionState) {
                                        is ConnectionState.Connected -> st.endpoint
                                        is ConnectionState.Connecting -> st.endpoint
                                        is ConnectionState.WaitingForNetwork -> st.reason
                                        ConnectionState.Disconnected ->
                                            if (settings.pairingKey.isBlank()) {
                                                "Configure endpoint & pairing key in Pairing tab"
                                            } else {
                                                "Service stopped"
                                            }
                                    },
                                    style = MaterialTheme.typography.bodySmall.copy(
                                        fontFamily = FontFamily.Monospace,
                                    ),
                                    color = Continuity.TextSecondary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }

                        Spacer(modifier = Modifier.height(16.dp))

                        Button(
                            onClick = {
                                if (serviceRunning) {
                                    BifrostForegroundService.stopService(context)
                                } else if (settings.pairingKey.isBlank() ||
                                    (settings.endpoints.isEmpty() && settings.wifiDirect == null)
                                ) {
                                    Toast.makeText(
                                        context,
                                        "Set an endpoint & pairing key in Pairing first",
                                        Toast.LENGTH_SHORT,
                                    ).show()
                                } else {
                                    BifrostForegroundService.startService(context)
                                }
                            },
                            modifier = Modifier.fillMaxWidth().height(46.dp),
                            shape = RoundedCornerShape(50),
                            colors = if (serviceRunning) {
                                ButtonDefaults.buttonColors(
                                    containerColor = Continuity.GlassFillStrong,
                                    contentColor = Continuity.TextPrimary,
                                )
                            } else {
                                ButtonDefaults.buttonColors(
                                    containerColor = Continuity.Blue,
                                    contentColor = Color.White,
                                )
                            },
                        ) {
                            Icon(
                                imageVector = if (serviceRunning) Icons.Filled.Stop else Icons.Filled.PlayArrow,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(modifier = Modifier.width(6.dp))
                            Text(if (serviceRunning) "Stop" else "Start")
                        }

                        Spacer(modifier = Modifier.height(14.dp))
                        HorizontalDivider(color = Continuity.Hairline)
                        Spacer(modifier = Modifier.height(12.dp))

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text("Pause Sync", style = MaterialTheme.typography.bodyMedium)
                                Text(
                                    text = "Mode: ${clipStatus.activeMode}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = Continuity.TextTertiary,
                                )
                            }
                            Switch(
                                checked = syncPaused,
                                onCheckedChange = { BifrostForegroundService.togglePause(context) },
                                colors = continuitySwitchColors(Continuity.Amber),
                            )
                        }

                        Spacer(modifier = Modifier.height(12.dp))

                        OutlinedButton(
                            onClick = {
                                val ok = BifrostForegroundService.captureClipboardNow(context)
                                Toast.makeText(
                                    context,
                                    if (ok) "Clipboard pushed to mesh" else "Clipboard unchanged or service not running",
                                    Toast.LENGTH_SHORT,
                                ).show()
                            },
                            enabled = serviceRunning,
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(50),
                            border = BorderStroke(1.dp, Continuity.HairlineStrong),
                        ) {
                            Icon(
                                imageVector = Icons.Filled.ContentPaste,
                                contentDescription = null,
                                tint = Continuity.Teal,
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(modifier = Modifier.width(8.dp))
                            Text("Push Clipboard Now", color = Continuity.TextPrimary)
                        }
                    }
                }
            }
        }

        // Wi-Fi Direct (No-LAN Max Speed) Card
        item(key = "wifiDirect") {
            val savedWfd = settings.wifiDirect
            val isActive = wifiDirectState is WifiDirectLinkState.Connected ||
                wifiDirectState is WifiDirectLinkState.Connecting ||
                wifiDirectState is WifiDirectLinkState.HostingGroup
            GlassCard(
                modifier = Modifier.fillMaxWidth(),
                borderColor = if (isActive) Continuity.Teal.copy(alpha = 0.35f) else Continuity.Hairline,
            ) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconTile(
                            icon = Icons.Filled.WifiTethering,
                            tint = if (isActive) Continuity.Teal else Continuity.TextSecondary,
                            size = 42.dp,
                        )
                        Spacer(Modifier.width(12.dp))
                        Column(modifier = Modifier.weight(1f)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    text = "Wi-Fi Direct",
                                    style = MaterialTheme.typography.titleMedium,
                                )
                                when (wifiDirectState) {
                                    is WifiDirectLinkState.Connected ->
                                        GlassPill(text = "DIRECT", tint = Continuity.Teal)
                                    is WifiDirectLinkState.Connecting ->
                                        GlassPill(text = "JOINING", tint = Continuity.Amber)
                                    is WifiDirectLinkState.HostingGroup ->
                                        GlassPill(text = "HOSTING 5G", tint = Continuity.Teal)
                                    is WifiDirectLinkState.Error ->
                                        GlassPill(text = "ERROR", tint = Continuity.Red)
                                    WifiDirectLinkState.Off ->
                                        GlassPill(text = "OFF", tint = Continuity.TextTertiary, filled = false)
                                }
                            }
                            Spacer(modifier = Modifier.height(2.dp))
                            Text(
                                text = when (val st = wifiDirectState) {
                                    is WifiDirectLinkState.Connected ->
                                        "Linked to ${st.ssid} (${st.hostIp}) • Max P2P speed"
                                    is WifiDirectLinkState.Connecting ->
                                        "Connecting to ${st.ssid}..."
                                    is WifiDirectLinkState.HostingGroup ->
                                        "SSID: ${st.ssid} · Pass: ${st.passphrase} · IP: ${st.groupOwnerIp}"
                                    is WifiDirectLinkState.Error -> st.message
                                    WifiDirectLinkState.Off ->
                                        if (savedWfd != null) {
                                            "Ready to join ${savedWfd.ssid} directly — no router/LAN needed."
                                        } else {
                                            "Enable Wi-Fi Direct on Desktop and scan its QR to pair offline."
                                        }
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = if (wifiDirectState is WifiDirectLinkState.Error) {
                                    Continuity.Red
                                } else {
                                    Continuity.TextSecondary
                                },
                            )
                        }
                    }

                    Spacer(modifier = Modifier.height(12.dp))

                    if (isActive) {
                        OutlinedButton(
                            onClick = { BifrostForegroundService.disconnectWifiDirect(context) },
                            modifier = Modifier.fillMaxWidth().height(42.dp),
                            shape = RoundedCornerShape(50),
                            border = BorderStroke(1.dp, Continuity.HairlineStrong),
                        ) {
                            Text("Disconnect Wi-Fi Direct", color = Continuity.TextPrimary)
                        }
                    } else {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Button(
                                onClick = {
                                    if (settings.pairingKey.isBlank()) {
                                        Toast.makeText(
                                            context,
                                            "Scan Desktop QR in Pairing tab first",
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    } else {
                                        BifrostForegroundService.connectWifiDirect(context)
                                    }
                                },
                                enabled = savedWfd != null,
                                modifier = Modifier.weight(1f).height(42.dp),
                                shape = RoundedCornerShape(50),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = Continuity.Teal,
                                    contentColor = Color(0xFF04131A),
                                    disabledContainerColor = Continuity.GlassFill,
                                    disabledContentColor = Continuity.TextTertiary,
                                ),
                            ) {
                                Text("Connect Direct")
                            }
                            OutlinedButton(
                                onClick = {
                                    if (WifiDirectManager.hasP2pPermissions(context)) {
                                        BifrostForegroundService.hostWifiDirectGroup(context)
                                    } else {
                                        hostP2pPermLauncher.launch(WifiDirectManager.requiredPermissions())
                                    }
                                },
                                modifier = Modifier.height(42.dp),
                                shape = RoundedCornerShape(50),
                                border = BorderStroke(1.dp, Continuity.HairlineStrong),
                            ) {
                                Text("Host 5G", color = Continuity.TextPrimary)
                            }
                        }
                    }
                }
            }
        }

        // NFC Tap-to-Send Card
        item(key = "nfcTap") {
            val nfcArmed = nfcStaged != null || nfcWriteReq != null || nfcReaderActive
            GlassCard(
                modifier = Modifier.fillMaxWidth(),
                borderColor = if (nfcArmed) Continuity.Violet.copy(alpha = 0.42f) else Continuity.Hairline,
            ) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconTile(
                            icon = Icons.Filled.Nfc,
                            tint = if (nfcArmed) Continuity.Violet else Continuity.TextSecondary,
                            size = 42.dp,
                        )
                        Spacer(Modifier.width(12.dp))
                        Column(modifier = Modifier.weight(1f)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    text = "NFC Tap-to-Send",
                                    style = MaterialTheme.typography.titleMedium,
                                )
                                when {
                                    nfcWriteReq != null -> GlassPill(text = "WRITE TAG", tint = Continuity.Amber)
                                    nfcStaged != null -> GlassPill(text = "ARMED", tint = Continuity.Violet)
                                    nfcReaderActive -> GlassPill(text = "SCANNING", tint = Continuity.Blue)
                                    nfcHardware == NfcHardwareStatus.READY ->
                                        GlassPill(text = "READY", tint = Continuity.Green, filled = false)
                                    nfcHardware == NfcHardwareStatus.DISABLED ->
                                        GlassPill(text = "NFC OFF", tint = Continuity.Amber)
                                    else ->
                                        GlassPill(text = "NO NFC", tint = Continuity.TextTertiary, filled = false)
                                }
                            }
                            Spacer(modifier = Modifier.height(2.dp))
                            Text(
                                text = when {
                                    nfcWriteReq != null ->
                                        "Hold a blank NFC sticker to the back of your phone to program for ${nfcWriteReq!!.peerName}."
                                    nfcStaged != null ->
                                        "${nfcStaged!!.label} • Tap your PC's NFC sticker or another Bifrost phone."
                                    nfcFeedback != null -> nfcFeedback!!
                                    nfcHardware == NfcHardwareStatus.DISABLED ->
                                        "Turn on Android NFC to tap PC stickers or beam files phone-to-phone."
                                    else ->
                                        "Stage a file or clipboard, then tap a PC NFC sticker or another Bifrost phone."
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = Continuity.TextSecondary,
                            )
                        }
                    }

                    Spacer(modifier = Modifier.height(12.dp))

                    if (nfcHardware == NfcHardwareStatus.DISABLED) {
                        OutlinedButton(
                            onClick = {
                                runCatching {
                                    context.startActivity(
                                        Intent(Settings.ACTION_NFC_SETTINGS)
                                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                    )
                                }
                            },
                            modifier = Modifier.fillMaxWidth().height(42.dp),
                            shape = RoundedCornerShape(50),
                            border = BorderStroke(1.dp, Continuity.Amber.copy(alpha = 0.45f)),
                        ) {
                            Text("Enable NFC in Settings", color = Continuity.Amber)
                        }
                    } else if (nfcWriteReq != null) {
                        OutlinedButton(
                            onClick = { NfcTapManager.cancelWriteTag() },
                            modifier = Modifier.fillMaxWidth().height(42.dp),
                            shape = RoundedCornerShape(50),
                            border = BorderStroke(1.dp, Continuity.HairlineStrong),
                        ) {
                            Text("Cancel NFC Tag Write", color = Continuity.TextPrimary)
                        }
                    } else if (nfcStaged != null) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Button(
                                onClick = { NfcTapManager.setPhoneTapReaderMode(!nfcReaderActive) },
                                modifier = Modifier.weight(1f).height(42.dp),
                                shape = RoundedCornerShape(50),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = if (nfcReaderActive) Continuity.Blue else Continuity.Violet,
                                    contentColor = Color.White,
                                ),
                            ) {
                                Text(if (nfcReaderActive) "Stop Reader" else "Tap Phone")
                            }
                            OutlinedButton(
                                onClick = { NfcTapManager.clearStaged() },
                                modifier = Modifier.height(42.dp),
                                shape = RoundedCornerShape(50),
                                border = BorderStroke(1.dp, Continuity.HairlineStrong),
                            ) {
                                Text("Clear", color = Continuity.TextPrimary)
                            }
                        }
                    } else {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Button(
                                onClick = onPickFileForNfcTap,
                                enabled = nfcHardware == NfcHardwareStatus.READY,
                                modifier = Modifier.weight(1f).height(42.dp),
                                shape = RoundedCornerShape(50),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = Continuity.Violet,
                                    contentColor = Color.White,
                                    disabledContainerColor = Continuity.GlassFill,
                                    disabledContentColor = Continuity.TextTertiary,
                                ),
                            ) {
                                Text("Stage File")
                            }
                            OutlinedButton(
                                onClick = { NfcTapManager.stageCurrentClipboard() },
                                enabled = nfcHardware == NfcHardwareStatus.READY,
                                modifier = Modifier.height(42.dp),
                                shape = RoundedCornerShape(50),
                                border = BorderStroke(1.dp, Continuity.HairlineStrong),
                            ) {
                                Text("Clipboard", color = Continuity.TextPrimary)
                            }
                            val targetPeer = peers.firstOrNull { it.deviceId == selectedTargetId }
                                ?: peers.firstOrNull { it.platform.lowercase() != "android" }
                                ?: peers.firstOrNull()
                            OutlinedButton(
                                onClick = {
                                    if (targetPeer != null) {
                                        NfcTapManager.armWritePeerTag(
                                            peerDeviceId = targetPeer.deviceId,
                                            peerName = targetPeer.deviceName,
                                        )
                                    } else {
                                        Toast.makeText(
                                            context,
                                            "Connect to your PC first to write its NFC sticker",
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    }
                                },
                                enabled = nfcHardware == NfcHardwareStatus.READY,
                                modifier = Modifier.height(42.dp),
                                shape = RoundedCornerShape(50),
                                border = BorderStroke(1.dp, Continuity.HairlineStrong),
                            ) {
                                Text("Write Tag", color = Continuity.TextPrimary)
                            }
                        }
                    }
                }
            }
        }

        // Connected Peers
        item(key = "peersHeader") {
            SectionHeader("Connected Devices (${peers.size})")
        }

        if (peers.isEmpty()) {
            item(key = "peersEmpty") {
                GlassCard(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.padding(16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        IconTile(icon = Icons.Filled.Laptop, tint = Continuity.Blue, size = 40.dp)
                        Spacer(Modifier.width(12.dp))
                        Text(
                            text = "No peers online yet. Start Bifrost on your Windows or Linux desktop and connect.",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }
            }
        } else {
            items(peers, key = { it.deviceId }) { peer ->
                PeerCard(peer, modifier = Modifier.animateItem())
            }
        }

        // File Drop
        item(key = "fileHeader") { SectionHeader("File Drop") }
        item(key = "fileDrop") {
            GlassCard(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconTile(icon = Icons.Filled.UploadFile, tint = Continuity.Green, size = 40.dp)
                        Spacer(Modifier.width(12.dp))
                        Column {
                            Text(text = "File Drop", style = MaterialTheme.typography.titleMedium)
                            Text(
                                text = "Stream encrypted 256 KiB chunks to all devices or a specific peer.",
                                style = MaterialTheme.typography.bodySmall,
                                color = Continuity.TextSecondary,
                            )
                        }
                    }
                    Spacer(modifier = Modifier.height(12.dp))

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ContinuityChip(
                            selected = selectedTargetId == null,
                            onClick = { selectedTargetId = null },
                            label = "All Devices",
                        )
                        peers.forEach { peer ->
                            ContinuityChip(
                                selected = selectedTargetId == peer.deviceId,
                                onClick = { selectedTargetId = peer.deviceId },
                                label = peer.deviceName,
                            )
                        }
                    }

                    Spacer(modifier = Modifier.height(12.dp))

                    Button(
                        onClick = { onPickFileToSend(selectedTargetId) },
                        enabled = connectionState is ConnectionState.Connected,
                        modifier = Modifier.fillMaxWidth().height(46.dp),
                        shape = RoundedCornerShape(50),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = Continuity.Blue,
                            contentColor = Color.White,
                            disabledContainerColor = Continuity.GlassFill,
                            disabledContentColor = Continuity.TextTertiary,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Filled.UploadFile,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Text("Pick & Send File")
                    }

                    if (transfers.isNotEmpty()) {
                        Spacer(modifier = Modifier.height(14.dp))
                        transfers.values.reversed().forEach { transfer ->
                            TransferProgressRow(transfer)
                            Spacer(modifier = Modifier.height(10.dp))
                        }
                    }
                }
            }
        }

        // Activity Log
        if (logs.isNotEmpty()) {
            item(key = "logHeader") { SectionHeader("Recent Activity") }
            item(key = "log") {
                GlassCard(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        logs.takeLast(8).reversed().forEach { entry ->
                            Row {
                                Text(
                                    text = entry.timestamp,
                                    style = MaterialTheme.typography.labelSmall.copy(
                                        fontFamily = FontFamily.Monospace,
                                    ),
                                    color = Continuity.TextTertiary,
                                )
                                Spacer(Modifier.width(8.dp))
                                Text(
                                    text = entry.message,
                                    style = MaterialTheme.typography.labelSmall.copy(
                                        fontFamily = FontFamily.Monospace,
                                    ),
                                    color = Continuity.TextSecondary,
                                )
                            }
                        }
                    }
                }
            }
        }

        item(key = "bottomSpacer") { Spacer(modifier = Modifier.height(8.dp)) }
    }
}

@Composable
private fun ContinuityChip(selected: Boolean, onClick: () -> Unit, label: String) {
    FilterChip(
        selected = selected,
        onClick = onClick,
        label = { Text(label) },
        shape = RoundedCornerShape(50),
        colors = FilterChipDefaults.filterChipColors(
            containerColor = Continuity.GlassFill,
            labelColor = Continuity.TextSecondary,
            selectedContainerColor = Continuity.Blue.copy(alpha = 0.22f),
            selectedLabelColor = Color.White,
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = true,
            selected = selected,
            borderColor = Continuity.Hairline,
            selectedBorderColor = Continuity.Blue.copy(alpha = 0.5f),
            borderWidth = 1.dp,
            selectedBorderWidth = 1.dp,
        ),
    )
}

@Composable
private fun PeerCard(peer: PeerInfo, modifier: Modifier = Modifier) {
    val (platformIcon, platformTint) = when (peer.platform.lowercase()) {
        "windows" -> Icons.Filled.Computer to Continuity.Blue
        "linux" -> Icons.Filled.Laptop to Continuity.Amber
        else -> Icons.Filled.PhoneAndroid to Continuity.Green
    }

    GlassCard(modifier = modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box {
                    IconTile(
                        icon = platformIcon,
                        tint = platformTint,
                        size = 46.dp,
                        contentDescription = peer.platform,
                    )
                    Box(
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .offset(x = 3.dp, y = 3.dp)
                            .size(15.dp)
                            .background(Continuity.Base, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            Modifier
                                .size(9.dp)
                                .background(
                                    if (peer.syncPaused) Continuity.Amber else Continuity.Green,
                                    CircleShape,
                                ),
                        )
                    }
                }
                Spacer(modifier = Modifier.width(14.dp))
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = peer.deviceName,
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = peer.platform.replaceFirstChar { it.uppercase() },
                        style = MaterialTheme.typography.labelSmall,
                        color = Continuity.TextTertiary,
                    )
                }
                peer.batteryPercent?.let { pct ->
                    BatteryGlyph(percent = pct, charging = peer.isCharging == true)
                }
            }

            Spacer(Modifier.height(12.dp))

            Row(
                modifier = Modifier.horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val transport = peer.transportKind?.wireName?.lowercase()
                if (transport != null) {
                    GlassPill(
                        text = if (transport == "wifi_direct") "WI-FI DIRECT" else transport.uppercase(),
                        tint = when (transport) {
                            "wifi_direct" -> Continuity.Teal
                            "lan" -> Continuity.Green
                            "tailscale" -> Continuity.Violet
                            "wan" -> Continuity.Amber
                            else -> Continuity.TextSecondary
                        },
                    )
                }
                peer.rttMs?.let { GlassPill(text = "${it}ms", tint = Continuity.TextSecondary, filled = false) }
                GlassPill(
                    text = peer.clipboardMode.ifBlank { "ready" },
                    tint = Continuity.Teal,
                    filled = false,
                )
                if (peer.syncPaused) {
                    GlassPill(text = "Paused", tint = Continuity.Amber)
                }
            }
        }
    }
}

@Composable
private fun BatteryGlyph(percent: Int, charging: Boolean) {
    val clamped = percent.coerceIn(0, 100)
    val fraction by animateFloatAsState(clamped / 100f, tween(700), label = "battery")
    val fill = when {
        charging -> Continuity.Green
        clamped <= 20 -> Continuity.Red
        else -> Color.White.copy(alpha = 0.85f)
    }
    Row(
        modifier = Modifier
            .background(Color.Black.copy(alpha = 0.22f), RoundedCornerShape(50))
            .border(1.dp, Continuity.Hairline, RoundedCornerShape(50))
            .padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (charging) {
            Icon(
                Icons.Filled.Bolt,
                contentDescription = "Charging",
                tint = Continuity.Green,
                modifier = Modifier.size(12.dp),
            )
            Spacer(Modifier.width(2.dp))
        }
        Text(
            text = "$clamped%",
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            color = Continuity.TextPrimary,
        )
        Spacer(Modifier.width(6.dp))
        // Battery body
        Box(
            modifier = Modifier
                .width(22.dp)
                .height(11.dp)
                .border(1.dp, Color.White.copy(alpha = 0.4f), RoundedCornerShape(3.5.dp))
                .padding(2.dp),
        ) {
            Box(
                Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(fraction)
                    .background(fill, RoundedCornerShape(1.5.dp)),
            )
        }
        Box(
            Modifier
                .padding(start = 1.dp)
                .width(1.5.dp)
                .height(4.dp)
                .background(Color.White.copy(alpha = 0.4f), RoundedCornerShape(1.dp)),
        )
    }
}

@Composable
private fun TransferProgressRow(transfer: TransferProgressState) {
    val progress by animateFloatAsState(transfer.progressFraction, tween(300), label = "transfer")
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(Color.Black.copy(alpha = 0.2f), RoundedCornerShape(14.dp))
            .border(1.dp, Continuity.Hairline, RoundedCornerShape(14.dp))
            .padding(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "${if (transfer.direction == "sending") "↑" else "↓"} ${transfer.fileName}",
                style = MaterialTheme.typography.bodySmall,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Spacer(modifier = Modifier.width(8.dp))
            Text(
                text = when {
                    transfer.error != null -> "Error"
                    transfer.completed -> "Done"
                    else -> "${(transfer.progressFraction * 100).toInt()}%"
                },
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = when {
                    transfer.error != null -> Continuity.Red
                    transfer.completed -> Continuity.Green
                    else -> Continuity.Blue
                },
            )
        }
        Spacer(modifier = Modifier.height(8.dp))
        LinearProgressIndicator(
            progress = { progress },
            modifier = Modifier
                .fillMaxWidth()
                .height(5.dp),
            color = if (transfer.error != null) Continuity.Red else Continuity.Blue,
            trackColor = Continuity.GlassFillStrong,
            strokeCap = StrokeCap.Round,
            gapSize = 0.dp,
            drawStopIndicator = {},
        )
    }
}
