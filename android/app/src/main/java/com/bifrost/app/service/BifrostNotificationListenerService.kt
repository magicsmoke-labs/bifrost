package com.bifrost.app.service

import android.Manifest
import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Build
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.telephony.PhoneStateListener
import android.telephony.TelephonyCallback
import android.telephony.TelephonyManager
import android.util.Log
import androidx.core.content.ContextCompat
import com.bifrost.app.protocol.PacketPayload
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap

/**
 * Event-driven Android notification, media session, and call sync listener (Bifrost v2):
 * - Mirrors non-ongoing, non-summary user notifications (`notification_post` with `can_reply`)
 * - Executes inline `RemoteInput` quick replies (`notification_action`)
 * - Bi-directional notification dismissal (`notification_dismiss`)
 * - Monitors `MediaSessionManager.getActiveSessions` -> broadcasts `media_state` and executes
 *   incoming `media_command` (`TransportControls` / `AudioManager`)
 * - Detects incoming/active calls (`Notification.CATEGORY_CALL` + `TelephonyCallback`) ->
 *   broadcasts `call_state` and supports `mute_ring` / `decline` / `dismiss`
 */
class BifrostNotificationListenerService : NotificationListenerService() {
    private data class ReplyActionHandle(
        val pendingIntent: PendingIntent,
        val remoteInput: RemoteInput,
    )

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

        fun executeNotificationAction(notifKey: String, actionId: String, replyText: String?): Boolean {
            val svc = activeListener?.get() ?: return false
            return svc.performInlineReply(notifKey, actionId, replyText)
        }

        fun executeMediaCommand(command: String, volumePercent: Int?) {
            activeListener?.get()?.handleMediaCommand(command, volumePercent)
        }

