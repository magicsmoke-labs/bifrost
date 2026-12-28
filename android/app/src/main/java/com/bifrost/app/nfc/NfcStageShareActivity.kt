package com.bifrost.app.nfc

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import com.bifrost.app.MainActivity

/**
 * Android Share Sheet target ("Bifrost NFC Tap-to-Send"):
 * Lets the user share any photo, file, or URL from any app, arming it for NFC Tap-to-Send
 * so simply tapping their PC's NFC sticker or another Bifrost phone beams it immediately!
 */
class NfcStageShareActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        stageFromIntent(intent)
        finish()
    }

    private fun stageFromIntent(intent: Intent?) {
        if (intent == null || intent.action != Intent.ACTION_SEND) return
        val streamUri = getParcelableUri(intent, Intent.EXTRA_STREAM)
        val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)

        when {
            streamUri != null -> {
                NfcTapManager.stageFile(applicationContext, streamUri)
                Toast.makeText(
                    applicationContext,
                    "Armed for NFC Tap-to-Send — tap your PC's NFC sticker or another phone!",
                    Toast.LENGTH_LONG,
                ).show()
                startActivity(
                    Intent(this, MainActivity::class.java).apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                    }
                )
            }
            !sharedText.isNullOrBlank() -> {
                NfcTapManager.stageText(sharedText)
                Toast.makeText(
                    applicationContext,
                    "Text armed for NFC Tap-to-Send — tap your PC's NFC sticker!",
                    Toast.LENGTH_LONG,
                ).show()
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun getParcelableUri(intent: Intent, key: String): Uri? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(key, Uri::class.java)
        } else {
            intent.getParcelableExtra(key)
        }
    }
}
