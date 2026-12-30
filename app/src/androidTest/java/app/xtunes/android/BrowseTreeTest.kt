// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android

import android.content.ComponentName
import androidx.media3.common.MediaItem
import androidx.media3.session.MediaBrowser
import androidx.media3.session.SessionToken
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.xtunes.android.playback.LibraryCallback
import app.xtunes.android.playback.PlaybackService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.guava.await
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Connects to the playback service as a media browser (as Android Auto
 * does) and walks the whole tree. Needs some music in the library.
 */
@RunWith(AndroidJUnit4::class)
class BrowseTreeTest {
    private val ctx = InstrumentationRegistry.getInstrumentation().targetContext

    private fun <T> onMain(block: suspend () -> T): T = runBlocking { withContext(Dispatchers.Main) { block() } }

    private fun browser(): MediaBrowser = onMain {
        MediaBrowser.Builder(ctx, SessionToken(ctx, ComponentName(ctx, PlaybackService::class.java))).buildAsync().await()
    }

    @Test
    fun treeIsShortAndComplete() {
        val b = browser()
        try {
            val root = onMain { b.getLibraryRoot(null).await().value!! }
            assertEquals(LibraryCallback.ROOT, root.mediaId)
            val tabs = onMain { b.getChildren(root.mediaId, 0, 100, null).await().value!! }
            assertEquals(listOf("Home", "Artists", "Albums", "Playlists"), tabs.map { it.mediaMetadata.title.toString() })

            val albums = mutableSetOf<String>()
            fun walk(id: String, depth: Int) {
                val kids: List<MediaItem> = onMain { b.getChildren(id, 0, 500, null).await().value!! }
                assertTrue("$id has ${kids.size} rows", kids.size <= LibraryCallback.CAP)
                for (k in kids) {
                    val md = k.mediaMetadata
                    if (md.isPlayable == true && k.mediaId.startsWith("al\u001f")) albums.add(k.mediaId)
                    if (md.isBrowsable == true && depth < 6) walk(k.mediaId, depth + 1)
                }
            }
            walk("albums", 1)
            val songs = ctx.library.core.trackCount()
            val resolved = albums.sumOf { ctx.library.core.resolve(it)?.ids?.size ?: 0 }
            assertEquals(songs.toInt(), resolved)

            // Search and "play …" by voice.
            val n = onMain {
                b.search("blue", null).await()
                b.getSearchResult("blue", 0, 50, null).await().value!!.size
            }
            assertTrue(n > 0)
            onMain {
                b.setMediaItem(MediaItem.Builder().setMediaId("").setRequestMetadata(
                    MediaItem.RequestMetadata.Builder().setSearchQuery("kinda blue").build(),
                ).build())
                b.prepare()
            }
            Thread.sleep(1500)
            val album = onMain { b.currentMediaItem?.mediaMetadata?.albumTitle?.toString() }
            assertEquals("Kind of Blue", album)
            onMain { b.stop() }
        } finally {
            onMain { b.release() }
        }
    }

    /** A list of songs starts on the chosen one, at the given position, even with junk items in it. */
    @Test
    fun startsOnChosenSongAndPosition() {
        val ids = ctx.library.core.librarySongIds().take(3)
        assertTrue("needs 3 songs", ids.size == 3)
        val b = browser()
        try {
            val items = listOf("q:${ids[0]}", "bogus", "q:${ids[1]}", "q:${ids[2]}").map { MediaItem.Builder().setMediaId(it).build() }
            onMain {
                b.setMediaItems(items, 3, 5_000)
                b.prepare()
            }
            Thread.sleep(1500)
            val (current, pos) = onMain { b.currentMediaItem?.mediaId to b.currentPosition }
            assertEquals("q:${ids[2]}", current)
            assertTrue("position $pos", pos in 4_000..7_000)
            onMain { b.stop() }
        } finally {
            onMain { b.release() }
        }
    }
}
