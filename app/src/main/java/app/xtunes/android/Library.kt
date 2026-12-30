// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android

import android.content.Context
import android.os.Environment
import android.util.Log
import app.xtunes.core.Core
import app.xtunes.core.CoreException
import app.xtunes.core.ScanListener
import app.xtunes.core.ScanStatus
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File

/**
 * The Rust library core plus scan state. Every core call blocks, so callers
 * use [io] (or are already on a background thread).
 */
class Library(context: Context) {
    val core: Core = Core.open(File(context.filesDir, "xtunes").path)
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _scan = MutableStateFlow<ScanStatus?>(null)
    /** The running (or last) scan; null before the first. */
    val scan: StateFlow<ScanStatus?> = _scan.asStateFlow()

    private val _version = MutableStateFlow(core.libraryVersion())
    /** Changes whenever the library's contents change. */
    val version: StateFlow<ULong> = _version.asStateFlow()

    private val scanLock = Mutex()

    suspend fun <T> io(block: Core.() -> T): T = withContext(Dispatchers.IO) { core.block() }

    fun changed() {
        _version.value = core.libraryVersion()
    }

    /** Adds the default music folder the first time the app runs. */
    fun ensureDefaultFolder() {
        if (core.folders().isEmpty()) {
            @Suppress("DEPRECATION")
            val music = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC)
            if (music.isDirectory) {
                runCatching { core.addFolder(music.path, true) }
                    .onFailure { Log.w(TAG, "could not add ${music.path}", it) }
            }
        }
    }

    /** Runs a scan unless one is already running. */
    fun scanAsync(quick: Boolean) {
        scope.launch { scanNow(quick) }
    }

    suspend fun scanNow(quick: Boolean) {
        if (!scanLock.tryLock()) return
        try {
            withContext(Dispatchers.IO) {
                try {
                    core.scan(quick, object : ScanListener {
                        override fun onProgress(status: ScanStatus, changed: Boolean) {
                            _scan.value = status
                            if (changed) changed()
                        }
                    })
                } catch (e: CoreException.Busy) {
                    // Another update (a change notification) is running.
                } catch (e: CoreException) {
                    Log.e(TAG, "scan failed", e)
                }
                changed()
            }
        } finally {
            scanLock.unlock()
        }
    }

    /** Re-reads specific files after a change notification. */
    suspend fun refresh(paths: List<String>): Boolean = scanLock.withLock {
        withContext(Dispatchers.IO) {
            val r = runCatching { core.refreshPaths(paths) }.getOrElse {
                Log.w(TAG, "refresh failed", it)
                false
            }
            if (r) changed()
            r
        }
    }

    companion object {
        const val TAG = "SongTray"
    }
}
