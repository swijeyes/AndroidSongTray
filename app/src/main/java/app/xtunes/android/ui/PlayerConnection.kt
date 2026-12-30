// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import android.content.ComponentName
import android.content.Context
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import app.xtunes.android.playback.PlaybackService
import com.google.common.util.concurrent.MoreExecutors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** What the UI shows about playback. */
data class NowPlaying(
    val item: MediaItem? = null,
    val playing: Boolean = false,
    val positionMs: Long = 0,
    val durationMs: Long = 0,
    val shuffle: Boolean = false,
    val repeat: Int = Player.REPEAT_MODE_ALL,
    val index: Int = 0,
    val count: Int = 0,
)

/** A MediaController on the playback service, exposed as state. */
class PlayerConnection(context: Context, private val scope: CoroutineScope) {
    private val _state = MutableStateFlow(NowPlaying())
    val state: StateFlow<NowPlaying> = _state
    var controller: MediaController? = null
        private set
    private var poll: Job? = null

    private val listener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) = publish()
    }

    init {
        val token = SessionToken(context, ComponentName(context, PlaybackService::class.java))
        val f = MediaController.Builder(context, token).buildAsync()
        f.addListener({
            val c = runCatching { f.get() }.getOrNull() ?: return@addListener
            controller = c
            c.addListener(listener)
            publish()
        }, MoreExecutors.directExecutor())
    }

    private fun publish() {
        val c = controller ?: return
        _state.value = NowPlaying(
            item = c.currentMediaItem,
            playing = c.isPlaying,
            positionMs = c.currentPosition,
            durationMs = c.duration.coerceAtLeast(0),
            shuffle = c.shuffleModeEnabled,
            repeat = c.repeatMode,
            index = c.currentMediaItemIndex,
            count = c.mediaItemCount,
        )
        if (c.isPlaying && poll?.isActive != true) {
            poll = scope.launch(Dispatchers.Main) {
                while (isActive && controller?.isPlaying == true) {
                    _state.value = _state.value.copy(positionMs = controller?.currentPosition ?: 0)
                    delay(500)
                }
            }
        }
    }

    /** Plays a browse node (see [Nodes]); the service resolves the queue. */
    fun play(node: String) {
        val c = controller ?: return
        c.setMediaItem(MediaItem.Builder().setMediaId(node).build())
        c.prepare()
        c.play()
    }

    /** Adds a node's songs after the current one, or at the end. */
    fun enqueue(node: String, next: Boolean) {
        val c = controller ?: return
        val item = MediaItem.Builder().setMediaId(node).build()
        if (next && c.mediaItemCount > 0) c.addMediaItem(c.currentMediaItemIndex + 1, item) else c.addMediaItem(item)
        if (c.playbackState == Player.STATE_IDLE) c.prepare()
    }

    fun queue(): List<MediaItem> {
        val c = controller ?: return emptyList()
        return (0 until c.mediaItemCount).map { c.getMediaItemAt(it) }
    }

    fun release() {
        poll?.cancel()
        controller?.release()
        controller = null
    }
}

/** Browse node ids, matching the Rust tree (`tree.rs`). */
object Nodes {
    private const val SEP = '\u001f'
    private fun f(s: String) = s.replace(SEP, ' ')

    const val MUSIC = "music"
    const val SHUFFLE_ALL = "play${SEP}shuffle"
    const val PARTY = "play${SEP}party"
    fun album(artist: String, album: String) = "al$SEP${f(artist)}$SEP${f(album)}"
    fun artist(artist: String) = "ar$SEP${f(artist)}"
    fun playlist(id: Long) = "pl$SEP$id"
    fun search(q: String) = "search$SEP${f(q)}"
    fun track(id: Long, context: String) = "t$SEP$id$SEP$context"
    fun playAll(node: String) = "play$SEP$node"
    fun shuffle(node: String) = "play${SEP}shuffle$SEP$node"
}
