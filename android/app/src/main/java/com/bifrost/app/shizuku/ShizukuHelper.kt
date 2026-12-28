package com.bifrost.app.shizuku

import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.IBinder
import android.util.Log
import com.bifrost.app.BuildConfig
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import rikka.shizuku.Shizuku

data class ShizukuStatus(
    val installed: Boolean = false,
    val binderAlive: Boolean = false,
    val permissionGranted: Boolean = false,
    val serviceBound: Boolean = false,
    val uid: Int? = null,
) {
    val ready: Boolean
        get() = binderAlive && permissionGranted
}

/**
 * Manages the Shizuku lifecycle, permission prompts, and bound [IBifrostShizukuService]
 * UserService so non-rooted phones get full background clipboard capture and remote input
 * injection via ADB Wireless Debugging (uid=2000).
 */
object ShizukuHelper {
    private const val TAG = "BifrostShizuku"
    const val SHIZUKU_PACKAGE = "moe.shizuku.privileged.api"
    const val REQUEST_CODE_SHIZUKU = 9478

    private val _status = MutableStateFlow(ShizukuStatus())
    val status: StateFlow<ShizukuStatus> = _status.asStateFlow()

    @Volatile
    private var initialized = false

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var userService: IBifrostShizukuService? = null

    @Volatile
    private var bindingInProgress = false

    private val lock = Any()
    private val serviceReadyListeners = mutableListOf<() -> Unit>()
    private var pendingClipCallback: IBifrostClipCallback? = null

    private val binderReceivedListener = Shizuku.OnBinderReceivedListener {
        Log.i(TAG, "Shizuku binder received")
        refreshStatus()
        if (_status.value.ready) {
            ensureUserServiceBound()
        }
    }

    private val binderDeadListener = Shizuku.OnBinderDeadListener {
        Log.w(TAG, "Shizuku binder died")
        synchronized(lock) {
            userService = null
            bindingInProgress = false
        }
        refreshStatus()
    }

    private val permissionResultListener =
        Shizuku.OnRequestPermissionResultListener { requestCode, grantResult ->
            if (requestCode == REQUEST_CODE_SHIZUKU) {
                val granted = grantResult == PackageManager.PERMISSION_GRANTED
                Log.i(TAG, "Shizuku permission result: granted=$granted")
                refreshStatus()
                if (granted) {
                    ensureUserServiceBound()
                }
            }
        }

