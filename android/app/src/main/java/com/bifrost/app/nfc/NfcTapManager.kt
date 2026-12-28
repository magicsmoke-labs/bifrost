package com.bifrost.app.nfc

import android.content.Context
import android.net.Uri
import android.nfc.NdefMessage
import android.nfc.NdefRecord
import android.nfc.NfcAdapter
import android.nfc.Tag
import android.nfc.tech.IsoDep
import android.nfc.tech.Ndef
import android.nfc.tech.NdefFormatable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.provider.OpenableColumns
import android.util.Log
import android.widget.Toast
import com.bifrost.app.service.BifrostForegroundService
import com.bifrost.app.service.BifrostRepository
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream

sealed interface NfcStagedItem {
    val label: String

    data class StagedFile(val uri: Uri, val fileName: String) : NfcStagedItem {
        override val label: String get() = "File: $fileName"
    }

    data class StagedText(val text: String) : NfcStagedItem {
        override val label: String
            get() = "Text: ${text.take(40)}${if (text.length > 40) "…" else ""}"
    }

    data object StagedClipboard : NfcStagedItem {
        override val label: String get() = "Current Clipboard"
    }
}

data class NfcWriteRequest(
    val peerDeviceId: String,
    val peerName: String,
    val compactUri: String,
    val fullPairingUri: String? = null,
)

enum class NfcHardwareStatus {
    UNAVAILABLE,
    DISABLED,
    READY,
}

/**
 * Central coordinator for Bifrost NFC Tap-to-Send:
 * - Stages files, text, or clipboard for instant tap-to-send
 * - Writes PC NFC stickers (`NTAG213`/`215`/`216`) with compact or full pairing NDEF URI records
 * - Handles incoming passive NDEF sticker taps AND phone-to-phone HCE (`IsoDep`) taps
 */
object NfcTapManager {
    private const val TAG = "BifrostNFC"

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val mainHandler = Handler(Looper.getMainLooper())

    private val _stagedItem = MutableStateFlow<NfcStagedItem?>(null)
    val stagedItem: StateFlow<NfcStagedItem?> = _stagedItem.asStateFlow()

    private val _writeRequest = MutableStateFlow<NfcWriteRequest?>(null)
    val writeRequest: StateFlow<NfcWriteRequest?> = _writeRequest.asStateFlow()

    private val _readerActive = MutableStateFlow(false)
    val readerActive: StateFlow<Boolean> = _readerActive.asStateFlow()

    private val _lastTapFeedback = MutableStateFlow<String?>(null)
    val lastTapFeedback: StateFlow<String?> = _lastTapFeedback.asStateFlow()

    fun hardwareStatus(context: Context): NfcHardwareStatus {
        val adapter = runCatching { NfcAdapter.getDefaultAdapter(context) }.getOrNull()
            ?: return NfcHardwareStatus.UNAVAILABLE
        return if (adapter.isEnabled) NfcHardwareStatus.READY else NfcHardwareStatus.DISABLED
    }

    fun stageFile(context: Context, uri: Uri) {
        val name = resolveDisplayName(context, uri)
        _writeRequest.value = null
        _stagedItem.value = NfcStagedItem.StagedFile(uri, name)
        _lastTapFeedback.value = "Armed '$name' — tap a PC NFC tag or another Bifrost phone"
        BifrostRepository.addLog("NFC Tap-to-Send armed: $name")
        BifrostRepository.flushDebugE2eStateIfDebug()
    }

    fun stageText(text: String) {
        if (text.isBlank()) return
        _writeRequest.value = null
        _stagedItem.value = NfcStagedItem.StagedText(text)
        _lastTapFeedback.value = "Armed text — tap a PC NFC tag or another Bifrost phone"
        BifrostRepository.addLog("NFC Tap-to-Send armed: text (${text.length} chars)")
        BifrostRepository.flushDebugE2eStateIfDebug()
    }

    fun stageCurrentClipboard() {
        _writeRequest.value = null
        _stagedItem.value = NfcStagedItem.StagedClipboard
        _lastTapFeedback.value = "Armed clipboard — tap a PC NFC tag or another Bifrost phone"
        BifrostRepository.addLog("NFC Tap-to-Send armed: clipboard")
        BifrostRepository.flushDebugE2eStateIfDebug()
    }

    fun clearStaged() {
        _stagedItem.value = null
        _readerActive.value = false
        BifrostRepository.flushDebugE2eStateIfDebug()
    }

    fun armWritePeerTag(peerDeviceId: String, peerName: String, fullPairingUri: String? = null) {
        _stagedItem.value = null
        val compact = NfcTapPayload.buildCompactTapUri(peerDeviceId, peerName)
        _writeRequest.value = NfcWriteRequest(
            peerDeviceId = peerDeviceId,
            peerName = peerName,
            compactUri = compact,
            fullPairingUri = fullPairingUri,
        )
        _readerActive.value = true
        _lastTapFeedback.value = "Hold a blank NFC sticker to the back of your phone to program for $peerName"
    }

