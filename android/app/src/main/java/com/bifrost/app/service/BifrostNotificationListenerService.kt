package com.bifrost.app.service

import android.app.Notification
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import com.bifrost.app.protocol.PacketPayload
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap

/**
 * Event-driven Android notification mirror:
 * - Mirrors non-ongoing, non-summary user notifications to the Bifrost mesh (`notification_post`)
 * - Deduplicates unchanged updates
 * - Bi-directional dismissal (`onNotificationRemoved` -> `notification_dismiss` and remote
 *   `notification_dismiss` -> `cancelNotification(notifKey)`)
 */
class BifrostNotificationListenerService : NotificationListenerService() {
    companion object {
        private const val TAG = "BifrostNotifListener"

        @Volatile
        private var activeListener: WeakReference<BifrostNotificationListenerService>? = null

        fun dismissByKey(notifKey: String) {
            val svc = activeListener?.get() ?: return
            runCatching {
                svc.cancelNotification(notifKey)
            }.onFailure {
                Log.w(TAG, "Failed to cancel notification $notifKey: ${it.message}")
            }
        }
    }

    // Tracks notifKey -> content signature to suppress redundant re-posts.
    private val mirroredSignatures = ConcurrentHashMap<String, String>()

    override fun onListenerConnected() {
        super.onListenerConnected()
        activeListener = WeakReference(this)
        Log.i(TAG, "NotificationListenerService connected")
    }

    override fun onListenerDisconnected() {
        if (activeListener?.get() === this) {
            activeListener = null
        }
        mirroredSignatures.clear()
        super.onListenerDisconnected()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (sbn.packageName == packageName) return

        val notif = sbn.notification ?: return
        val flags = notif.flags
        val isOngoing = sbn.isOngoing ||
            (flags and Notification.FLAG_ONGOING_EVENT) != 0 ||
            (flags and Notification.FLAG_FOREGROUND_SERVICE) != 0
        val isGroupSummary = (flags and Notification.FLAG_GROUP_SUMMARY) != 0

        if (isOngoing || isGroupSummary) return

        val extras = notif.extras ?: return
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()?.trim().orEmpty()
        val bigText = extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()?.trim().orEmpty()
        val text = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()?.trim().orEmpty()
        val body = bigText.ifEmpty { text }

        if (title.isEmpty() && body.isEmpty()) return

        val signature = "$title\u0000$body"
        if (mirroredSignatures[sbn.key] == signature) {
            return
        }
        mirroredSignatures[sbn.key] = signature

        val appName = resolveAppName(sbn.packageName)
        val payload = PacketPayload.NotificationPost(
            notifKey = sbn.key,
            appPackage = sbn.packageName,
            appName = appName,
            title = title,
            body = body,
            postedAtMs = sbn.postTime,
            ongoing = false,
            dismissible = sbn.isClearable,
        )
        BifrostForegroundService.forwardNotificationPosted(payload)
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (mirroredSignatures.remove(sbn.key) != null) {
            BifrostForegroundService.forwardNotificationDismissed(sbn.key)
        }
    }

    private fun resolveAppName(pkg: String): String {
        return try {
            val ai = packageManager.getApplicationInfo(pkg, 0)
            packageManager.getApplicationLabel(ai).toString()
        } catch (_: Throwable) {
            pkg
        }
    }
}
