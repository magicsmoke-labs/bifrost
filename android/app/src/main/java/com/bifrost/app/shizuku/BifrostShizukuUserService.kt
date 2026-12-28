package com.bifrost.app.shizuku

import android.content.ClipData
import android.os.Binder
import android.os.IBinder
import android.os.IInterface
import android.os.Process
import android.os.Parcel
import android.util.Log
import com.bifrost.app.protocol.BifrostConstants
import java.io.File
import java.lang.reflect.Method
import java.lang.reflect.Proxy
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

/**
 * Shizuku UserService executing inside the privileged ADB shell (`uid=2000`) or root (`uid=0`)
 * process — ZERO root required on Android 11–16 when paired with Wireless Debugging + Shizuku!
 *
 * Provides:
 * 1. Event-driven background clipboard monitoring (`IClipboard.addPrimaryClipChangedListener`, 0% idle CPU)
 * 2. Direct shell input injection (`input tap/swipe/text/keyevent`) for Home Screen+ mirroring
 * 3. Optional privileged `screencap -p` capture
 */
class BifrostShizukuUserService : IBifrostShizukuService.Stub() {
    companion object {
        private const val TAG = "BifrostShizukuSvc"
        private const val LISTENER_DESCRIPTOR = "android.content.IOnPrimaryClipChangedListener"
        private const val CALLING_PKG = "com.android.shell"
        private const val MAX_BINDER_IMAGE_BYTES = 512 * 1024
    }

