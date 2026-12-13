package com.bifrost.app.clipboard

import android.app.Activity
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import com.bifrost.app.service.BifrostForegroundService

/**
 * Transparent 1px focus-trampoline Activity invoked by the Quick Settings Tile or
 * Foreground Notification action to read the Android 14/15 clipboard without root
 * and immediately finish().
 */
class ClipboardCaptureActivity : Activity() {
    private val handler = Handler(Looper.getMainLooper())
    private var captured = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Safety timeout so the transparent activity never lingers even if focus is blocked.
        handler.postDelayed({
            if (!isFinishing) {
                finish()
            }
        }, 1200L)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && !captured) {
            captured = true
            handler.postDelayed({
                val sent = BifrostForegroundService.captureClipboardNow(applicationContext)
                val msg = if (sent) "Clipboard pushed to Bifrost" else "Clipboard unchanged or empty"
                Toast.makeText(applicationContext, msg, Toast.LENGTH_SHORT).show()
                finish()
            }, 80L)
        }
    }

    override fun onDestroy() {
        handler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }
}