    fun cancelWriteTag() {
        _writeRequest.value = null
        _readerActive.value = false
    }

    fun setPhoneTapReaderMode(enabled: Boolean) {
        _readerActive.value = enabled
        if (enabled) {
            _lastTapFeedback.value = "Ready to tap another Bifrost phone or NFC sticker"
        }
    }

    /**
     * Called from `MainActivity`'s `NfcAdapter.ReaderCallback` when a tag or HCE phone is tapped.
     */
    fun onTagDiscovered(context: Context, tag: Tag) {
        val appContext = context.applicationContext
        val pendingWrite = _writeRequest.value
        if (pendingWrite != null) {
            scope.launch {
                writeTagInternal(appContext, tag, pendingWrite)
            }
            return
        }

        scope.launch {
            // 1. Try reading NDEF record first (passive PC NFC stickers)
            val ndefTarget = readNdefTargetFromTag(tag)
            if (ndefTarget != null) {
                executeTapTarget(appContext, ndefTarget)
                return@launch
            }

            // 2. Try ISO-DEP HCE handshake (another Bifrost Android phone!)
            val hceTarget = readHceTargetFromPhone(appContext, tag)
            if (hceTarget != null) {
                executeTapTarget(appContext, hceTarget)
                return@launch
            }

            notifyUser(appContext, "NFC tag is not a Bifrost tap tag")
        }
    }

    /**
     * Called from `NfcTapActivity` when Android dispatches `ACTION_NDEF_DISCOVERED` for `bifrost://`.
     */
    fun onUriIntentDiscovered(context: Context, uriString: String?): Boolean {
        val target = NfcTapPayload.parseUri(uriString) ?: return false
        scope.launch {
            executeTapTarget(context.applicationContext, target)
        }
        return true
    }

    /**
     * Called from [BifrostNfcHceService] when another Bifrost phone taps US and pushes its device_id.
     */
    fun onRemotePeerTappedViaHce(context: Context, remoteDeviceId: String) {
        val target = NfcTapTarget.PeerTarget(deviceId = remoteDeviceId, deviceName = remoteDeviceId)
        scope.launch {
            executeTapTarget(context.applicationContext, target)
        }
    }

    private suspend fun executeTapTarget(context: Context, target: NfcTapTarget) {
        vibrateConfirm(context)

        // If the tapped tag carries a full pairing URI, import credentials automatically!
        if (target is NfcTapTarget.PairingTarget) {
            val qr = target.pairing
            val current = BifrostRepository.loadSettings(context)
            val mergedUrls = (qr.urls + current.endpoints).distinct()
            val needsSave = current.pairingKey != qr.psk ||
                mergedUrls != current.endpoints ||
                (qr.wifiDirect != null && current.wifiDirect != qr.wifiDirect)
            if (needsSave) {
                BifrostRepository.savePairingSettings(
                    context = context,
                    deviceName = current.deviceName,
                    endpoints = mergedUrls,
                    pairingKey = qr.psk,
                    wifiDirect = qr.wifiDirect,
                )
                BifrostForegroundService.reconnect(context)
                BifrostRepository.addLog("NFC paired with ${qr.name}")
            }
        }

        // Resolve whether the tapped device is currently online in the mesh
        val knownPeers = BifrostRepository.peers.value
        val matchedPeer = knownPeers.firstOrNull { it.deviceId == target.deviceId }
        val effectiveTargetId = matchedPeer?.deviceId
        val displayPeerName = matchedPeer?.deviceName ?: target.deviceName

        val staged = _stagedItem.value
        _stagedItem.value = null
        _readerActive.value = false

        when (staged) {
            is NfcStagedItem.StagedFile -> {
                BifrostForegroundService.sendSharedFile(context, staged.uri, effectiveTargetId)
                val msg = "NFC Tap -> Sending ${staged.fileName} to $displayPeerName"
                _lastTapFeedback.value = msg
                BifrostRepository.addLog(msg)
                notifyUser(context, msg)
            }
            is NfcStagedItem.StagedText -> {
                BifrostForegroundService.pushSharedText(context, staged.text)
                val msg = "NFC Tap -> Sent text to $displayPeerName"
                _lastTapFeedback.value = msg
                BifrostRepository.addLog(msg)
                notifyUser(context, msg)
            }
            is NfcStagedItem.StagedClipboard, null -> {
                val pushed = BifrostForegroundService.captureClipboardNow(context)
                val msg = if (pushed) {
                    "NFC Tap -> Pushed clipboard to $displayPeerName"
                } else {
                    "NFC Tap -> Connected with $displayPeerName"
                }
                _lastTapFeedback.value = msg
                BifrostRepository.addLog(msg)
                notifyUser(context, msg)
            }
        }
        BifrostRepository.flushDebugE2eStateIfDebug()
    }

