package com.bifrost.app.media

import android.content.Context
import android.util.DisplayMetrics
import android.util.Log
import android.view.WindowManager
import com.bifrost.app.protocol.PacketPayload
import com.bifrost.app.shizuku.ShizukuHelper
import java.io.BufferedWriter
import java.io.OutputStreamWriter

/**
 * Injects incoming [PacketPayload.InputEvent] commands (`tap`, `swipe`, `scroll`, `text`,
 * `nav_back`, `nav_home`, `nav_recents`, `nav_lock`, `key`) using:
 * 1. Shizuku UserService (`uid=2000` ADB shell, zero root required!)
 * 2. Persistent Root `su` `input` shell when Root mode is active
 * 3. [BifrostInputAccessibilityService] (`dispatchGesture` / `performGlobalAction`) otherwise
 */
class RemoteInputInjector(
    private val context: Context,
    private val isRootAvailable: () -> Boolean,
    private val isShizukuAvailable: () -> Boolean = { false },
) {
    companion object {
        private const val TAG = "RemoteInputInjector"
    }

    private val shellLock = Any()
    private var rootProcess: Process? = null
    private var rootWriter: BufferedWriter? = null

    fun inject(event: PacketPayload.InputEvent) {
        val (w, h) = displayDimensions()
        val x1 = (event.normX.coerceIn(0f, 1f) * w)
        val y1 = (event.normY.coerceIn(0f, 1f) * h)
        val x2 = (event.endNormX.coerceIn(0f, 1f) * w)
        val y2 = (event.endNormY.coerceIn(0f, 1f) * h)
        val durationMs = event.durationMs.coerceIn(20, 2000)

        if (isShizukuAvailable()) {
            val cmd = buildShellInputCommand(event, x1, y1, x2, y2, durationMs, w, h)
            if (cmd != null && ShizukuHelper.execShellCommand(cmd)) return
        }

        if (isRootAvailable()) {
            val cmd = buildShellInputCommand(event, x1, y1, x2, y2, durationMs, w, h)
            if (cmd != null && sendRootCommand(cmd)) return
        }

        injectViaAccessibility(event, x1, y1, x2, y2, durationMs, h)
    }

    fun close() {
        synchronized(shellLock) {
            runCatching { rootWriter?.close() }
            rootWriter = null
            runCatching { rootProcess?.destroy() }
            rootProcess = null
        }
    }

    private fun buildShellInputCommand(
        event: PacketPayload.InputEvent,
        x1: Float,
        y1: Float,
        x2: Float,
        y2: Float,
        durationMs: Int,
        displayW: Int,
        displayH: Int,
    ): String? {
        return when (event.kind) {
            "tap" -> "input tap ${x1.toInt()} ${y1.toInt()}"
            "swipe" -> "input swipe ${x1.toInt()} ${y1.toInt()} ${x2.toInt()} ${y2.toInt()} $durationMs"
            "scroll" -> {
                val dx = (event.scrollDx * displayW * 0.25f).toInt()
                val dy = (event.scrollDy * displayH * 0.25f).toInt()
                val sx = x1.toInt().coerceIn(50, displayW - 50)
                val sy = y1.toInt().coerceIn(100, displayH - 100)
                val ex = (sx + dx).coerceIn(10, displayW - 10)
                val ey = (sy + dy).coerceIn(10, displayH - 10)
                "input swipe $sx $sy $ex $ey 180"
            }
            "text" -> {
                val safe = sanitizeShellText(event.text.orEmpty())
                if (safe.isEmpty()) null else "input text '$safe'"
            }
            "nav_back" -> "input keyevent 4"
            "nav_home" -> "input keyevent 3"
            "nav_recents" -> "input keyevent 187"
            "nav_lock" -> "input keyevent 26"
            "key" -> {
                val code = event.keyCode ?: return null
                "input keyevent $code"
            }
            else -> null
        }
    }

    private fun injectViaAccessibility(
        event: PacketPayload.InputEvent,
        x1: Float,
        y1: Float,
        x2: Float,
        y2: Float,
        durationMs: Int,
        displayH: Int,
    ) {
        if (!BifrostInputAccessibilityService.isConnected()) {
            Log.w(TAG, "Cannot inject ${event.kind}: neither Root nor AccessibilityService active")
            return
        }
        when (event.kind) {
            "tap" -> BifrostInputAccessibilityService.dispatchTap(x1, y1, durationMs.toLong())
            "swipe" -> BifrostInputAccessibilityService.dispatchSwipe(x1, y1, x2, y2, durationMs.toLong())
            "scroll" -> {
                val dy = event.scrollDy * displayH * 0.25f
                val targetY = (y1 + dy).coerceIn(10f, displayH - 10f)
                BifrostInputAccessibilityService.dispatchSwipe(x1, y1, x1, targetY, 180L)
            }
            "text" -> {
                val txt = event.text.orEmpty()
                if (txt.isNotEmpty()) {
                    BifrostInputAccessibilityService.injectText(txt)
                }
            }
            "nav_back" -> BifrostInputAccessibilityService.performNavBack()
            "nav_home" -> BifrostInputAccessibilityService.performNavHome()
            "nav_recents" -> BifrostInputAccessibilityService.performNavRecents()
            "nav_lock" -> BifrostInputAccessibilityService.performLockScreen()
        }
    }

    private fun sendRootCommand(cmd: String): Boolean {
        synchronized(shellLock) {
            return try {
                if (rootProcess == null || rootProcess?.isAlive == false) {
                    val proc = ProcessBuilder("su").redirectErrorStream(true).start()
                    rootProcess = proc
                    rootWriter = BufferedWriter(OutputStreamWriter(proc.outputStream, Charsets.UTF_8))
                }
                val w = rootWriter ?: return false
                w.write(cmd)
                w.newLine()
                w.flush()
                true
            } catch (t: Throwable) {
                Log.w(TAG, "Root input shell failed: ${t.message}")
                runCatching { rootWriter?.close() }
                rootWriter = null
                runCatching { rootProcess?.destroy() }
                rootProcess = null
                false
            }
        }
    }

    private fun sanitizeShellText(raw: String): String {
        // Escape single quotes and spaces for `input text '...'`
        return raw.replace("'", "")
            .replace("\n", "")
            .replace("\r", "")
            .replace(" ", "%s")
    }

    private fun displayDimensions(): Pair<Int, Int> {
        val wm = context.getSystemService(Context.WINDOW_SERVICE) as WindowManager
        val dm = DisplayMetrics()
        @Suppress("DEPRECATION")
        wm.defaultDisplay?.getRealMetrics(dm)
        val w = dm.widthPixels.takeIf { it > 0 } ?: 1080
        val h = dm.heightPixels.takeIf { it > 0 } ?: 2400
        return w to h
    }
}
