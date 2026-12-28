package com.bifrost.app

import android.Manifest
import android.nfc.NfcAdapter
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.lifecycleScope
import com.bifrost.app.clipboard.ClipboardController
import com.bifrost.app.nfc.NfcTapManager
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import com.bifrost.app.service.ConnectionState
import com.bifrost.app.shizuku.ShizukuHelper
import com.bifrost.app.ui.BifrostApp
import com.bifrost.app.ui.theme.BifrostTheme
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var pendingFileTargetDeviceId: String? = null
    private var nfcAdapter: NfcAdapter? = null
    private var isActivityResumed: Boolean = false
    private var readerModeEnabled: Boolean = false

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

    private val nfcStageFilePickerLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            NfcTapManager.stageFile(applicationContext, uri)
            Toast.makeText(
                this,
                "File armed — tap your PC NFC sticker or another Bifrost phone!",
                Toast.LENGTH_LONG,
            ).show()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        BifrostRepository.init(applicationContext)
        ShizukuHelper.init(applicationContext)
        nfcAdapter = runCatching { NfcAdapter.getDefaultAdapter(this) }.getOrNull()
        enableEdgeToEdge()

        lifecycleScope.launch {
            NfcTapManager.readerActive.collect { active ->
                updateNfcReaderMode(active && isActivityResumed)
            }
        }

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
                    onPickFileForNfcTap = {
                        nfcStageFilePickerLauncher.launch(arrayOf("*/*"))
                    },
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        isActivityResumed = true
        ShizukuHelper.refreshStatus()
        updateNfcReaderMode(NfcTapManager.readerActive.value)
    }

    override fun onPause() {
        isActivityResumed = false
        updateNfcReaderMode(false)
        super.onPause()
    }

    private fun updateNfcReaderMode(shouldEnable: Boolean) {
        val adapter = nfcAdapter ?: return
        if (shouldEnable == readerModeEnabled) return
        if (shouldEnable) {
            runCatching {
                adapter.enableReaderMode(
                    this,
                    { tag -> NfcTapManager.onTagDiscovered(applicationContext, tag) },
                    NfcAdapter.FLAG_READER_NFC_A or
                        NfcAdapter.FLAG_READER_NFC_B or
                        NfcAdapter.FLAG_READER_NFC_F or
                        NfcAdapter.FLAG_READER_NFC_V or
                        NfcAdapter.FLAG_READER_NO_PLATFORM_SOUNDS,
                    null,
                )
                readerModeEnabled = true
            }
        } else {
            runCatching {
                adapter.disableReaderMode(this)
            }
            readerModeEnabled = false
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
        updateNfcReaderMode(false)
        mainHandler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }
}
