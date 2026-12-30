// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.playback

import android.os.Bundle
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService.LibraryParams
import androidx.media3.session.MediaLibraryService.MediaLibrarySession
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSession.MediaItemsWithStartPosition
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import app.xtunes.android.Callers
import app.xtunes.android.Library
import app.xtunes.android.library
import app.xtunes.core.PlayRequest
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.guava.future
import kotlinx.coroutines.withContext

/**
 * The browse tree, search and "play …" requests for Android Auto and other
 * controllers. The tree itself lives in the Rust core (`tree.rs`), which
 * keeps every list at most [CAP] rows long.
 */
@OptIn(UnstableApi::class)
class LibraryCallback(private val service: PlaybackService) : MediaLibrarySession.Callback {
    private val core get() = service.library.core
    private val scope get() = service.main

    override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
        if (!controller.isTrusted && !Callers.allowed(service, controller.uid)) {
            Log.w(Library.TAG, "refused media controller ${controller.packageName} (uid ${controller.uid})")
            return MediaSession.ConnectionResult.reject()
        }
        val commands = MediaSession.ConnectionResult.DEFAULT_SESSION_AND_LIBRARY_COMMANDS.buildUpon()
        for (c in listOf(PlaybackService.CMD_SHUFFLE, PlaybackService.CMD_REPEAT, PlaybackService.CMD_LOVE, PlaybackService.CMD_PARTY)) {
            commands.add(SessionCommand(c, Bundle.EMPTY))
        }
        return MediaSession.ConnectionResult.AcceptedResultBuilder(session, controller)
            .setAvailableSessionCommands(commands.build())
            .setMediaButtonPreferences(service.buttons())
            .build()
    }

    override fun onCustomCommand(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
        customCommand: SessionCommand,
        args: Bundle,
    ): ListenableFuture<SessionResult> {
        service.handleCommand(customCommand.customAction)
        return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
    }

    override fun onGetLibraryRoot(
        session: MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        params: LibraryParams?,
    ): ListenableFuture<LibraryResult<MediaItem>> {
        val extras = Bundle().apply {
            putBoolean(SEARCH_SUPPORTED, true)
            // Defaults only: each node sets its own children's style (Items.node).
            putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
            putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
        }
        val root = MediaItem.Builder()
            .setMediaId(ROOT)
            .setMediaMetadata(
                MediaMetadata.Builder().setTitle("SongTray").setIsBrowsable(true).setIsPlayable(false)
                    .setMediaType(MediaMetadata.MEDIA_TYPE_FOLDER_MIXED).build(),
            )
            .build()
        return Futures.immediateFuture(LibraryResult.ofItem(root, LibraryParams.Builder().setExtras(extras).build()))
    }

    override fun onGetChildren(
        session: MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        parentId: String,
        page: Int,
        pageSize: Int,
        params: LibraryParams?,
    ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future(Dispatchers.IO) {
        val rootLimit = params?.extras?.getInt(MediaConstants.EXTRAS_KEY_ROOT_CHILDREN_LIMIT, 4) ?: 4
        val cap = if (parentId == ROOT) rootLimit.coerceAtLeast(1) else CAP
        val all = runCatching { core.children(parentId, cap.toUInt()) }.getOrElse {
            Log.w(Library.TAG, "children($parentId)", it)
            emptyList()
        }.take(cap)
        val (from, to) = window(page, pageSize, all.size)
        val tapToPlay = service.prefs.autoTapToPlay
        LibraryResult.ofItemList(all.subList(from, to).map { Items.node(it, tapToPlay) }, params)
    }

    override fun onGetItem(
        session: MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        mediaId: String,
    ): ListenableFuture<LibraryResult<MediaItem>> = scope.future(Dispatchers.IO) {
        val queued = mediaId.removePrefix(Items.QUEUE_PREFIX).toLongOrNull()?.takeIf { mediaId.startsWith(Items.QUEUE_PREFIX) }
        val tapToPlay = service.prefs.autoTapToPlay
        val item = runCatching {
            if (queued != null) core.track(queued)?.let(Items::track) else core.item(mediaId)?.let { Items.node(it, tapToPlay) }
        }.getOrNull()
        if (item != null) LibraryResult.ofItem(item, null) else LibraryResult.ofError(SessionError.ERROR_BAD_VALUE)
    }

    override fun onSearch(
        session: MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        query: String,
        params: LibraryParams?,
    ): ListenableFuture<LibraryResult<Void>> = scope.future(Dispatchers.IO) {
        val n = runCatching { core.searchItems(query, SEARCH_LIMIT.toUInt()).size }.getOrDefault(0)
        session.notifySearchResultChanged(browser, query, n, params)
        LibraryResult.ofVoid()
    }

    override fun onGetSearchResult(
        session: MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        query: String,
        page: Int,
        pageSize: Int,
        params: LibraryParams?,
    ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future(Dispatchers.IO) {
        val all = runCatching { core.searchItems(query, SEARCH_LIMIT.toUInt()) }.getOrDefault(emptyList())
        val (from, to) = window(page, pageSize, all.size)
        val tapToPlay = service.prefs.autoTapToPlay
        LibraryResult.ofItemList(all.subList(from, to).map { Items.node(it, tapToPlay) }, params)
    }

    /** The rows of page `page` (controller-supplied, so clamped) in a list of `size`. */
    private fun window(page: Int, pageSize: Int, size: Int): Pair<Int, Int> {
        val per = pageSize.coerceIn(1, 1000).toLong()
        val from = (page.coerceAtLeast(0) * per).coerceAtMost(size.toLong()).toInt()
        return from to (from + per).coerceAtMost(size.toLong()).toInt()
    }

    /**
     * Resolves what a controller asked to play into a request, on IO.
     * `startIndex` is the item in `items` to start from.
     */
    private fun request(items: List<MediaItem>, startIndex: Int = 0): PlayRequest? {
        val first = items.firstOrNull() ?: return null
        val rm = first.requestMetadata
        if (rm.searchQuery != null || (first.mediaId.isEmpty() && rm.extras != null)) {
            val e = rm.extras
            return core.voice(
                rm.searchQuery ?: "",
                e?.getString(android.provider.MediaStore.EXTRA_MEDIA_ARTIST),
                e?.getString(android.provider.MediaStore.EXTRA_MEDIA_ALBUM),
                e?.getString(android.provider.MediaStore.EXTRA_MEDIA_TITLE),
            )
        }
        // Several queue items (e.g. from the phone UI's own controller). The
        // start is kept on the same song when items without a track id are
        // dropped; itemsFor() trims a long list to a window around it.
        if (items.size > 1 || first.mediaId.startsWith(Items.QUEUE_PREFIX)) {
            // Only a queue's worth around the start is read (the list comes from a controller).
            val from = (startIndex - 100).coerceIn(0, (items.size - 1).coerceAtLeast(0))
            val ids = ArrayList<Long>()
            var start = 0
            items.subList(from, minOf(items.size, from + PlaybackService.MAX_QUEUE)).forEachIndexed { i, m ->
                if (from + i == startIndex) start = ids.size
                Items.trackId(m)?.let(ids::add)
            }
            return PlayRequest(ids, start.coerceAtMost((ids.size - 1).coerceAtLeast(0)).toUInt(), 0, "", "", shuffle = false, party = false)
        }
        return core.resolve(first.mediaId)
    }

    override fun onSetMediaItems(
        mediaSession: MediaSession,
        controller: MediaSession.ControllerInfo,
        mediaItems: MutableList<MediaItem>,
        startIndex: Int,
        startPositionMs: Long,
    ): ListenableFuture<MediaItemsWithStartPosition> = scope.future {
        val req = withContext(Dispatchers.IO) { runCatching { request(mediaItems, startIndex.coerceAtLeast(0)) }.getOrNull() }
        if (req == null) {
            MediaItemsWithStartPosition(emptyList(), 0, 0)
        } else {
            val (items, start) = service.itemsFor(req)
            service.began(req)
            // A position the controller gave wins over the request's (set only on resume).
            val pos = if (startPositionMs != C.TIME_UNSET && startPositionMs >= 0) startPositionMs else req.positionMs
            MediaItemsWithStartPosition(items, start, pos.coerceAtLeast(0))
        }
    }

    override fun onAddMediaItems(
        mediaSession: MediaSession,
        controller: MediaSession.ControllerInfo,
        mediaItems: MutableList<MediaItem>,
    ): ListenableFuture<MutableList<MediaItem>> = scope.future {
        // Room left in the queue, counting what is already in it.
        val room = (PlaybackService.MAX_QUEUE - service.player.mediaItemCount).coerceAtLeast(0)
        val out = ArrayList<MediaItem>()
        for (m in mediaItems.take(PlaybackService.MAX_QUEUE)) {
            if (out.size >= room) break
            val req = withContext(Dispatchers.IO) { runCatching { request(listOf(m)) }.getOrNull() } ?: continue
            // Adding a single song adds just that song, not its whole context.
            val one = if (m.mediaId.startsWith("t\u001f")) req.copy(ids = listOfNotNull(req.ids.getOrNull(req.start.toInt())), start = 0u) else req
            out.addAll(service.itemsFor(one.copy(party = false, shuffle = false)).first.take(room - out.size))
        }
        out
    }

    override fun onPlaybackResumption(
        mediaSession: MediaSession,
        controller: MediaSession.ControllerInfo,
        isForPlayback: Boolean,
    ): ListenableFuture<MediaItemsWithStartPosition> = scope.future {
        val r = service.resumeItems()
        if (r == null) {
            throw UnsupportedOperationException("nothing to resume")
        }
        MediaItemsWithStartPosition(r.first, r.second.first, r.second.second)
    }

    companion object {
        const val ROOT = "root"
        /** Longest list shown in the car; long lists are split into ranges. */
        const val CAP = 20
        const val SEARCH_LIMIT = 30
        const val SEARCH_SUPPORTED = "android.media.browse.SEARCH_SUPPORTED"
    }
}