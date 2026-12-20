package com.bifrost.app.ui

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Card
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import com.bifrost.app.media.BifrostInputAccessibilityService
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ClipboardModePreference
import kotlinx.coroutines.launch

@SuppressLint("BatteryLife")
@Composable
fun SetupTab(
    onRequestNotificationPermission: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val settings by BifrostRepository.settings.collectAsState()
    val clipStatus by BifrostRepository.clipboardModeStatus.collectAsState()

    val notifListenerGranted = isNotificationListenerEnabled(context)
    val batteryOptIgnored = isIgnoringBatteryOptimizations(context)
    val postNotifGranted = isPostNotificationsGranted(context)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        // Privilege & Mode Status Card
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Text(
                    text = "Android 14/15+ Clipboard Engine",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(modifier = Modifier.height(10.dp))

                StatusBadgeRow(
                    label = "Active Mode",
                    value = clipStatus.activeMode,
                    positive = clipStatus.activeMode != "standard_fallback",
                )
                Spacer(modifier = Modifier.height(6.dp))
                StatusBadgeRow(
                    label = "Root (su) Access",
                    value = if (clipStatus.rootAvailable) "Detected" else "Not Detected",
                    positive = clipStatus.rootAvailable,
                )
                Spacer(modifier = Modifier.height(6.dp))
                StatusBadgeRow(
                    label = "LSPosed Hook",
                    value = if (clipStatus.lsposedActive) "Active" else "Inactive",
                    positive = clipStatus.lsposedActive,
                )

                Spacer(modifier = Modifier.height(10.dp))

                OutlinedButton(
                    onClick = {
                        BifrostRepository.refreshPrivilegeProbe()
                        BifrostForegroundService.reloadClipboardMode(context)
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text("Re-check Root & LSPosed Status")
                }
            }
        }

        // Clipboard Mode Preference Selector
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Text(
                    text = "Clipboard Sync Mode",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = "Desktop -> Android clipboard always works instantly in the background. Choose how Android -> Desktop capture runs:",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(modifier = Modifier.height(8.dp))

                ClipboardModePreference.entries.forEach { pref ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable {
                                scope.launch {
                                    BifrostRepository.saveClipboardModePreference(context, pref)
                                    BifrostForegroundService.reloadClipboardMode(context)
                                }
                            }
                            .padding(vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(
                            selected = settings.clipboardModePref == pref,
                            onClick = {
                                scope.launch {
                                    BifrostRepository.saveClipboardModePreference(context, pref)
                                    BifrostForegroundService.reloadClipboardMode(context)
                                }
                            },
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Column {
                            Text(
                                text = pref.label,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                            )
                            Text(
                                text = when (pref) {
                                    ClipboardModePreference.AUTO ->
                                        "Uses LSPosed if active, else root app_process Binder daemon, else focus/Tile/Share fallback."
                                    ClipboardModePreference.PRIVILEGED_ROOT ->
                                        "Event-driven root Binder listener via su + app_process (0% idle CPU)."
                                    ClipboardModePreference.STANDARD_FALLBACK ->
                                        "Zero root: pushes on app focus, Quick Settings Tile, Share Sheet, or notification tap."
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
                HorizontalDivider()

                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 8.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "HyperOS / Screenshot Auto-Sync",
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                        )
                        Text(
                            text = "Automatically push new Screenshots/ images to paired desktops (up to 16 MiB).",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Spacer(modifier = Modifier.width(8.dp))
                    Switch(
                        checked = settings.screenshotAutoSync,
                        onCheckedChange = { enabled ->
                            scope.launch {
                                BifrostRepository.saveScreenshotAutoSync(context, enabled)
                                BifrostForegroundService.reloadScreenshotObserver(context)
                            }
                        },
                    )
                }
            }
        }

        // Permissions & System Integration Card
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Permissions & Battery Setup",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )

                PermissionActionRow(
                    title = "Notification Mirroring",
                    subtitle = "Mirror phone notifications & sync dismissals with desktops",
                    granted = notifListenerGranted,
                    actionLabel = "Open Listener Settings",
                    onClick = {
                        context.startActivity(
                            Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)
                                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        )
                    },
                )

                HorizontalDivider()

                PermissionActionRow(
                    title = "Unrestricted Background Sync",
                    subtitle = "Exempt Bifrost from Doze killing the persistent mesh socket",
                    granted = batteryOptIgnored,
                    actionLabel = "Ignore Battery Optimizations",
                    onClick = {
                        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
                            data = Uri.parse("package:${context.packageName}")
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        runCatching { context.startActivity(intent) }.onFailure {
                            context.startActivity(
                                Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            )
                        }
                    },
                )

                HorizontalDivider()

                PermissionActionRow(
                    title = "Notification Permission (Android 13+)",
                    subtitle = "Required for persistent sync status & file arrival alerts",
                    granted = postNotifGranted,
                    actionLabel = "Grant Permission",
                    onClick = onRequestNotificationPermission,
                )

                HorizontalDivider()

                PermissionActionRow(
                    title = "Remote Input Accessibility Service",
                    subtitle = "Optional non-root touch/scroll/nav control during Screen Mirroring",
                    granted = BifrostInputAccessibilityService.isConnected(),
                    actionLabel = "Open Accessibility Settings",
                    onClick = {
                        context.startActivity(
                            Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
                                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        )
                    },
                )
            }
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}

@Composable
private fun StatusBadgeRow(label: String, value: String, positive: Boolean) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text = label, style = MaterialTheme.typography.bodyMedium)
        Surface(
            shape = MaterialTheme.shapes.small,
            color = if (positive) {
                MaterialTheme.colorScheme.tertiaryContainer
            } else {
                MaterialTheme.colorScheme.surfaceVariant
            },
        ) {
            Text(
                text = value,
                style = MaterialTheme.typography.labelMedium,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            )
        }
    }
}

@Composable
private fun PermissionActionRow(
    title: String,
    subtitle: String,
    granted: Boolean,
    actionLabel: String,
    onClick: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
            )
            Surface(
                shape = MaterialTheme.shapes.small,
                color = if (granted) {
                    MaterialTheme.colorScheme.tertiaryContainer
                } else {
                    MaterialTheme.colorScheme.secondaryContainer
                },
            ) {
                Text(
                    text = if (granted) "Granted" else "Setup Needed",
                    style = MaterialTheme.typography.labelSmall,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                )
            }
        }
        Spacer(modifier = Modifier.height(2.dp))
        Text(
            text = subtitle,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(modifier = Modifier.height(8.dp))
        OutlinedButton(
            onClick = onClick,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(actionLabel)
        }
    }
}

private fun isNotificationListenerEnabled(context: Context): Boolean {
    return NotificationManagerCompat.getEnabledListenerPackages(context)
        .contains(context.packageName)
}

private fun isIgnoringBatteryOptimizations(context: Context): Boolean {
    val pm = context.getSystemService(Context.POWER_SERVICE) as PowerManager
    return pm.isIgnoringBatteryOptimizations(context.packageName)
}

private fun isPostNotificationsGranted(context: Context): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
    } else {
        true
    }
}
