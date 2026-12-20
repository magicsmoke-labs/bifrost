package com.bifrost.app.ui

import android.widget.Toast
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
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Save
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.Card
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import com.bifrost.app.crypto.BifrostCrypto
import com.bifrost.app.protocol.BifrostConstants
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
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
                    )
                    BifrostForegroundService.reconnect(context)
                    Toast.makeText(
                        context,
                        "Paired with ${qr.name} (${qr.urls.size} endpoint(s))",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            },
        )
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Button(
            onClick = { showQrScanner = true },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Icon(
                imageVector = Icons.Filled.QrCodeScanner,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(8.dp))
            Text("Scan Desktop QR")
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Text(
                    text = "Device Identity",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(modifier = Modifier.height(6.dp))
                Text(
                    text = "ID: ${settings.deviceId.ifBlank { "initializing..." }}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(modifier = Modifier.height(10.dp))
                OutlinedTextField(
                    value = deviceName,
                    onValueChange = { deviceName = it },
                    label = { Text("Device Name") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Text(
                    text = "Desktop Hub Endpoints (LAN & Tailscale)",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = "Explicit WebSocket URLs (zero mDNS spam). Bifrost fails over across LAN and Tailscale automatically.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(modifier = Modifier.height(10.dp))

                endpoints.forEachIndexed { idx, ep ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = ep,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { endpoints.removeAt(idx) }) {
                            Icon(
                                imageVector = Icons.Filled.Delete,
                                contentDescription = "Remove endpoint",
                            )
                        }
                    }
                }

                Spacer(modifier = Modifier.height(8.dp))

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedTextField(
                        value = newEndpoint,
                        onValueChange = { newEndpoint = it },
                        label = { Text("ws://ip:${BifrostConstants.DEFAULT_PORT}${BifrostConstants.WS_PATH}") },
                        singleLine = true,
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
                    ) {
                        Icon(Icons.Filled.Add, contentDescription = "Add endpoint")
                    }
                }
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Text(
                    text = "Shared Pairing Key (PSK)",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = "Must match the pairing_key configured on your Windows and Linux Bifrost daemons.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(modifier = Modifier.height(10.dp))

                OutlinedTextField(
                    value = pairingKey,
                    onValueChange = { pairingKey = it },
                    label = { Text("Pairing Key") },
                    singleLine = true,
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

                Spacer(modifier = Modifier.height(10.dp))

                OutlinedButton(
                    onClick = {
                        pairingKey = BifrostCrypto.generatePairingKeyHex()
                        showKey = true
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(
                        imageVector = Icons.Filled.Key,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                    Text("Generate 64-Hex Key")
                }
            }
        }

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
            modifier = Modifier.fillMaxWidth(),
        ) {
            Icon(
                imageVector = Icons.Filled.Save,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(8.dp))
            Text("Save & Reconnect")
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}
