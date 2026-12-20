package com.bifrost.app.clipboard

import android.content.ClipData
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Binder
import android.os.IBinder
import android.os.IInterface
import android.os.Looper
import android.os.Parcel
import com.bifrost.app.protocol.BifrostConstants
import org.json.JSONObject
import java.io.BufferedWriter
import java.io.File
import java.io.OutputStreamWriter
import java.lang.reflect.Method
import java.lang.reflect.Proxy
import java.util.Base64
import java.util.concurrent.Executors
import kotlin.system.exitProcess

/**
 * Event-driven root clipboard daemon spawned via `su` + `app_process`:
 *   CLASSPATH=$(pm path com.bifrost.app | cut -d: -f2) app_process /system/bin \
 *       com.bifrost.app.clipboard.PrivilegedClipboardMain <session_token>
 *
 * Zero polling (0% idle CPU): registers an IOnPrimaryClipChangedListener Binder callback
 * directly on system_server's IClipboard service and streams JSON events over the
 * abstract LocalSocket "bifrost_priv_clip".
 */
object PrivilegedClipboardMain {
    const val SOCKET_NAME = "bifrost_priv_clip"
    private const val LISTENER_DESCRIPTOR = "android.content.IOnPrimaryClipChangedListener"
    private const val CALLING_PKG = "com.android.shell"

    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "BifrostPrivClipWorker").apply { isDaemon = true }
    }

    @Volatile
    private var writer: BufferedWriter? = null

    @Volatile
    private var sessionToken: String = ""

    private val writeLock = Any()

    @JvmStatic
    fun main(args: Array<String>) {
        sessionToken = args.firstOrNull().orEmpty()
        if (sessionToken.isBlank()) {
            System.err.println("BifrostPrivClip: missing session token")
            exitProcess(2)
        }

        if (Looper.myLooper() == null) {
            @Suppress("DEPRECATION")
            Looper.prepareMainLooper()
        }

        val socket = connectSocketWithRetry() ?: run {
            System.err.println("BifrostPrivClip: unable to connect to abstract socket $SOCKET_NAME")
            exitProcess(3)
        }

        writer = BufferedWriter(OutputStreamWriter(socket.outputStream, Charsets.UTF_8))

        // Watch for EOF from the host app so this root process exits cleanly on service stop.
        Thread({
            try {
                val input = socket.inputStream
                while (input.read() != -1) {
                    // Drain any keepalive bytes
                }
            } catch (_: Throwable) {
                // Socket closed
            } finally {
                exitProcess(0)
            }
        }, "BifrostPrivClipWatchdog").apply {
            isDaemon = true
            start()
        }

        val iClipboard = try {
            obtainClipboardService()
        } catch (t: Throwable) {
            System.err.println("BifrostPrivClip: failed to obtain IClipboard: ${t.message}")
            exitProcess(4)
        }

        val onClipChanged = {
            worker.execute {
                try {
                    val clip = invokeGetPrimaryClip(iClipboard)
                    if (clip != null) {
                        emitClipData(clip)
                    }
                } catch (t: Throwable) {
                    System.err.println("BifrostPrivClip: read clip error: ${t.message}")
                }
            }
        }

        try {
            registerPrimaryClipListener(iClipboard, onClipChanged)
            emitStatus("ready")
        } catch (t: Throwable) {
            System.err.println("BifrostPrivClip: failed to register listener: ${t.message}")
            exitProcess(5)
        }

        Looper.loop()
    }

    private fun connectSocketWithRetry(): LocalSocket? {
        repeat(25) {
            try {
                val sock = LocalSocket()
                sock.connect(LocalSocketAddress(SOCKET_NAME, LocalSocketAddress.Namespace.ABSTRACT))
                return sock
            } catch (_: Throwable) {
                Thread.sleep(200)
            }
        }
        return null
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

    private fun registerPrimaryClipListener(iClipboard: Any, onClipChanged: () -> Unit) {
        val listenerClass = Class.forName(LISTENER_DESCRIPTOR)
        lateinit var proxyRef: Any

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
                "toString" -> "BifrostPrimaryClipListener"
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
        if (lastErr != null) {
            throw lastErr
        }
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

    private fun emitClipData(clip: ClipData) {
        if (clip.itemCount <= 0) return
        val item = clip.getItemAt(0) ?: return

        val uri = item.uri
        if (uri != null) {
            val descMime = if (clip.description.mimeTypeCount > 0) {
                clip.description.getMimeType(0)
            } else {
                ""
            }
            if (descMime.startsWith("image/", ignoreCase = true) || uri.scheme == "content" || uri.scheme == "file") {
                if (uri.scheme == "file") {
                    val path = uri.path
                    if (path != null) {
                        val f = File(path)
                        if (f.isFile && f.length() in 1..BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
                            val bytes = f.readBytes()
                            emitJson(
                                JSONObject()
                                    .put("token", sessionToken)
                                    .put("event", "clip")
                                    .put("mime_type", descMime.ifBlank { "image/png" })
                                    .put("data_b64", Base64.getEncoder().encodeToString(bytes))
                            )
                            return
                        }
                    }
                }
                emitJson(
                    JSONObject()
                        .put("token", sessionToken)
                        .put("event", "clip_uri")
                        .put("mime_type", descMime.ifBlank { "image/*" })
                        .put("uri", uri.toString())
                )
                return
            }
        }

        val text = item.text?.toString()
        if (!text.isNullOrEmpty()) {
            val bytes = text.toByteArray(Charsets.UTF_8)
            if (bytes.size <= BifrostConstants.DEFAULT_MAX_CLIPBOARD_BYTES) {
                emitJson(
                    JSONObject()
                        .put("token", sessionToken)
                        .put("event", "clip")
                        .put("mime_type", ClipboardMime.PLAIN_TEXT.mimeType)
                        .put("data_b64", Base64.getEncoder().encodeToString(bytes))
                )
            }
        }
    }

    private fun emitStatus(status: String) {
        emitJson(
            JSONObject()
                .put("token", sessionToken)
                .put("event", "status")
                .put("status", status)
        )
    }

    private fun emitJson(json: JSONObject) {
        synchronized(writeLock) {
            val w = writer ?: return
            w.write(json.toString())
            w.newLine()
            w.flush()
        }
    }
}
