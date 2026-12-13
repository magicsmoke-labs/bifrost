package com.bifrost.app.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ConnectionState

private enum class BifrostTab(val label: String, val icon: ImageVector) {
    MESH("Mesh", Icons.Filled.Devices),
    PAIRING("Pairing", Icons.Filled.Hub),
    SETUP("Clipboard & Setup", Icons.Filled.Settings),
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BifrostApp(
    onRequestNotificationPermission: () -> Unit,
    onPickFileToSend: (targetDeviceId: String?) -> Unit,
) {
    var selectedTabIndex by rememberSaveable { mutableIntStateOf(0) }
    val connectionState by BifrostRepository.connectionState.collectAsState()

    val badgeText = when (connectionState) {
        is ConnectionState.Connected -> "Connected"
        is ConnectionState.Connecting -> "Connecting"
        is ConnectionState.WaitingForNetwork -> "Offline"
        ConnectionState.Disconnected -> "Disconnected"
    }
    val badgeColor = when (connectionState) {
        is ConnectionState.Connected -> MaterialTheme.colorScheme.tertiaryContainer
        is ConnectionState.Connecting -> MaterialTheme.colorScheme.secondaryContainer
        is ConnectionState.WaitingForNetwork, ConnectionState.Disconnected ->
            MaterialTheme.colorScheme.surfaceVariant
    }
    val badgeContentColor = when (connectionState) {
        is ConnectionState.Connected -> MaterialTheme.colorScheme.onTertiaryContainer
        is ConnectionState.Connecting -> MaterialTheme.colorScheme.onSecondaryContainer
        is ConnectionState.WaitingForNetwork, ConnectionState.Disconnected ->
            MaterialTheme.colorScheme.onSurfaceVariant
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        text = "Bifrost",
                        fontWeight = FontWeight.Bold,
                    )
                },
                actions = {
                    Surface(
                        color = badgeColor,
                        contentColor = badgeContentColor,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.padding(end = 12.dp),
                    ) {
                        Text(
                            text = badgeText,
                            style = MaterialTheme.typography.labelMedium,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                        )
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = MaterialTheme.colorScheme.surface,
                ),
            )
        },
        bottomBar = {
            NavigationBar {
                BifrostTab.entries.forEachIndexed { idx, tab ->
                    NavigationBarItem(
                        selected = selectedTabIndex == idx,
                        onClick = { selectedTabIndex = idx },
                        icon = { Icon(tab.icon, contentDescription = tab.label) },
                        label = { Text(tab.label, maxLines = 1) },
                    )
                }
            }
        },
    ) { innerPadding ->
        Box(modifier = Modifier.padding(innerPadding)) {
            when (BifrostTab.entries[selectedTabIndex]) {
                BifrostTab.MESH -> MeshTab(onPickFileToSend = onPickFileToSend)
                BifrostTab.PAIRING -> PairingTab()
                BifrostTab.SETUP -> SetupTab(
                    onRequestNotificationPermission = onRequestNotificationPermission,
                )
            }
        }
    }
}