    private val userServiceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val svc = if (service != null && service.pingBinder()) {
                IBifrostShizukuService.Stub.asInterface(service)
            } else {
                null
            }
            val uid = runCatching { svc?.uid }.getOrNull()
            val clipCb: IBifrostClipCallback?
            val listenersCopy: List<() -> Unit>
            synchronized(lock) {
                userService = svc
                bindingInProgress = false
                clipCb = pendingClipCallback
                listenersCopy = serviceReadyListeners.toList()
            }
            Log.i(TAG, "Shizuku UserService connected (uid=$uid)")
            refreshStatus(uidOverride = uid)
            if (svc != null && clipCb != null) {
                runCatching { svc.startClipboardListener(clipCb) }
            }
            listenersCopy.forEach { runCatching { it() } }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            Log.i(TAG, "Shizuku UserService disconnected")
            synchronized(lock) {
                userService = null
                bindingInProgress = false
            }
            refreshStatus()
        }
    }

    private fun buildUserServiceArgs(context: Context): Shizuku.UserServiceArgs =
        Shizuku.UserServiceArgs(
            ComponentName(context.packageName, BifrostShizukuUserService::class.java.name)
        )
            .daemon(false)
            .processNameSuffix("shizuku_service")
            .debuggable(BuildConfig.DEBUG)
            .version(BuildConfig.VERSION_CODE)

    fun init(context: Context) {
        appContext = context.applicationContext
        if (initialized) {
            refreshStatus()
            return
        }
        synchronized(lock) {
            if (initialized) return
            initialized = true
        }
        runCatching {
            Shizuku.addBinderReceivedListenerSticky(binderReceivedListener)
            Shizuku.addBinderDeadListener(binderDeadListener)
            Shizuku.addRequestPermissionResultListener(permissionResultListener)
        }.onFailure {
            Log.w(TAG, "Failed to register Shizuku listeners: ${it.message}")
        }
        refreshStatus()
    }

    fun addOnServiceReadyListener(listener: () -> Unit) {
        synchronized(lock) {
            if (!serviceReadyListeners.contains(listener)) {
                serviceReadyListeners.add(listener)
            }
        }
    }

    fun refreshStatus(uidOverride: Int? = null): ShizukuStatus {
        val ctx = appContext
        val installed = ctx != null && isShizukuInstalled(ctx)
        val binderAlive = runCatching { Shizuku.pingBinder() }.getOrDefault(false)
        val granted = if (binderAlive) {
            runCatching {
                !Shizuku.isPreV11() &&
                    Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
            }.getOrDefault(false)
        } else {
            false
        }
        val bound = userService?.asBinder()?.pingBinder() == true
        val uid = uidOverride ?: if (bound) {
            runCatching { userService?.uid }.getOrNull()
        } else if (binderAlive) {
            runCatching { Shizuku.getUid() }.getOrNull()
        } else {
            null
        }
        val next = ShizukuStatus(
            installed = installed,
            binderAlive = binderAlive,
            permissionGranted = granted,
            serviceBound = bound,
            uid = uid,
        )
        _status.value = next
        return next
    }

    fun isShizukuInstalled(context: Context): Boolean {
        return try {
            context.packageManager.getPackageInfo(SHIZUKU_PACKAGE, 0)
            true
        } catch (_: Throwable) {
            false
        }
    }

    fun requestPermission(): Boolean {
        val st = refreshStatus()
        if (!st.binderAlive) return false
        if (st.permissionGranted) {
            ensureUserServiceBound()
            return true
        }
        return runCatching {
            if (Shizuku.isPreV11()) {
                false
            } else {
                Shizuku.requestPermission(REQUEST_CODE_SHIZUKU)
                true
            }
        }.getOrDefault(false)
    }

    fun ensureUserServiceBound(): Boolean {
        val ctx = appContext ?: return false
        val st = refreshStatus()
        if (!st.ready) return false
        synchronized(lock) {
            if (userService?.asBinder()?.pingBinder() == true) return true
            if (bindingInProgress) return true
            bindingInProgress = true
        }
        return try {
            Shizuku.bindUserService(buildUserServiceArgs(ctx), userServiceConnection)
            true
        } catch (t: Throwable) {
            Log.w(TAG, "Shizuku.bindUserService failed: ${t.message}")
            synchronized(lock) { bindingInProgress = false }
            false
        }
    }

    fun registerClipboardCallback(callback: IBifrostClipCallback): Boolean {
        synchronized(lock) {
            pendingClipCallback = callback
        }
        val svc = userService
        if (svc != null && svc.asBinder().pingBinder()) {
            return runCatching { svc.startClipboardListener(callback) }.getOrDefault(false)
        }
        return ensureUserServiceBound()
    }

    fun unregisterClipboardCallback() {
        val svc: IBifrostShizukuService?
        synchronized(lock) {
            pendingClipCallback = null
            svc = userService
        }
        if (svc != null && svc.asBinder().pingBinder()) {
            runCatching { svc.stopClipboardListener() }
        }
    }

    fun isServiceActive(): Boolean = userService?.asBinder()?.pingBinder() == true

    fun execShellCommand(command: String): Boolean {
        val svc = userService
        if (svc == null || !svc.asBinder().pingBinder()) {
            if (_status.value.ready) ensureUserServiceBound()
            return false
        }
        return runCatching { svc.execShellCommand(command) }.getOrDefault(false)
    }

    fun captureScreenPng(): ByteArray? {
        val svc = userService
        if (svc == null || !svc.asBinder().pingBinder()) return null
        return runCatching { svc.captureScreenPng() }.getOrNull()
    }

    fun unbindUserService() {
        val ctx = appContext ?: return
        synchronized(lock) {
            pendingClipCallback = null
            bindingInProgress = false
            userService = null
        }
        runCatching {
            Shizuku.unbindUserService(buildUserServiceArgs(ctx), userServiceConnection, true)
        }
        refreshStatus()
    }
}
