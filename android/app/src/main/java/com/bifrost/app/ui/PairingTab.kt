package com.bifrost.app.ui

import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Fingerprint
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Save
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.ui.theme.Continuity
import com.bifrost.app.ui.theme.GlassCard
import com.bifrost.app.ui.theme.GlassPill
import com.bifrost.app.ui.theme.IconTile
import com.bifrost.app.ui.theme.SectionHeader
import com.bifrost.app.ui.theme.continuityTextFieldColors
import kotlinx.coroutines.launch

@Composable
fun PairingTab() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val settings by BifrostRepository.settings.collectAsState()

    var deviceName by remember { mutableStateOf(settings.deviceName) }
    var pairingKey by remember { mutableStateOf(settings.pairingKey) }
    var newEndpoint by remember { mutableStateOf("") }
    var showKey by remember { mutableStateOf(false) }
    var showQrScanner by remember { mutableStateOf(false) }
    val endpoints = remember { mutableStateListOf<String>() }

    LaunchedEffect(settings.deviceId) {
        deviceName = settings.deviceName
        pairingKey = settings.pairingKey
        endpoints.clear()
        endpoints.addAll(settings.endpoints)
    }

    if (showQrScanner) {
        QrScannerDialog(
            onDismiss = { showQrScanner = false },
            onPayloadScanned = { qr ->
                showQrScanner = false
                pairingKey = qr.psk
                endpoints.clear()
                endpoints.addAll(qr.urls.distinct())
                scope.launch {
                    BifrostRepository.savePairingSettings(
                        context = context,
                        deviceName = deviceName,
                        endpoints = endpoints.toList(),
                        pairingKey = pairingKey,
                        wifiDirect = qr.wifiDirect,
                    )
                    BifrostForegroundService.reconnect(context)
                    val wfdSuffix = if (qr.wifiDirect != null) " + Wi-Fi Direct" else ""
                    Toast.makeText(
                        context,
                        "Paired with ${qr.name} (${qr.urls.size} endpoint(s)$wfdSuffix)",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            },
        )
    }

    val fieldColors = continuityTextFieldColors()
    val fieldShape = RoundedCornerShape(14.dp)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Quick QR Pairing Hero Card
        GlassCard(
            modifier = Modifier.fillMaxWidth(),
            borderColor = Continuity.Blue.copy(alpha = 0.28f),
        ) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.QrCodeScanner,
                        tint = Continuity.Blue,
                        size = 44.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Instant QR Pairing",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Scan the QR code in Bifrost Desktop → Settings & QR to import endpoints and PSK.",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }
                Spacer(modifier = Modifier.height(14.dp))
                Button(
                    onClick = { showQrScanner = true },
                    modifier = Modifier.fillMaxWidth().height(46.dp),
                    shape = RoundedCornerShape(50),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Continuity.Blue,
                        contentColor = Color.White,
                    ),
                ) {
                    Icon(
                        imageVector = Icons.Filled.QrCodeScanner,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                    Text("Scan Desktop QR")
                }
            }
        }

        SectionHeader("Device Identity")
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.Fingerprint,
                        tint = Continuity.Teal,
                        size = 38.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Device Identity",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "ID: ${settings.deviceId.ifBlank { "initializing..." }}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = Continuity.TextTertiary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Spacer(modifier = Modifier.height(14.dp))
                OutlinedTextField(
                    value = deviceName,
                    onValueChange = { deviceName = it },
                    label = { Text("Device Name") },
                    singleLine = true,
                    shape = fieldShape,
                    colors = fieldColors,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        SectionHeader("Desktop Hub Endpoints")
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.Hub,
                        tint = Continuity.Green,
                        size = 38.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "LAN & Tailscale Endpoints",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Explicit WebSocket URLs (zero mDNS spam). Bifrost fails over automatically.",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }
                Spacer(modifier = Modifier.height(12.dp))

                if (endpoints.isEmpty()) {
                    Text(
                        text = "No endpoints configured yet.",
                        style = MaterialTheme.typography.bodySmall,
                        color = Continuity.TextTertiary,
                        modifier = Modifier.padding(vertical = 4.dp),
                    )
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        endpoints.forEachIndexed { idx, ep ->
                            val (tag, tagTint) = classifyEndpointBadge(ep)
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(Color.Black.copy(alpha = 0.22f), RoundedCornerShape(12.dp))
                                    .border(1.dp, Continuity.Hairline, RoundedCornerShape(12.dp))
                                    .padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                GlassPill(text = tag, tint = tagTint)
                                Spacer(Modifier.width(8.dp))
                                Text(
                                    text = ep,
                                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                    color = Continuity.TextPrimary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                IconButton(
                                    onClick = { endpoints.removeAt(idx) },
                                    modifier = Modifier.size(36.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Filled.Delete,
                                        contentDescription = "Remove endpoint",
                                        tint = Continuity.Red.copy(alpha = 0.85f),
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        }
                    }
                }

                Spacer(modifier = Modifier.height(12.dp))

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedTextField(
                        value = newEndpoint,
                        onValueChange = { newEndpoint = it },
                        label = { Text("ws://ip:${BifrostConstants.DEFAULT_PORT}${BifrostConstants.WS_PATH}") },
                        singleLine = true,
                        shape = fieldShape,
                        colors = fieldColors,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                    IconButton(
                        onClick = {
                            val trimmed = newEndpoint.trim()
                            if (trimmed.startsWith("ws://") || trimmed.startsWith("wss://")) {
                                if (!endpoints.contains(trimmed)) {
                                    endpoints.add(trimmed)
                                }
                                newEndpoint = ""
                            } else {
                                Toast.makeText(
                                    context,
                                    "Endpoint must start with ws:// or wss://",
                                    Toast.LENGTH_SHORT,
                                ).show()
                            }
                        },
                        modifier = Modifier
                            .size(46.dp)
                            .background(Continuity.Blue.copy(alpha = 0.18f), CircleShape)
                            .border(1.dp, Continuity.Blue.copy(alpha = 0.4f), CircleShape),
                    ) {
                        Icon(
                            Icons.Filled.Add,
                            contentDescription = "Add endpoint",
                            tint = Continuity.Blue,
                        )
                    }
                }
            }
        }

        SectionHeader("Shared Pairing Key")
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.Key,
                        tint = Continuity.Violet,
                        size = 38.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Shared Pairing Key (PSK)",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Must match pairing_key on your Windows and Linux Bifrost daemons.",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }
                Spacer(modifier = Modifier.height(14.dp))

                OutlinedTextField(
                    value = pairingKey,
                    onValueChange = { pairingKey = it },
                    label = { Text("Pairing Key") },
                    singleLine = true,
                    shape = fieldShape,
                    colors = fieldColors,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    visualTransformation = if (showKey) {
                        VisualTransformation.None
                    } else {
                        PasswordVisualTransformation()
                    },
                    trailingIcon = {
                        IconButton(onClick = { showKey = !showKey }) {
                            Icon(
                                imageVector = if (showKey) Icons.Filled.VisibilityOff else Icons.Filled.Visibility,
                                contentDescription = "Toggle visibility",
                            )
                        }
                    },
                    modifier = Modifier.fillMaxWidth(),
                )

                Spacer(modifier = Modifier.height(12.dp))

                OutlinedButton(
                    onClick = {
                        pairingKey = BifrostCrypto.generatePairingKeyHex()
                        showKey = true
                    },
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(50),
                    border = BorderStroke(1.dp, Continuity.HairlineStrong),
                ) {
                    Icon(
                        imageVector = Icons.Filled.Key,
                        contentDescription = null,
                        tint = Continuity.Violet,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                    Text("Generate 64-Hex Key", color = Continuity.TextPrimary)
                }
            }
        }

        Spacer(modifier = Modifier.height(2.dp))

        Button(
            onClick = {
                val pending = newEndpoint.trim()
                if ((pending.startsWith("ws://") || pending.startsWith("wss://")) &&
                    !endpoints.contains(pending)
                ) {
                    endpoints.add(pending)
                    newEndpoint = ""
                }
                val finalEndpoints = endpoints.toList()
                scope.launch {
                    BifrostRepository.savePairingSettings(
                        context = context,
                        deviceName = deviceName,
                        endpoints = finalEndpoints,
                        pairingKey = pairingKey,
                    )
                    if (finalEndpoints.isNotEmpty() && pairingKey.isNotBlank()) {
                        BifrostForegroundService.reconnect(context)
                        Toast.makeText(context, "Saved & reconnecting...", Toast.LENGTH_SHORT).show()
                    } else {
                        Toast.makeText(context, "Settings saved", Toast.LENGTH_SHORT).show()
                    }
                }
            },
            modifier = Modifier.fillMaxWidth().height(48.dp),
            shape = RoundedCornerShape(50),
            colors = ButtonDefaults.buttonColors(
                containerColor = Continuity.Blue,
                contentColor = Color.White,
            ),
        ) {
            Icon(
                imageVector = Icons.Filled.Save,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(8.dp))
            Text("Save & Reconnect")
        }

        Spacer(modifier = Modifier.height(12.dp))
    }
}

private fun classifyEndpointBadge(url: String): Pair<String, Color> {
    val host = url.substringAfter("://", url).substringBefore("/").substringBefore(":")
    return when {
        host.startsWith("100.") || host.endsWith(".ts.net") -> "TS" to Continuity.Violet
        host.startsWith("192.168.137.") || host.startsWith("192.168.49.") || host.startsWith("192.168.173.") ->
            "WFD" to Continuity.Teal
        host.startsWith("192.168.") || host.startsWith("10.") || host.startsWith("172.") ||
            host == "localhost" || host == "127.0.0.1" -> "LAN" to Continuity.Green
        else -> "WAN" to Continuity.Amber
    }
}
