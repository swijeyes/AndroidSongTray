// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android

import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.os.Process

/**
 * Who may talk to the exported media service and art provider: this app,
 * and apps installed as part of the system image (Android Auto, System UI,
 * the Assistant, Bluetooth, Wear). Other installed apps are refused, so they
 * can't read the library, control playback or change ratings.
 *
 * The check is by calling uid, which the caller can't forge, rather than by
 * package name.
 */
object Callers {
    fun allowed(context: Context, uid: Int): Boolean {
        if (uid == Process.myUid() || uid == Process.SYSTEM_UID || uid == Process.BLUETOOTH_UID) return true
        if (uid < Process.FIRST_APPLICATION_UID) return true // other platform services
        val pm = context.packageManager
        val pkgs = pm.getPackagesForUid(uid) ?: return false
        return pkgs.any { pkg ->
            val info = runCatching { pm.getApplicationInfo(pkg, PackageManager.ApplicationInfoFlags.of(0)) }.getOrNull()
            info != null && info.flags and (ApplicationInfo.FLAG_SYSTEM or ApplicationInfo.FLAG_UPDATED_SYSTEM_APP) != 0
        }
    }
}