    private val clipWorker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "BifrostShizukuClip").apply { isDaemon = true }
    }

    private val lock = Any()
    private var iClipboardRef: Any? = null
    private var registeredListenerProxy: Any? = null
    private var registeredListenerClass: Class<*>? = null

    @Volatile
    private var activeCallback: IBifrostClipCallback? = null

    override fun destroy() {
        stopClipboardListener()
        clipWorker.shutdownNow()
        exitProcess(0)
    }

    override fun getUid(): Int = Process.myUid()

    override fun startClipboardListener(callback: IBifrostClipCallback?): Boolean {
        if (callback == null) return false
        synchronized(lock) {
            stopClipboardListenerLocked()
            activeCallback = callback
            grantAppOpsBestEffort()
            return try {
                val iClipboard = obtainClipboardService()
                iClipboardRef = iClipboard
                registerPrimaryClipListener(iClipboard)
                runCatching { callback.onStatus("ready_uid_${Process.myUid()}") }
                true
            } catch (t: Throwable) {
                Log.e(TAG, "Failed to register Shizuku IClipboard listener: ${t.message}", t)
                runCatching { callback.onStatus("error:${t.message}") }
                false
            }
        }
    }

    override fun stopClipboardListener() {
        synchronized(lock) {
            stopClipboardListenerLocked()
        }
    }

    private fun stopClipboardListenerLocked() {
        activeCallback = null
        val iClipboard = iClipboardRef
        val proxy = registeredListenerProxy
        val cls = registeredListenerClass
        if (iClipboard != null && proxy != null && cls != null) {
            runCatching {
                val candidates = iClipboard.javaClass.methods
                    .filter { it.name == "removePrimaryClipChangedListener" }
                    .sortedByDescending { it.parameterTypes.size }
                for (method in candidates) {
                    val args = buildArgsForMethod(method, cls, proxy) ?: continue
                    runCatching {
                        method.invoke(iClipboard, *args)
                        return@runCatching
                    }
                }
            }
        }
        registeredListenerProxy = null
        registeredListenerClass = null
        iClipboardRef = null
    }

    override fun execShellCommand(command: String?): Boolean {
        val cmd = command?.trim().orEmpty()
        if (cmd.isEmpty()) return false
        return try {
            val proc = ProcessBuilder("sh", "-c", cmd)
                .redirectErrorStream(true)
                .start()
            val finished = proc.waitFor(5, TimeUnit.SECONDS)
            if (!finished) {
                proc.destroyForcibly()
                false
            } else {
                proc.exitValue() == 0
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Shizuku shell exec failed ($cmd): ${t.message}")
            false
        }
    }

    override fun captureScreenPng(): ByteArray? {
        return try {
            val proc = ProcessBuilder("screencap", "-p").start()
            val bytes = proc.inputStream.use { it.readBytes() }
            proc.waitFor(4, TimeUnit.SECONDS)
            // Keep under Android Binder transaction size safety ceiling (< 900 KiB).
            if (bytes.isNotEmpty() && bytes.size <= 900 * 1024) bytes else null
        } catch (t: Throwable) {
            Log.w(TAG, "Shizuku screencap failed: ${t.message}")
            null
        }
    }

    private fun grantAppOpsBestEffort() {
        runCatching {
            val proc = ProcessBuilder(
                "cmd",
                "appops",
                "set",
                "com.bifrost.app",
                "READ_CLIPBOARD",
                "allow",
            ).redirectErrorStream(true).start()
            proc.waitFor(3, TimeUnit.SECONDS)
        }
    }

    private fun obtainClipboardService(): Any {
        val smClass = Class.forName("android.os.ServiceManager")
        val getService = smClass.getMethod("getService", String::class.java)
        val binder = getService.invoke(null, "clipboard") as? IBinder
            ?: throw IllegalStateException("ServiceManager.getService(clipboard) returned null")
        val stubClass = Class.forName("android.content.IClipboard\$Stub")
        val asInterface = stubClass.getMethod("asInterface", IBinder::class.java)
        return asInterface.invoke(null, binder)
            ?: throw IllegalStateException("IClipboard.Stub.asInterface returned null")
    }

    private fun registerPrimaryClipListener(iClipboard: Any) {
        val listenerClass = Class.forName(LISTENER_DESCRIPTOR)
        lateinit var proxyRef: Any

        val onClipChanged = {
            clipWorker.execute {
                val cb = activeCallback ?: return@execute
                try {
                    val clip = invokeGetPrimaryClip(iClipboard) ?: return@execute
                    dispatchClipToCallback(clip, cb)
                } catch (t: Throwable) {
                    Log.w(TAG, "Shizuku read primaryClip failed: ${t.message}")
                }
            }
        }

        val binder = object : Binder() {
            override fun onTransact(
                code: Int,
                data: Parcel,
                reply: Parcel?,
                flags: Int,
            ): Boolean {
                return when (code) {
                    IBinder.INTERFACE_TRANSACTION -> {
                        reply?.writeString(LISTENER_DESCRIPTOR)
                        true
                    }
                    IBinder.FIRST_CALL_TRANSACTION -> {
                        data.enforceInterface(LISTENER_DESCRIPTOR)
                        onClipChanged()
                        true
                    }
                    else -> super.onTransact(code, data, reply, flags)
                }
            }
        }

        proxyRef = Proxy.newProxyInstance(
            listenerClass.classLoader,
            arrayOf(listenerClass),
        ) { proxy, method, args ->
            when (method.name) {
                "asBinder" -> binder
                "dispatchPrimaryClipChanged" -> {
                    onClipChanged()
                    null
                }
                "equals" -> proxy === args?.firstOrNull()
                "hashCode" -> System.identityHashCode(proxy)
                "toString" -> "BifrostShizukuClipListener"
                else -> null
            }
        }

        if (proxyRef is IInterface) {
            binder.attachInterface(proxyRef as IInterface, LISTENER_DESCRIPTOR)
        }

        val candidates = iClipboard.javaClass.methods
            .filter { it.name == "addPrimaryClipChangedListener" }
            .sortedByDescending { it.parameterTypes.size }

        var lastErr: Throwable? = null
        for (method in candidates) {
            val invokeArgs = buildArgsForMethod(method, listenerClass, proxyRef) ?: continue
            try {
                method.invoke(iClipboard, *invokeArgs)
                registeredListenerClass = listenerClass
                registeredListenerProxy = proxyRef
                return
            } catch (t: Throwable) {
                lastErr = t
            }
        }
        throw IllegalStateException("No matching addPrimaryClipChangedListener overload succeeded", lastErr)
    }

    private fun invokeGetPrimaryClip(iClipboard: Any): ClipData? {
        val candidates = iClipboard.javaClass.methods
            .filter { it.name == "getPrimaryClip" }
            .sortedByDescending { it.parameterTypes.size }

        var lastErr: Throwable? = null
        for (method in candidates) {
            val invokeArgs = buildArgsForMethod(method, null, null) ?: continue
            try {
                return method.invoke(iClipboard, *invokeArgs) as? ClipData
            } catch (t: Throwable) {
                lastErr = t
            }
        }
        if (lastErr != null) throw lastErr
        return null
    }

    private fun buildArgsForMethod(
        method: Method,
        listenerClass: Class<*>?,
        listenerProxy: Any?,
    ): Array<Any?>? {
        val types = method.parameterTypes
        val out = arrayOfNulls<Any>(types.size)
        var stringIdx = 0
        for (i in types.indices) {
            val t = types[i]
            out[i] = when {
                listenerClass != null && listenerClass.isAssignableFrom(t) -> listenerProxy
                t == String::class.java -> {
                    val v = if (stringIdx == 0) CALLING_PKG else null
                    stringIdx++
                    v
                }
                t == Int::class.javaPrimitiveType || t == Int::class.javaObjectType -> 0
                t == Long::class.javaPrimitiveType || t == Long::class.javaObjectType -> 0L
                t == Boolean::class.javaPrimitiveType || t == Boolean::class.javaObjectType -> false
                else -> return null
            }
        }
        return out
    }

    private fun dispatchClipToCallback(clip: ClipData, cb: IBifrostClipCallback) {
        if (clip.itemCount <= 0) return
        val item = clip.getItemAt(0) ?: return

        val uri = item.uri
        if (uri != null) {
            val descMime = if (clip.description.mimeTypeCount > 0) {
                clip.description.getMimeType(0)
            } else {
                ""
            }
            if (descMime.startsWith("image/", ignoreCase = true) ||
                uri.scheme == "content" ||
                uri.scheme == "file"
            ) {
                if (uri.scheme == "file") {
                    val path = uri.path
                    if (path != null) {
                        val f = File(path)
                        if (f.isFile && f.length() in 1..MAX_BINDER_IMAGE_BYTES) {
                            runCatching {
                                cb.onClipImageBytes(descMime.ifBlank { "image/png" }, f.readBytes())
                            }
                            return
                        }
                    }
                }
                runCatching { cb.onClipUri(descMime.ifBlank { "image/*" }, uri.toString()) }
                return
            }
        }

        val text = item.text?.toString()
        if (!text.isNullOrEmpty() && text.toByteArray(Charsets.UTF_8).size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
            // Binder transaction limit safety: send strings up to 512 KiB over Binder; larger text falls back cleanly.
            if (text.length <= 262_144) {
                runCatching { cb.onClipText(text) }
            }
        }
    }
}