        fun handleRemoteCallAction(callId: String, state: String) {
            activeListener?.get()?.performCallAction(callId, state)
        }
    }

    private val mirroredSignatures = ConcurrentHashMap<String, String>()
    private val replyActions = ConcurrentHashMap<String, ReplyActionHandle>()
    private val activeCallNotifKeys = ConcurrentHashMap<String, String>()

    private var mediaSessionManager: MediaSessionManager? = null
    private var activeMediaController: MediaController? = null
    private var telephonyManager: TelephonyManager? = null
    private var telephonyCallbackObj: Any? = null

    private val mediaControllerCallback = object : MediaController.Callback() {
        override fun onPlaybackStateChanged(state: PlaybackState?) {
            broadcastCurrentMediaState()
        }

        override fun onMetadataChanged(metadata: MediaMetadata?) {
            broadcastCurrentMediaState()
        }
    }

    private val sessionsChangedListener =
        MediaSessionManager.OnActiveSessionsChangedListener { controllers ->
            attachMediaController(controllers?.firstOrNull())
        }

    override fun onListenerConnected() {
        super.onListenerConnected()
        activeListener = WeakReference(this)
        Log.i(TAG, "NotificationListenerService connected")
        startMediaSessionMonitoring()
        startCallStateMonitoring()
    }

    override fun onListenerDisconnected() {
        if (activeListener?.get() === this) {
            activeListener = null
        }
        stopMediaSessionMonitoring()
        stopCallStateMonitoring()
        mirroredSignatures.clear()
        replyActions.clear()
        activeCallNotifKeys.clear()
        super.onListenerDisconnected()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (sbn.packageName == packageName) return

        val notif = sbn.notification ?: return
        val extras = notif.extras ?: return

        // Detect incoming / active call notifications (even when ongoing)
        if (notif.category == Notification.CATEGORY_CALL) {
            val callerName = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()?.trim().orEmpty()
            val callerSub = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()?.trim().orEmpty()
            activeCallNotifKeys[sbn.key] = callerName
            val callState = if (callerSub.contains("incoming", ignoreCase = true) ||
                callerSub.contains("ring", ignoreCase = true)
            ) {
                "ringing"
            } else {
                "active"
            }
            BifrostForegroundService.forwardCallState(
                PacketPayload.CallState(
                    callId = sbn.key,
                    state = callState,
                    callerName = callerName.ifBlank { "Incoming Call" },
                    callerNumber = callerSub,
                )
            )
            return
        }

        val flags = notif.flags
        val isOngoing = sbn.isOngoing ||
            (flags and Notification.FLAG_ONGOING_EVENT) != 0 ||
            (flags and Notification.FLAG_FOREGROUND_SERVICE) != 0
        val isGroupSummary = (flags and Notification.FLAG_GROUP_SUMMARY) != 0

        if (isOngoing || isGroupSummary) return

        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()?.trim().orEmpty()
        val bigText = extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()?.trim().orEmpty()
        val text = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()?.trim().orEmpty()
        val body = bigText.ifEmpty { text }

        if (title.isEmpty() && body.isEmpty()) return

        val replyHandle = findRemoteInputAction(notif)
        val canReply = replyHandle != null
        if (replyHandle != null) {
            replyActions[sbn.key] = replyHandle
        } else {
            replyActions.remove(sbn.key)
        }

        val signature = "$title\u0000$body\u0000$canReply"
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
            canReply = canReply,
        )
        BifrostForegroundService.forwardNotificationPosted(payload)
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        if (sbn == null) return
        val removedCaller = activeCallNotifKeys.remove(sbn.key)
        if (removedCaller != null) {
            BifrostForegroundService.forwardCallState(
                PacketPayload.CallState(
                    callId = sbn.key,
                    state = "ended",
                    callerName = removedCaller,
                    callerNumber = "",
                )
            )
        }
        replyActions.remove(sbn.key)
        if (mirroredSignatures.remove(sbn.key) != null) {
            BifrostForegroundService.forwardNotificationDismissed(sbn.key)
        }
    }

    private fun findRemoteInputAction(notif: Notification): ReplyActionHandle? {
        val actions = notif.actions ?: return null
        for (action in actions) {
            val inputs = action.remoteInputs ?: continue
            val firstInput = inputs.firstOrNull() ?: continue
            val pi = action.actionIntent ?: continue
            return ReplyActionHandle(pendingIntent = pi, remoteInput = firstInput)
        }
        return null
    }

    private fun performInlineReply(notifKey: String, actionId: String, replyText: String?): Boolean {
        if (actionId == "dismiss") {
            cancelNotification(notifKey)
            return true
        }
        val handle = replyActions[notifKey] ?: return false
        val text = replyText?.trim().orEmpty()
        if (text.isEmpty()) return false
        return try {
            val fillIn = Intent()
            val results = Bundle().apply {
                putCharSequence(handle.remoteInput.resultKey, text)
            }
            RemoteInput.addResultsToIntent(arrayOf(handle.remoteInput), fillIn, results)
            handle.pendingIntent.send(this, 0, fillIn)
            true
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to send inline reply for $notifKey: ${t.message}")
            false
        }
    }

    private fun startMediaSessionMonitoring() {
        runCatching {
            val msm = getSystemService(Context.MEDIA_SESSION_SERVICE) as? MediaSessionManager ?: return
            mediaSessionManager = msm
            val cn = ComponentName(this, BifrostNotificationListenerService::class.java)
            msm.addOnActiveSessionsChangedListener(sessionsChangedListener, cn)
            val sessions = msm.getActiveSessions(cn)
            attachMediaController(sessions.firstOrNull())
        }.onFailure {
            Log.w(TAG, "MediaSessionManager monitoring unavailable: ${it.message}")
        }
    }

    private fun stopMediaSessionMonitoring() {
        runCatching {
            activeMediaController?.unregisterCallback(mediaControllerCallback)
            activeMediaController = null
            mediaSessionManager?.removeOnActiveSessionsChangedListener(sessionsChangedListener)
            mediaSessionManager = null
        }
    }

    private fun attachMediaController(controller: MediaController?) {
        if (activeMediaController?.sessionToken == controller?.sessionToken) {
            return
        }
        runCatching { activeMediaController?.unregisterCallback(mediaControllerCallback) }
        activeMediaController = controller
        if (controller != null) {
            runCatching { controller.registerCallback(mediaControllerCallback) }
            broadcastCurrentMediaState()
        }
    }

    private fun broadcastCurrentMediaState() {
        val controller = activeMediaController ?: return
        val meta = controller.metadata
        val state = controller.playbackState
        val title = meta?.getString(MediaMetadata.METADATA_KEY_TITLE).orEmpty()
        val artist = meta?.getString(MediaMetadata.METADATA_KEY_ARTIST).orEmpty()
        val album = meta?.getString(MediaMetadata.METADATA_KEY_ALBUM).orEmpty()
        val isPlaying = state?.state == PlaybackState.STATE_PLAYING

        val audio = getSystemService(Context.AUDIO_SERVICE) as? AudioManager
        val volumePct = if (audio != null) {
            val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
            val cur = audio.getStreamVolume(AudioManager.STREAM_MUSIC)
            ((cur * 100) / max).coerceIn(0, 100)
        } else {
            null
        }

        BifrostForegroundService.forwardMediaState(
            PacketPayload.MediaState(
                title = title,
                artist = artist,
                album = album,
                isPlaying = isPlaying,
                volumePercent = volumePct,
            )
        )
    }

    private fun handleMediaCommand(command: String, volumePercent: Int?) {
        val audio = getSystemService(Context.AUDIO_SERVICE) as? AudioManager
        val controls = activeMediaController?.transportControls

        when (command) {
            "play" -> controls?.play()
            "pause" -> controls?.pause()
            "play_pause" -> {
                val playing = activeMediaController?.playbackState?.state == PlaybackState.STATE_PLAYING
                if (playing) controls?.pause() else controls?.play()
            }
            "next" -> controls?.skipToNext()
            "previous" -> controls?.skipToPrevious()
            "volume_up" -> audio?.adjustStreamVolume(
                AudioManager.STREAM_MUSIC,
                AudioManager.ADJUST_RAISE,
                AudioManager.FLAG_SHOW_UI,
            )
            "volume_down" -> audio?.adjustStreamVolume(
                AudioManager.STREAM_MUSIC,
                AudioManager.ADJUST_LOWER,
                AudioManager.FLAG_SHOW_UI,
            )
            "set_volume" -> {
                if (audio != null && volumePercent != null) {
                    val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
                    val target = ((volumePercent.coerceIn(0, 100) * max) / 100).coerceIn(0, max)
                    audio.setStreamVolume(AudioManager.STREAM_MUSIC, target, 0)
                }
            }
        }
        broadcastCurrentMediaState()
    }

    private fun startCallStateMonitoring() {
        val hasPerm = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.READ_PHONE_STATE,
        ) == PackageManager.PERMISSION_GRANTED
        if (!hasPerm) return

        runCatching {
            val tm = getSystemService(Context.TELEPHONY_SERVICE) as? TelephonyManager ?: return
            telephonyManager = tm
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                val cb = object : TelephonyCallback(), TelephonyCallback.CallStateListener {
                    override fun onCallStateChanged(state: Int) {
                        emitTelephonyCallState(state)
                    }
                }
                tm.registerTelephonyCallback(mainExecutor, cb)
                telephonyCallbackObj = cb
            } else {
                @Suppress("DEPRECATION")
                val listener = object : PhoneStateListener() {
                    @Deprecated("Deprecated in Java")
                    override fun onCallStateChanged(state: Int, phoneNumber: String?) {
                        emitTelephonyCallState(state, phoneNumber.orEmpty())
                    }
                }
                @Suppress("DEPRECATION")
                tm.listen(listener, PhoneStateListener.LISTEN_CALL_STATE)
                telephonyCallbackObj = listener
            }
        }.onFailure {
            Log.w(TAG, "Telephony call state monitoring unavailable: ${it.message}")
        }
    }

    private fun stopCallStateMonitoring() {
        val tm = telephonyManager ?: return
        val cb = telephonyCallbackObj ?: return
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && cb is TelephonyCallback) {
                tm.unregisterTelephonyCallback(cb)
            } else if (cb is PhoneStateListener) {
                @Suppress("DEPRECATION")
                tm.listen(cb, PhoneStateListener.LISTEN_NONE)
            }
        }
        telephonyCallbackObj = null
        telephonyManager = null
    }

    private fun emitTelephonyCallState(state: Int, number: String = "") {
        val mapped = when (state) {
            TelephonyManager.CALL_STATE_RINGING -> "ringing"
            TelephonyManager.CALL_STATE_OFFHOOK -> "active"
            else -> "ended"
        }
        BifrostForegroundService.forwardCallState(
            PacketPayload.CallState(
                callId = "telephony-active",
                state = mapped,
                callerName = if (mapped == "ringing") "Incoming Call" else "",
                callerNumber = number,
            )
        )
    }

    private fun performCallAction(callId: String, state: String) {
        when (state) {
            "mute_ring" -> {
                val audio = getSystemService(Context.AUDIO_SERVICE) as? AudioManager
                audio?.adjustStreamVolume(
                    AudioManager.STREAM_RING,
                    AudioManager.ADJUST_MUTE,
                    0,
                )
            }
            "dismiss", "decline" -> {
                if (activeCallNotifKeys.containsKey(callId)) {
                    runCatching { cancelNotification(callId) }
                }
            }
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
