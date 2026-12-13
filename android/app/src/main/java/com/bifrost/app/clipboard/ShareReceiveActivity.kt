package com.bifrost.app.clipboard

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import com.bifrost.app.service.BifrostForegroundService

/**
 * Handles Android Share Sheet (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`) to push text,
 * images, or arbitrary files directly into the Bifrost mesh.
 */
class ShareReceiveActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleShareIntent(intent)
        finish()
    }

    private fun handleShareIntent(intent: Intent?) {
        if (intent == null) return
        val action = intent.action ?: return
        val type = intent.type.orEmpty()

        when (action) {
            Intent.ACTION_SEND -> {
                val streamUri = getParcelableUri(intent, Intent.EXTRA_STREAM)
                val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)

                when {
                    type == "text/plain" && !sharedText.isNullOrEmpty() && streamUri == null -> {
                        BifrostForegroundService.pushSharedText(applicationContext, sharedText)
                        Toast.makeText(applicationContext, "Shared text sent to Bifrost", Toast.LENGTH_SHORT).show()
                    }
                    streamUri != null -> {
                        BifrostForegroundService.sendSharedFile(applicationContext, streamUri, null)
                        Toast.makeText(applicationContext, "Sending shared file via Bifrost...", Toast.LENGTH_SHORT).show()
                    }
                    !sharedText.isNullOrEmpty() -> {
                        BifrostForegroundService.pushSharedText(applicationContext, sharedText)
                        Toast.makeText(applicationContext, "Shared text sent to Bifrost", Toast.LENGTH_SHORT).show()
                    }
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = getParcelableUriList(intent, Intent.EXTRA_STREAM)
                if (uris.isNotEmpty()) {
                    uris.forEach { uri ->
                        BifrostForegroundService.sendSharedFile(applicationContext, uri, null)
                    }
                    Toast.makeText(
                        applicationContext,
                        "Sending ${uris.size} file(s) via Bifrost...",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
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

    @Suppress("DEPRECATION")
    private fun getParcelableUriList(intent: Intent, key: String): List<Uri> {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(key, Uri::class.java).orEmpty()
        } else {
            intent.getParcelableArrayListExtra<Uri>(key).orEmpty()
        }
    }
}
