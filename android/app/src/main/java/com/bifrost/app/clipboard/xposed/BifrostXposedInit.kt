package com.bifrost.app.clipboard.xposed

import de.robv.android.xposed.IXposedHookLoadPackage
import de.robv.android.xposed.XC_MethodHook
import de.robv.android.xposed.XposedBridge
import de.robv.android.xposed.XposedHelpers
import de.robv.android.xposed.callbacks.XC_LoadPackage

object LsposedStatus {
    /**
     * Overridden at runtime by [BifrostXposedInit] to return true when LSPosed is active
     * and scoped to com.bifrost.app + android (system_server).
     */
    @JvmStatic
    fun isLsposedActive(): Boolean = false
}

class BifrostXposedInit : IXposedHookLoadPackage {
    companion object {
        private const val TARGET_PACKAGE = "com.bifrost.app"
        private const val SYSTEM_SERVER_PACKAGE = "android"
        private const val CLIPBOARD_SERVICE_CLASS =
            "com.android.server.clipboard.ClipboardService"
    }

    override fun handleLoadPackage(lpparam: XC_LoadPackage.LoadPackageParam) {
        when (lpparam.packageName) {
            TARGET_PACKAGE -> hookSelfStatus(lpparam.classLoader)
            SYSTEM_SERVER_PACKAGE -> hookSystemClipboardService(lpparam.classLoader)
        }
    }

    private fun hookSelfStatus(classLoader: ClassLoader) {
        try {
            val statusClass = XposedHelpers.findClassIfExists(
                "com.bifrost.app.clipboard.xposed.LsposedStatus",
                classLoader,
            ) ?: return
            XposedBridge.hookAllMethods(
                statusClass,
                "isLsposedActive",
                object : XC_MethodHook() {
                    override fun beforeHookedMethod(param: MethodHookParam) {
                        param.setResult(true)
                    }
                },
            )
            XposedBridge.log("Bifrost: LSPosed self-check hook active")
        } catch (t: Throwable) {
            XposedBridge.log(t)
        }
    }

    private fun hookSystemClipboardService(classLoader: ClassLoader) {
        try {
            val serviceClass = XposedHelpers.findClassIfExists(
                CLIPBOARD_SERVICE_CLASS,
                classLoader,
            )
            if (serviceClass == null) {
                XposedBridge.log("Bifrost: ClipboardService class not found")
                return
            }

            XposedBridge.hookAllMethods(
                serviceClass,
                "clipboardAccessAllowed",
                object : XC_MethodHook() {
                    override fun beforeHookedMethod(param: MethodHookParam) {
                        val args = param.args ?: return
                        for (arg in args) {
                            if (arg is String && arg == TARGET_PACKAGE) {
                                param.setResult(true)
                                return
                            }
                        }
                    }
                },
            )
            XposedBridge.log("Bifrost: Hooked ClipboardService.clipboardAccessAllowed")
        } catch (t: Throwable) {
            XposedBridge.log(t)
        }
    }
}
