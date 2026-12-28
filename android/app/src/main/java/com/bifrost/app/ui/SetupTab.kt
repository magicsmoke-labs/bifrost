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
import android.widget.Toast
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import com.bifrost.app.media.BifrostInputAccessibilityService
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ClipboardModePreference
import com.bifrost.app.shizuku.ShizukuHelper
import com.bifrost.app.ui.theme.Continuity
import com.bifrost.app.ui.theme.GlassCard
import com.bifrost.app.ui.theme.GlassPill
import com.bifrost.app.ui.theme.IconTile
import com.bifrost.app.ui.theme.SectionHeader
import com.bifrost.app.ui.theme.continuitySwitchColors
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
    val shizukuStatus by ShizukuHelper.status.collectAsState()

    val notifListenerGranted = isNotificationListenerEnabled(context)
    val batteryOptIgnored = isIgnoringBatteryOptimizations(context)
    val postNotifGranted = isPostNotificationsGranted(context)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Privilege & Mode Status Card
        SectionHeader("Clipboard Engine")
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.ContentPaste,
                        tint = Continuity.Teal,
                        size = 40.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Android 14/15+ Clipboard Engine",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Privilege probe & background capture backend",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }

                Spacer(modifier = Modifier.height(14.dp))

                StatusBadgeRow(
                    label = "Active Mode",
                    value = clipStatus.activeMode,
                    positive = clipStatus.activeMode != "standard_fallback",
                )
                HorizontalDivider(
                    color = Continuity.Hairline,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
                StatusBadgeRow(
                    label = "Shizuku (Non-Root)",
                    value = when {
                        shizukuStatus.ready && shizukuStatus.serviceBound -> "Active (ADB Shell)"
                        shizukuStatus.ready -> "Granted"
                        shizukuStatus.binderAlive -> "Needs Permission"
                        shizukuStatus.installed -> "Installed (Stopped)"
                        else -> "Not Installed"
                    },
                    positive = shizukuStatus.ready,
                )
                HorizontalDivider(
                    color = Continuity.Hairline,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
                StatusBadgeRow(
                    label = "Root (su) Access",
                    value = if (clipStatus.rootAvailable) "Detected" else "Not Detected",
                    positive = clipStatus.rootAvailable,
                )
                HorizontalDivider(
                    color = Continuity.Hairline,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
                StatusBadgeRow(
                    label = "LSPosed Hook",
                    value = if (clipStatus.lsposedActive) "Active" else "Inactive",
                    positive = clipStatus.lsposedActive,
                )

                Spacer(modifier = Modifier.height(14.dp))

                if (shizukuStatus.binderAlive && !shizukuStatus.permissionGranted) {
                    androidx.compose.material3.Button(
                        onClick = {
                            val ok = ShizukuHelper.requestPermission()
                            if (!ok) {
                                Toast.makeText(
                                    context,
                                    "Shizuku binder not ready — open Shizuku app and start via Wireless Debugging",
                                    Toast.LENGTH_SHORT,
                                ).show()
                            }
                        },
                        modifier = Modifier.fillMaxWidth().height(44.dp),
                        shape = RoundedCornerShape(50),
                        colors = androidx.compose.material3.ButtonDefaults.buttonColors(
                            containerColor = Continuity.Blue,
                            contentColor = Color.White,
                        ),
                    ) {
                        Text("Grant Shizuku Permission (No Root)")
                    }
                    Spacer(modifier = Modifier.height(8.dp))
                } else if (!shizukuStatus.ready) {
                    OutlinedButton(
                        onClick = {
                            val launch = context.packageManager.getLaunchIntentForPackage(
                                ShizukuHelper.SHIZUKU_PACKAGE
                            )
                            if (launch != null) {
                                context.startActivity(launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                            } else {
                                context.startActivity(
                                    Intent(
                                        Intent.ACTION_VIEW,
                                        Uri.parse("https://shizuku.rikka.app/"),
                                    ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                )
                            }
                        },
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(50),
                        border = BorderStroke(1.dp, Continuity.Blue.copy(alpha = 0.45f)),
                    ) {
                        Text(
                            text = if (shizukuStatus.installed) {
                                "Open Shizuku App (Start Wireless Debugging)"
                            } else {
                                "Install Shizuku (Zero-Root Privileged Mode)"
                            },
                            color = Continuity.Blue,
                        )
                    }
                    Spacer(modifier = Modifier.height(8.dp))
                }

                OutlinedButton(
                    onClick = {
                        ShizukuHelper.refreshStatus()
                        BifrostRepository.refreshPrivilegeProbe()
                        BifrostForegroundService.reloadClipboardMode(context)
                    },
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(50),
                    border = BorderStroke(1.dp, Continuity.HairlineStrong),
                ) {
                    Icon(
                        imageVector = Icons.Filled.Refresh,
                        contentDescription = null,
                        tint = Continuity.Teal,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(Modifier.width(8.dp))
                    Text("Re-check Shizuku, Root & LSPosed", color = Continuity.TextPrimary)
                }
            }
        }

        // Clipboard Mode Preference Selector
        SectionHeader("Sync Mode & Media")
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.Tune,
                        tint = Continuity.Blue,
                        size = 40.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Clipboard Sync Mode",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Desktop → Android always works in the background. Choose Android → Desktop capture:",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }
                Spacer(modifier = Modifier.height(12.dp))

                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    ClipboardModePreference.entries.forEach { pref ->
                        val selected = settings.clipboardModePref == pref
                        val rowBg by animateColorAsState(
                            if (selected) Continuity.Blue.copy(alpha = 0.13f) else Color.Black.copy(alpha = 0.18f),
                            tween(220),
                            label = "modeBg",
                        )
                        val rowBorder by animateColorAsState(
                            if (selected) Continuity.Blue.copy(alpha = 0.42f) else Continuity.Hairline,
                            tween(220),
                            label = "modeBorder",
                        )
                        val onSelect = {
                            scope.launch {
                                BifrostRepository.saveClipboardModePreference(context, pref)
                                BifrostForegroundService.reloadClipboardMode(context)
                            }
                            Unit
                        }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(14.dp))
                                .background(rowBg, RoundedCornerShape(14.dp))
                                .border(1.dp, rowBorder, RoundedCornerShape(14.dp))
                                .clickable(onClick = onSelect)
                                .padding(horizontal = 10.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(
                                selected = selected,
                                onClick = onSelect,
                                colors = RadioButtonDefaults.colors(
                                    selectedColor = Continuity.Blue,
                                    unselectedColor = Continuity.TextTertiary,
                                ),
                            )
                            Spacer(modifier = Modifier.width(6.dp))
                            Column {
                                Text(
                                    text = pref.label,
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    color = Continuity.TextPrimary,
                                )
                                Text(
                                    text = when (pref) {
                                        ClipboardModePreference.AUTO ->
                                            "Uses LSPosed -> Shizuku (no root!) -> Root su -> focus/Tile/Share fallback."
                                        ClipboardModePreference.SHIZUKU ->
                                            "Zero-root ADB Wireless Debugging Binder listener + shell remote input via Shizuku (0% idle CPU)."
                                        ClipboardModePreference.PRIVILEGED_ROOT ->
                                            "Event-driven root Binder listener via su + app_process (0% idle CPU)."
                                        ClipboardModePreference.STANDARD_FALLBACK ->
                                            "Zero privileges: pushes on app focus, Quick Settings Tile, Share Sheet, or notification tap."
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                    color = Continuity.TextSecondary,
                                )
                            }
                        }
                    }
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
                        Text(
                            text = "HyperOS / Screenshot Auto-Sync",
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = "Automatically push new Screenshots/ images to paired desktops (up to 16 MiB).",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                    Spacer(modifier = Modifier.width(12.dp))
                    Switch(
                        checked = settings.screenshotAutoSync,
                        onCheckedChange = { enabled ->
                            scope.launch {
                                BifrostRepository.saveScreenshotAutoSync(context, enabled)
                                BifrostForegroundService.reloadScreenshotObserver(context)
                            }
                        },
                        colors = continuitySwitchColors(Continuity.Green),
                    )
                }
            }
        }

        // Permissions & System Integration Card
        SectionHeader("Permissions & Background")
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconTile(
                        icon = Icons.Filled.Security,
                        tint = Continuity.Green,
                        size = 40.dp,
                    )
                    Spacer(Modifier.width(12.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Permissions & Battery Setup",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = "Keep HyperConnect sockets and mirroring active",
                            style = MaterialTheme.typography.bodySmall,
                            color = Continuity.TextSecondary,
                        )
                    }
                }

                HorizontalDivider(color = Continuity.Hairline)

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

                HorizontalDivider(color = Continuity.Hairline)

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

                HorizontalDivider(color = Continuity.Hairline)

                PermissionActionRow(
                    title = "Notification Permission (Android 13+)",
                    subtitle = "Required for persistent sync status & file arrival alerts",
                    granted = postNotifGranted,
                    actionLabel = "Grant Permission",
                    onClick = onRequestNotificationPermission,
                )

                HorizontalDivider(color = Continuity.Hairline)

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

        Spacer(modifier = Modifier.height(12.dp))
    }
}

