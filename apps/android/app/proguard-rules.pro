# Preserve JNA and UniFFI native interface methods
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class app.aeronote.ffi.** { *; }
-dontwarn java.awt.**
-dontwarn com.sun.jna.**
