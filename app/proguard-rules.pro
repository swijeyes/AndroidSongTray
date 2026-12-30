# SPDX-License-Identifier: AGPL-3.0-only
# JNA and the UniFFI bindings are reached through reflection and JNI.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class app.xtunes.core.** { *; }
-dontwarn java.awt.**
