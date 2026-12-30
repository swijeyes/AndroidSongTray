// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android

import android.app.Application
import android.content.Context

/** Opens the library once per process; the UI and the playback service share it. */
class XTunesApp : Application() {
    val library: Library by lazy { Library(this) }

    override fun onCreate() {
        super.onCreate()
        LibrarySync.start(this)
    }
}

val Context.library: Library get() = (applicationContext as XTunesApp).library
