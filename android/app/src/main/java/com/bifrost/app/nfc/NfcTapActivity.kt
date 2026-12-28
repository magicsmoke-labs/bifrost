package com.bifrost.app.nfc

import android.app.Activity
import android.content.Intent
import android.nfc.NdefMessage
import android.nfc.NfcAdapter
import android.os.Build
import android.os.Bundle
import com.bifrost.app.service.BifrostRepository

/**
 * Transparent background-friendly activity invoked by Android whenever the user taps
 * a Bifrost NFC sticker (`bifrost://tap?...` or `bifrost://pair?data=...`).
 *
 * Works even when Bifrost is closed or another app is in the foreground: beams any staged
 * file/text or pushes the current clipboard to the tapped PC, vibrates, and finishes cleanly.
 */
class NfcTapActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        BifrostRepository.init(applicationContext)
        handleNfcIntent(intent)
        finish()
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        handleNfcIntent(intent)
        finish()
    }

    private fun handleNfcIntent(intent: Intent?) {
        if (intent == null) return

        // 1. Direct URI data (NDEF URI dispatch or deep link)
        val dataUri = intent.dataString
        if (!dataUri.isNullOrBlank() && NfcTapManager.onUriIntentDiscovered(applicationContext, dataUri)) {
            return
        }

        // 2. Raw NDEF message extras fallback
        if (intent.action == NfcAdapter.ACTION_NDEF_DISCOVERED) {
            val messages = getNdefMessages(intent)
            for (msg in messages) {
                for (record in msg.records) {
                    val uri = record.toUri()?.toString()
                    if (NfcTapManager.onUriIntentDiscovered(applicationContext, uri)) {
                        return
                    }
                }
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun getNdefMessages(intent: Intent): List<NdefMessage> {
        val raw = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayExtra(NfcAdapter.EXTRA_NDEF_MESSAGES, NdefMessage::class.java)
        } else {
            intent.getParcelableArrayExtra(NfcAdapter.EXTRA_NDEF_MESSAGES)
        } ?: return emptyList()
        return raw.mapNotNull { it as? NdefMessage }
    }
}