    private fun readNdefTargetFromTag(tag: Tag): NfcTapTarget? {
        val ndef = Ndef.get(tag) ?: return null
        return try {
            ndef.connect()
            val msg = ndef.ndefMessage ?: ndef.cachedNdefMessage ?: return null
            for (record in msg.records) {
                val uri = record.toUri()?.toString()
                val parsed = NfcTapPayload.parseUri(uri)
                if (parsed != null) return parsed
            }
            null
        } catch (t: Throwable) {
            Log.w(TAG, "Failed reading NDEF tag: ${t.message}")
            null
        } finally {
            runCatching { ndef.close() }
        }
    }

    private fun readHceTargetFromPhone(context: Context, tag: Tag): NfcTapTarget? {
        val isoDep = IsoDep.get(tag) ?: return null
        return try {
            isoDep.timeout = 2500
            isoDep.connect()
            val selectResp = isoDep.transceive(NfcTapPayload.buildSelectAidApdu())
            if (!NfcTapPayload.isStatusOk(selectResp)) {
                return null
            }

            // Push our own device_id so the tapped phone can beam any staged file straight to us.
            val localId = BifrostRepository.settings.value.deviceId
            if (localId.isNotBlank()) {
                runCatching {
                    isoDep.transceive(NfcTapPayload.buildPushPeerIdApdu(localId))
                }
            }

            // Read the tapped phone's payload in chunks.
            val out = ByteArrayOutputStream()
            for (chunkIdx in 0 until 16) {
                val resp = isoDep.transceive(NfcTapPayload.buildReadChunkApdu(chunkIdx))
                if (!NfcTapPayload.isStatusOk(resp)) break
                val body = NfcTapPayload.stripStatusBytes(resp)
                if (body.isEmpty()) break
                val hasMore = body[0] == 0x01.toByte()
                if (body.size > 1) {
                    out.write(body, 1, body.size - 1)
                }
                if (!hasMore) break
            }
            val uriStr = out.toString(Charsets.UTF_8.name())
            NfcTapPayload.parseUri(uriStr)
        } catch (t: Throwable) {
            Log.w(TAG, "HCE IsoDep exchange failed: ${t.message}")
            null
        } finally {
            runCatching { isoDep.close() }
        }
    }

    private fun writeTagInternal(context: Context, tag: Tag, req: NfcWriteRequest) {
        val compactMsg = NdefMessage(arrayOf(NdefRecord.createUri(req.compactUri)))
        val fullMsg = req.fullPairingUri?.let {
            NdefMessage(arrayOf(NdefRecord.createUri(it)))
        }

        try {
            val ndef = Ndef.get(tag)
            if (ndef != null) {
                ndef.connect()
                try {
                    if (!ndef.isWritable) {
                        notifyUser(context, "NFC tag is read-only")
                        return
                    }
                    val chosen = if (fullMsg != null && fullMsg.toByteArray().size <= ndef.maxSize) {
                        fullMsg
                    } else if (compactMsg.toByteArray().size <= ndef.maxSize) {
                        compactMsg
                    } else {
                        notifyUser(context, "NFC tag capacity (${ndef.maxSize}B) too small")
                        return
                    }
                    ndef.writeNdefMessage(chosen)
                } finally {
                    runCatching { ndef.close() }
                }
            } else {
                val formatable = NdefFormatable.get(tag)
                    ?: run {
                        notifyUser(context, "NFC tag does not support NDEF")
                        return
                    }
                formatable.connect()
                try {
                    formatable.format(compactMsg)
                } finally {
                    runCatching { formatable.close() }
                }
            }

            _writeRequest.value = null
            _readerActive.value = false
            vibrateConfirm(context)
            val msg = "Programmed NFC tag for ${req.peerName}! Stick it on your PC and tap anytime."
            _lastTapFeedback.value = msg
            BifrostRepository.addLog("Programmed NFC tag for ${req.peerName}")
            notifyUser(context, msg)
        } catch (t: Throwable) {
            Log.e(TAG, "Failed writing NFC tag: ${t.message}", t)
            val msg = "NFC write failed: ${t.message ?: "Keep phone still on sticker"}"
            _lastTapFeedback.value = msg
            notifyUser(context, msg)
        }
    }

    private fun resolveDisplayName(context: Context, uri: Uri): String {
        var name = uri.lastPathSegment ?: "file"
        runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { c ->
                    if (c.moveToFirst()) {
                        val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (idx >= 0) {
                            name = c.getString(idx)?.takeIf { it.isNotBlank() } ?: name
                        }
                    }
                }
        }
        return name
    }

    private fun vibrateConfirm(context: Context) {
        runCatching {
            val vibrator = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                (context.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager)
                    ?.defaultVibrator
            } else {
                @Suppress("DEPRECATION")
                context.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
            }
            vibrator?.vibrate(VibrationEffect.createOneShot(45L, VibrationEffect.DEFAULT_AMPLITUDE))
        }
    }

    private fun notifyUser(context: Context, text: String) {
        mainHandler.post {
            Toast.makeText(context, text, Toast.LENGTH_SHORT).show()
        }
    }
}
