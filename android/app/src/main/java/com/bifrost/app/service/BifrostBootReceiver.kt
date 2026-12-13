package com.bifrost.app.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

class BifrostBootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val pendingResult = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val settings = BifrostRepository.loadSettings(context)
                if (settings.serviceEnabled &&
                    settings.endpoints.isNotEmpty() &&
                    settings.pairingKey.isNotBlank()
                ) {
                    BifrostForegroundService.startService(context)
                }
            } finally {
                pendingResult.finish()
            }
        }
    }
}
