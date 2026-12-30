// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.Binder
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/**
 * Serves cached album art as `content://app.xtunes.android.art/<hash>/<size>`
 * to the UI, the notification and Android Auto. Read-only; the hash is
 * validated by the core, so no other file can be reached. Only this app and
 * system apps ([Callers]) may read it.
 */
class ArtProvider : ContentProvider() {
    override fun onCreate() = true

    override fun getType(uri: Uri) = "image/jpeg"

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read-only")
        val ctx = context ?: throw FileNotFoundException(uri.toString())
        if (!Callers.allowed(ctx, Binder.getCallingUid())) throw SecurityException("not allowed")
        val seg = uri.pathSegments
        val hash = seg.getOrNull(0) ?: throw FileNotFoundException(uri.toString())
        val size = seg.getOrNull(1)?.toUIntOrNull() ?: 256u
        if (hash.length > 128) throw FileNotFoundException(uri.toString())
        val path = ctx.library.core.artFile(hash, size) ?: throw FileNotFoundException(uri.toString())
        return ParcelFileDescriptor.open(File(path), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun query(uri: Uri, p: Array<out String>?, s: String?, a: Array<out String>?, o: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, s: String?, a: Array<out String>?) = 0
    override fun update(uri: Uri, v: ContentValues?, s: String?, a: Array<out String>?) = 0

    companion object {
        const val AUTHORITY = "app.xtunes.android.art"

        fun uri(hash: String?, size: Int = 256): Uri? =
            hash?.takeIf { it.isNotEmpty() }?.let { Uri.parse("content://$AUTHORITY/$it/$size") }
    }
}