@Composable
private fun StatusBadgeRow(label: String, value: String, positive: Boolean) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            color = Continuity.TextPrimary,
        )
        GlassPill(
            text = value,
            tint = if (positive) Continuity.Green else Continuity.TextSecondary,
            filled = positive,
        )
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
                fontWeight = FontWeight.SemiBold,
                color = Continuity.TextPrimary,
                modifier = Modifier.weight(1f),
            )
            Spacer(Modifier.width(8.dp))
            GlassPill(
                text = if (granted) "Granted" else "Setup Needed",
                tint = if (granted) Continuity.Green else Continuity.Amber,
                icon = if (granted) Icons.Filled.Check else null,
            )
        }
        Spacer(modifier = Modifier.height(4.dp))
        Text(
            text = subtitle,
            style = MaterialTheme.typography.bodySmall,
            color = Continuity.TextSecondary,
        )
        Spacer(modifier = Modifier.height(10.dp))
        OutlinedButton(
            onClick = onClick,
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(50),
            border = BorderStroke(
                1.dp,
                if (granted) Continuity.Hairline else Continuity.Blue.copy(alpha = 0.45f),
            ),
        ) {
            Text(
                text = actionLabel,
                color = if (granted) Continuity.TextSecondary else Continuity.Blue,
            )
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
