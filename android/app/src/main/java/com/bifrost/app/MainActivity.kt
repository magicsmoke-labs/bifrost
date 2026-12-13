package com.bifrost.app

import android.Manifest
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import com.bifrost.app.clipboard.ClipboardController
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ConnectionState
import com.bifrost.app.ui.BifrostApp
import com.bifrost.app.ui.theme.BifrostTheme

class MainActivity : ComponentActivity() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var pendingFileTargetDeviceId: String? = null

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val msg = if (granted) {
            "Notification permission granted"
        } else {
            "Notification permission denied"
        }
        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
    }

    private val filePickerLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            BifrostForegroundService.sendSharedFile(
                context = applicationContext,
                uri = uri,
                targetDeviceId = pendingFileTargetDeviceId,
            )
            Toast.makeText(this, "Sending file via Bifrost...", Toast.LENGTH_SHORT).show()
        }
        pendingFileTargetDeviceId = null
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        BifrostRepository.init(applicationContext)
        enableEdgeToEdge()

        setContent {
            BifrostTheme {
                BifrostApp(
                    onRequestNotificationPermission = {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            notificationPermissionLauncher.launch(
                                Manifest.permission.POST_NOTIFICATIONS
                            )
                        } else {
                            Toast.makeText(
                                this,
                                "Notifications already permitted on this Android version",
                                Toast.LENGTH_SHORT,
                            ).show()
                        }
                    },
                    onPickFileToSend = { targetDeviceId ->
                        pendingFileTargetDeviceId = targetDeviceId
                        filePickerLauncher.launch(arrayOf("*/*"))
                    },
                )
            }
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus &&
            BifrostRepository.connectionState.value is ConnectionState.Connected &&
            BifrostRepository.clipboardModeStatus.value.activeMode == ClipboardController.MODE_STANDARD_FALLBACK
        ) {
            // Android 10-15 allows clipboard read once the window receives input focus.
            mainHandler.postDelayed({
                BifrostForegroundService.captureClipboardNow(applicationContext)
            }, 150L)
        }
    }

    override fun onDestroy() {
        mainHandler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }
}
