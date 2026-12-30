// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android

import android.content.Context
import android.database.ContentObserver
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.util.Log
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.concurrent.TimeUnit

/**
 * Keeps the library up to date without the user asking:
 *
 * - a quick scan (unchanged folders skipped) when the app starts;
 * - MediaStore change notifications: the files whose MediaStore
 *   generation moved on are re-read, then a quick scan picks up additions,
 *   deletions and renames;
 * - a daily quick scan and a weekly full scan while charging.
 */
object LibrarySync {
    private const val PREFS = "sync"
    private const val KEY_GENERATION = "generation"
    private const val DEBOUNCE_MS = 3_000L

    private var pending: Job? = null
    private var started = false

    fun start(context: Context) {
        val app = context.applicationContext
        if (!Permissions.hasStorage(app)) return
        val lib = app.library
        if (started) return
        started = true
        lib.scope.launch {
            lib.ensureDefaultFolder()
            val gen = MediaStore.getGeneration(app, MediaStore.VOLUME_EXTERNAL)
            lib.scanNow(quick = true)
            val prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            if (prefs.getLong(KEY_GENERATION, -1) < 0) remember(app, gen)
        }
        observe(app)
        schedule(app)
    }

    private var observing = false

    private fun observe(context: Context) {
        if (observing) return
        observing = true
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                pending?.cancel()
                pending = context.library.scope.launch {
                    delay(DEBOUNCE_MS)
                    onMediaStoreChange(context)
                }
            }
        }
        context.contentResolver.registerContentObserver(
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, true, observer,
        )
    }

    /** Stores the highest MediaStore generation seen so far. */
    private fun remember(context: Context, generation: Long) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putLong(KEY_GENERATION, generation).apply()
    }

    private suspend fun onMediaStoreChange(context: Context) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val last = prefs.getLong(KEY_GENERATION, -1)
        val lib = context.library
        val roots = lib.io { folders() }.map { it.path }
        val paths = ArrayList<String>()
        var newest = last
        @Suppress("DEPRECATION")
        val dataCol = MediaStore.Audio.Media.DATA
        context.contentResolver.query(
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
            arrayOf(dataCol, MediaStore.MediaColumns.GENERATION_MODIFIED),
            "${MediaStore.MediaColumns.GENERATION_MODIFIED} > ?",
            arrayOf(last.toString()),
            null,
        )?.use { c ->
            val i = c.getColumnIndexOrThrow(dataCol)
            while (c.moveToNext()) {
                newest = maxOf(newest, c.getLong(1))
                val p = c.getString(i) ?: continue
                if (!p.contains("/../") && roots.any { p.startsWith("$it/") }) paths.add(p)
            }
        }
        // Re-read changed files (this catches in-place tag edits), then a
        // quick scan for additions, deletions and renames, which only
        // re-lists folders whose modification time changed.
        if (paths.isNotEmpty()) {
            Log.i(Library.TAG, "MediaStore: refreshing ${paths.size} file(s)")
            lib.refresh(paths)
        }
        lib.scanNow(quick = true)
        remember(context, newest)
    }

    private fun schedule(context: Context) {
        val wm = WorkManager.getInstance(context)
        val charging = Constraints.Builder().setRequiresCharging(true).build()
        wm.enqueueUniquePeriodicWork(
            "quick-scan",
            ExistingPeriodicWorkPolicy.KEEP,
            PeriodicWorkRequestBuilder<ScanWorker>(1, TimeUnit.DAYS).setConstraints(charging).build(),
        )
        wm.enqueueUniquePeriodicWork(
            "full-scan",
            ExistingPeriodicWorkPolicy.KEEP,
            PeriodicWorkRequestBuilder<FullScanWorker>(7, TimeUnit.DAYS).setConstraints(charging).build(),
        )
    }

    class ScanWorker(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {
        override suspend fun doWork(): Result {
            if (!Permissions.hasStorage(applicationContext)) return Result.success()
            applicationContext.library.scanNow(quick = true)
            return Result.success()
        }
    }

    class FullScanWorker(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {
        override suspend fun doWork(): Result {
            if (!Permissions.hasStorage(applicationContext)) return Result.success()
            applicationContext.library.scanNow(quick = false)
            return Result.success()
        }
    }
}

object Permissions {
    fun hasStorage(@Suppress("UNUSED_PARAMETER") context: Context): Boolean = Environment.isExternalStorageManager()
}
