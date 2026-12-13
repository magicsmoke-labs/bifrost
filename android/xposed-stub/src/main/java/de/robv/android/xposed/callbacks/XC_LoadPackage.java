package de.robv.android.xposed.callbacks;

/**
 * Compile-time stub matching LSPosed / Xposed API XC_LoadPackage.
 */
public abstract class XC_LoadPackage {
    public static final class LoadPackageParam {
        public String packageName;
        public ClassLoader classLoader;
    }
}
