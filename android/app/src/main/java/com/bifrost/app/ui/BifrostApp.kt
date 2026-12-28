package com.bifrost.app.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ConnectionState
import com.bifrost.app.ui.theme.BifrostBackdrop
import com.bifrost.app.ui.theme.Continuity
import com.bifrost.app.ui.theme.StatusDot

private enum class BifrostTab(val label: String, val icon: ImageVector) {
    MESH("Mesh", Icons.Filled.Devices),
    PAIRING("Pairing", Icons.Filled.Hub),
    SETUP("Clipboard & Setup", Icons.Filled.Settings),
}

@Composable
fun BifrostApp(
    onRequestNotificationPermission: () -> Unit,
    onPickFileToSend: (targetDeviceId: String?) -> Unit,
    onPickFileForNfcTap: () -> Unit = {},
) {
    var selectedTabIndex by rememberSaveable { mutableIntStateOf(0) }
    val connectionState by BifrostRepository.connectionState.collectAsState()

    val badgeText = when (connectionState) {
        is ConnectionState.Connected -> "Connected"
        is ConnectionState.Connecting -> "Connecting"
        is ConnectionState.WaitingForNetwork -> "Offline"
        ConnectionState.Disconnected -> "Disconnected"
    }
    val statusColor = when (connectionState) {
        is ConnectionState.Connected -> Continuity.Green
        is ConnectionState.Connecting -> Continuity.Amber
        is ConnectionState.WaitingForNetwork, ConnectionState.Disconnected -> Continuity.Gray
    }
    val animatedStatus by animateColorAsState(statusColor, tween(450), label = "statusColor")

    BifrostBackdrop {
        Scaffold(
            containerColor = Color.Transparent,
            contentWindowInsets = WindowInsets(0, 0, 0, 0),
            topBar = {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .statusBarsPadding()
                        .padding(start = 20.dp, end = 16.dp, top = 10.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Bifrost",
                            style = MaterialTheme.typography.headlineMedium,
                            color = Continuity.TextPrimary,
                        )
                        Text(
                            text = "HyperConnect Mesh",
                            style = MaterialTheme.typography.labelMedium,
                            color = Continuity.TextTertiary,
                        )
                    }
                    Row(
                        modifier = Modifier
                            .background(Continuity.GlassFill, RoundedCornerShape(50))
                            .border(1.dp, Continuity.Hairline, RoundedCornerShape(50))
                            .padding(start = 6.dp, end = 12.dp, top = 4.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        StatusDot(
                            color = animatedStatus,
                            pulsing = connectionState is ConnectionState.Connected ||
                                connectionState is ConnectionState.Connecting,
                            size = 7.dp,
                        )
                        Text(
                            text = badgeText,
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            color = Continuity.TextPrimary,
                        )
                    }
                }
            },
            bottomBar = {
                GlassTabBar(
                    selectedIndex = selectedTabIndex,
                    onSelect = { selectedTabIndex = it },
                )
            },
        ) { innerPadding ->
            Box(modifier = Modifier.padding(innerPadding)) {
                AnimatedContent(
                    targetState = BifrostTab.entries[selectedTabIndex],
                    transitionSpec = {
                        (fadeIn(tween(260, delayMillis = 40)) +
                            scaleIn(initialScale = 0.985f, animationSpec = tween(320)))
                            .togetherWith(fadeOut(tween(140)))
                    },
                    label = "tabContent",
                ) { tab ->
                    when (tab) {
                        BifrostTab.MESH -> MeshTab(
                            onPickFileToSend = onPickFileToSend,
                            onPickFileForNfcTap = onPickFileForNfcTap,
                        )
                        BifrostTab.PAIRING -> PairingTab()
                        BifrostTab.SETUP -> SetupTab(
                            onRequestNotificationPermission = onRequestNotificationPermission,
                        )
                    }
                }
            }
        }
    }
}

/** Floating frosted-glass capsule tab bar (HyperOS / iOS style). */
@Composable
private fun GlassTabBar(
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .padding(horizontal = 20.dp, vertical = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(Color(0xE6131823), RoundedCornerShape(28.dp))
                .border(1.dp, Continuity.HairlineStrong, RoundedCornerShape(28.dp))
                .padding(6.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            BifrostTab.entries.forEachIndexed { idx, tab ->
                val selected = selectedIndex == idx
                val bg by animateColorAsState(
                    if (selected) Color.White.copy(alpha = 0.11f) else Color.Transparent,
                    spring(stiffness = Spring.StiffnessMediumLow),
                    label = "tabBg",
                )
                val fg by animateColorAsState(
                    if (selected) Continuity.Blue else Continuity.TextSecondary,
                    tween(220),
                    label = "tabFg",
                )
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .background(bg, RoundedCornerShape(22.dp))
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                            role = Role.Tab,
                            onClick = { onSelect(idx) },
                        )
                        .padding(vertical = 8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Icon(
                        imageVector = tab.icon,
                        contentDescription = tab.label,
                        tint = fg,
                        modifier = Modifier.size(22.dp),
                    )
                    Spacer(Modifier.height(3.dp))
                    Text(
                        text = tab.label,
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                        color = if (selected) Continuity.TextPrimary else Continuity.TextSecondary,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}
