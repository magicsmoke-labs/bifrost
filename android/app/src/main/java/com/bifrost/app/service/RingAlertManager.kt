package com.bifrost.app.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.Ringtone
import android.media.RingtoneManager
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.util.Log
import androidx.core.app.NotificationCompat
import com.bifrost.app.R

/**
 * Find My Device alert manager:
 * Plays loud alarm tone on `STREAM_ALARM` + repeating vibration pattern and posts a
 * high-priority notification with a "Stop Ringing" action until stopped by user or remote peer.
 */
class RingAlertManager(private val context: Context) {
    companion object {
        private const val TAG = "RingAlertManager"
        private const val CHANNEL_RING = "bifrost_find_device"
        private const val NOTIF_ID_RING = 9478
    }

    private val notificationManager =
        context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    private val lock = Any()
    private var ringtone: Ringtone? = null

    @Volatile
    var isRinging: Boolean = false
        private set

    fun startRinging(reason: String = "Find My Device") {
        synchronized(lock) {
            if (isRinging) return
            isRinging = true
            ensureChannel()

            runCatching {
                val uri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
                    ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)
                val rt = RingtoneManager.getRingtone(context, uri)
                rt?.audioAttributes = AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ALARM)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build()
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    rt?.isLooping = true
                }
                rt?.play()
                ringtone = rt
            }.onFailure {
                Log.w(TAG, "Unable to play alarm ringtone: ${it.message}")
            }

            runCatching {
                val vibrator = resolveVibrator()
                val pattern = longArrayOf(0, 600, 400, 600, 400)
                vibrator?.vibrate(VibrationEffect.createWaveform(pattern, 0))
            }.onFailure {
                Log.w(TAG, "Unable to start vibration: ${it.message}")
            }

            showRingNotification(reason)
        }
    }

    fun stopRinging() {
        synchronized(lock) {
            if (!isRinging) return
            isRinging = false
            runCatching { ringtone?.stop() }
            ringtone = null
            runCatching { resolveVibrator()?.cancel() }
            runCatching { notificationManager.cancel(NOTIF_ID_RING) }
        }
    }

    private fun resolveVibrator(): Vibrator? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val vm = context.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager
            vm?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            context.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
        }
    }

    private fun ensureChannel() {
        val ch = NotificationChannel(
            CHANNEL_RING,
            "Bifrost Find My Device",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "Loud alert triggered by Find My Device from a paired desktop"
        }
        notificationManager.createNotificationChannel(ch)
    }

    private fun showRingNotification(reason: String) {
        val stopIntent = Intent(context, BifrostForegroundService::class.java).apply {
            action = BifrostForegroundService.ACTION_STOP_RING
        }
        val stopPending = PendingIntent.getService(
            context,
            99,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notif = NotificationCompat.Builder(context, CHANNEL_RING)
            .setSmallIcon(R.drawable.ic_bifrost_notification)
            .setContentTitle("Bifrost: Find My Device")
            .setContentText(reason.ifBlank { "Ringing device..." })
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setOngoing(true)
            .addAction(0, "Stop Ringing", stopPending)
            .build()

        runCatching { notificationManager.notify(NOTIF_ID_RING, notif) }
    }
}
