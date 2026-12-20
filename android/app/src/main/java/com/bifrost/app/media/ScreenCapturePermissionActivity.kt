package com.bifrost.app.media

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionManager
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import com.bifrost.app.service.BifrostForegroundService

/**
 * Transparent trampoline activity that requests `MediaProjection` permission from the user
 * and forwards `(resultCode, data)` back to [BifrostForegroundService] so it can safely
 * upgrade its foreground service type to include `FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION`.
 */
class ScreenCapturePermissionActivity : ComponentActivity() {
    companion object {
        const val EXTRA_SESSION_ID = "extra_session_id"
        const val EXTRA_MAX_WIDTH = "extra_max_width"
        const val EXTRA_FPS = "extra_fps"
        const val EXTRA_QUALITY = "extra_quality"

        fun createIntent(
            context: Context,
            sessionId: String,
            maxWidth: Int,
            fps: Int,
            quality: Int,
        ): Intent = Intent(context, ScreenCapturePermissionActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
            putExtra(EXTRA_SESSION_ID, sessionId)
            putExtra(EXTRA_MAX_WIDTH, maxWidth)
            putExtra(EXTRA_FPS, fps)
            putExtra(EXTRA_QUALITY, quality)
        }
    }

    private var sessionId: String = ""
    private var maxWidth: Int = 1080
    private var fps: Int = 20
    private var quality: Int = 70

    private val captureLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK && result.data != null) {
            BifrostForegroundService.onMediaProjectionGranted(
                context = applicationContext,
                resultCode = result.resultCode,
                data = result.data!!,
                sessionId = sessionId,
                maxWidth = maxWidth,
                fps = fps,
                quality = quality,
            )
        } else {
            BifrostForegroundService.onMediaProjectionDenied(
                sessionId = sessionId,
                reason = "User denied screen capture permission",
            )
        }
        finish()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        sessionId = intent.getStringExtra(EXTRA_SESSION_ID).orEmpty()
        maxWidth = intent.getIntExtra(EXTRA_MAX_WIDTH, 1080)
        fps = intent.getIntExtra(EXTRA_FPS, 20)
        quality = intent.getIntExtra(EXTRA_QUALITY, 70)

        val projectionManager =
            getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
        captureLauncher.launch(projectionManager.createScreenCaptureIntent())
    }
}
