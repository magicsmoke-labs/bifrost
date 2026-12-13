# Keep LSPosed entry point and status hook target
-keep class com.bifrost.app.clipboard.xposed.** { *; }
# Keep root app_process entry point
-keep class com.bifrost.app.clipboard.PrivilegedClipboardMain { *; }
# Keep kotlinx.serialization models
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class com.bifrost.app.protocol.**$$serializer { *; }
-keepclassmembers class com.bifrost.app.protocol.** {
    *** Companion;
}
