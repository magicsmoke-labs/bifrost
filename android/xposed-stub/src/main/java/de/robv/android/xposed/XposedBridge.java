package de.robv.android.xposed;

import java.util.Collections;
import java.util.Set;

/**
 * Compile-time stub matching LSPosed / Xposed API XposedBridge.
 */
public final class XposedBridge {
    private XposedBridge() {
    }

    public static void log(String text) {
        // Compile-time stub
    }

    public static void log(Throwable t) {
        // Compile-time stub
    }

    public static Set<XC_MethodHook.Unhook> hookAllMethods(
            Class<?> hookClass,
            String methodName,
            XC_MethodHook callback
    ) {
        return Collections.emptySet();
    }
}
