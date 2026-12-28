package com.bifrost.app.nfc

import android.nfc.cardemulation.HostApduService
import android.os.Bundle
import android.util.Log
import com.bifrost.app.service.BifrostRepository

/**
 * Android Host Card Emulation (HCE) service enabling modern phone-to-phone NFC Tap-to-Send
 * on Android 10–16 (where legacy Android Beam was removed).
 *
 * When another Bifrost phone taps this device:
 * 1. Remote selects AID `F0424946524F535401`.
 * 2. Remote may send `INS_PUSH_PEER_ID` (`00 D6 00 00`) with its own `device_id` — if this
 *    phone has a file/text/clipboard staged for NFC Tap-to-Send, it immediately beams it to
 *    that peer over the encrypted mesh / Wi-Fi Direct!
 * 3. Remote reads this phone's compact `bifrost://tap?id=...&name=...` URI via `INS_READ_PAYLOAD`.
 */
class BifrostNfcHceService : HostApduService() {
    companion object {
        private const val TAG = "BifrostNfcHce"
    }

    private var cachedPayloadBytes: ByteArray = ByteArray(0)

    override fun processCommandApdu(commandApdu: ByteArray?, extras: Bundle?): ByteArray {
        if (commandApdu == null || commandApdu.size < 4) {
            return NfcTapPayload.STATUS_ERROR
        }

        if (NfcTapPayload.isSelectAidApdu(commandApdu)) {
            val s = BifrostRepository.settings.value
            val uri = NfcTapPayload.buildCompactTapUri(
                deviceId = s.deviceId.ifBlank { "dev-android" },
                deviceName = s.deviceName.ifBlank { "Android" },
            )
            cachedPayloadBytes = uri.toByteArray(Charsets.UTF_8)
            Log.i(TAG, "HCE AID selected; serving ${cachedPayloadBytes.size}B tap payload")
            return NfcTapPayload.STATUS_OK
        }

        val ins = commandApdu[1]
        return when (ins) {
            NfcTapPayload.INS_READ_PAYLOAD -> {
                val chunkIdx = commandApdu[2].toInt() and 0xFF
                NfcTapPayload.buildChunkResponse(cachedPayloadBytes, chunkIdx)
            }
            NfcTapPayload.INS_PUSH_PEER_ID -> {
                val lc = if (commandApdu.size >= 5) commandApdu[4].toInt() and 0xFF else 0
                if (lc > 0 && commandApdu.size >= 5 + lc) {
                    val peerId = String(commandApdu, 5, lc, Charsets.UTF_8).trim()
                    if (peerId.isNotEmpty()) {
                        Log.i(TAG, "HCE received tapping peer_id=$peerId")
                        NfcTapManager.onRemotePeerTappedViaHce(applicationContext, peerId)
                    }
                }
                NfcTapPayload.STATUS_OK
            }
            else -> NfcTapPayload.STATUS_NOT_FOUND
        }
    }

    override fun onDeactivated(reason: Int) {
        cachedPayloadBytes = ByteArray(0)
    }
}
