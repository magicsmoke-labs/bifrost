package com.bifrost.app.ui

import android.widget.Toast
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.BatteryStd
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Laptop
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.UploadFile
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ConnectionState
import com.bifrost.app.service.PeerInfo
import com.bifrost.app.service.TransferProgressState

@Composable
fun MeshTab(
    onPickFileToSend: (targetDeviceId: String?) -> Unit,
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

    var selectedTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    if (selectedTargetId != null && peers.none { it.deviceId == selectedTargetId }) {
        selectedTargetId = null
    }

    LazyColumn(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item { Spacer(modifier = Modifier.height(4.dp)) }

        if (ringActive) {
            item {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(
                        containerColor = MaterialTheme.colorScheme.errorContainer,
                    ),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(14.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Find My Device is ringing!",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.Bold,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                        )
                        Button(onClick = { BifrostForegroundService.stopRinging(context) }) {
                            Text("Stop")
                        }
                    }
                }
            }
        }

        // Service & Connection Control Card
        item {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(
                    containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                ),
            ) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = when (val st = connectionState) {
                                    is ConnectionState.Connected -> "Connected to ${st.serverDeviceId}"
                                    is ConnectionState.Connecting -> "Connecting..."
                                    is ConnectionState.WaitingForNetwork -> "Waiting for Network"
                                    ConnectionState.Disconnected -> "Mesh Offline"
                                },
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold,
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
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }

                        Spacer(modifier = Modifier.width(8.dp))

                        Button(
                            onClick = {
                                if (serviceRunning) {
                                    BifrostForegroundService.stopService(context)
                                } else if (settings.pairingKey.isBlank() || settings.endpoints.isEmpty()) {
                                    Toast.makeText(
                                        context,
                                        "Set an endpoint & pairing key in Pairing first",
                                        Toast.LENGTH_SHORT,
                                    ).show()
                                } else {
                                    BifrostForegroundService.startService(context)
                                }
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
                    }

                    Spacer(modifier = Modifier.height(12.dp))
                    HorizontalDivider()
                    Spacer(modifier = Modifier.height(10.dp))

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column {
                            Text("Pause Sync", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                text = "Mode: ${clipStatus.activeMode}",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Switch(
                            checked = syncPaused,
                            onCheckedChange = { BifrostForegroundService.togglePause(context) },
                        )
                    }

                    Spacer(modifier = Modifier.height(8.dp))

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
                    ) {
                        Icon(
                            imageVector = Icons.Filled.ContentPaste,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Text("Push Clipboard Now")
                    }
                }
            }
        }

        // File Drop Card
        item {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Text(
                        text = "File Drop",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Spacer(modifier = Modifier.height(4.dp))
                    Text(
                        text = "Stream encrypted 64 KiB chunks to all devices or a specific peer.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Spacer(modifier = Modifier.height(10.dp))

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        FilterChip(
                            selected = selectedTargetId == null,
                            onClick = { selectedTargetId = null },
                            label = { Text("All Devices") },
                        )
                        peers.forEach { peer ->
                            FilterChip(
                                selected = selectedTargetId == peer.deviceId,
                                onClick = { selectedTargetId = peer.deviceId },
                                label = { Text(peer.deviceName) },
                            )
                        }
                    }

                    Spacer(modifier = Modifier.height(10.dp))

                    FilledTonalButton(
                        onClick = { onPickFileToSend(selectedTargetId) },
                        enabled = connectionState is ConnectionState.Connected,
                        modifier = Modifier.fillMaxWidth(),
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
                        Spacer(modifier = Modifier.height(12.dp))
                        transfers.values.reversed().forEach { transfer ->
                            TransferProgressRow(transfer)
                            Spacer(modifier = Modifier.height(8.dp))
                        }
                    }
                }
            }
        }

        // Connected Peers Header
        item {
            Text(
                text = "Connected Devices (${peers.size})",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.primary,
            )
        }

        if (peers.isEmpty()) {
            item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        text = "No peers online yet. Start Bifrost on your Windows or Linux desktop and connect.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(16.dp),
                    )
                }
            }
        } else {
            items(peers, key = { it.deviceId }) { peer ->
                PeerCard(peer)
            }
        }

        // Activity Log
        if (logs.isNotEmpty()) {
            item {
                Text(
                    text = "Recent Activity",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        logs.takeLast(8).reversed().forEach { entry ->
                            Text(
                                text = "[${entry.timestamp}] ${entry.message}",
                                style = MaterialTheme.typography.labelSmall.copy(
                                    fontFamily = FontFamily.Monospace,
                                ),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }

        item { Spacer(modifier = Modifier.height(16.dp)) }
    }
}

@Composable
private fun PeerCard(peer: PeerInfo) {
    val platformIcon = when (peer.platform.lowercase()) {
        "windows" -> Icons.Filled.Computer
        "linux" -> Icons.Filled.Laptop
        else -> Icons.Filled.PhoneAndroid
    }

    Card(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = platformIcon,
                contentDescription = peer.platform,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(28.dp),
            )
            Spacer(modifier = Modifier.width(12.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = peer.deviceName,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                val transportBadge = peer.transportKind?.wireName?.uppercase()
                val rttBadge = peer.rttMs?.let { "${it}ms" }
                val metaParts = buildList {
                    add(peer.platform)
                    if (transportBadge != null) add(transportBadge)
                    if (rttBadge != null) add(rttBadge)
                    add(peer.clipboardMode.ifBlank { "ready" })
                    if (peer.syncPaused) add("Paused")
                }
                Text(
                    text = metaParts.joinToString(" • "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (peer.batteryPercent != null) {
                Surface(
                    shape = MaterialTheme.shapes.small,
                    color = MaterialTheme.colorScheme.secondaryContainer,
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            imageVector = if (peer.isCharging == true) {
                                Icons.Filled.BatteryChargingFull
                            } else {
                                Icons.Filled.BatteryStd
                            },
                            contentDescription = "Battery",
                            modifier = Modifier.size(14.dp),
                        )
                        Spacer(modifier = Modifier.width(3.dp))
                        Text(
                            text = "${peer.batteryPercent}%",
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun TransferProgressRow(transfer: TransferProgressState) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = "${if (transfer.direction == "sending") "↑" else "↓"} ${transfer.fileName}",
                style = MaterialTheme.typography.bodySmall,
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
                style = MaterialTheme.typography.labelSmall,
                color = if (transfer.error != null) {
                    MaterialTheme.colorScheme.error
                } else {
                    MaterialTheme.colorScheme.primary
                },
            )
        }
        Spacer(modifier = Modifier.height(4.dp))
        LinearProgressIndicator(
            progress = { transfer.progressFraction },
            modifier = Modifier.fillMaxWidth(),
        )
    }
}
