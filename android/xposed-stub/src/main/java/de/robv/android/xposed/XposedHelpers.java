package de.robv.android.xposed;

/**
 * Compile-time stub matching LSPosed / Xposed API XposedHelpers.
 */
public final class XposedHelpers {
    private XposedHelpers() {
    }

    public static Class<?> findClass(String className, ClassLoader classLoader) {
        throw new UnsupportedOperationException("Compile-time Xposed stub");
    }

    public static Class<?> findClassIfExists(String className, ClassLoader classLoader) {
        return null;
    }
}
