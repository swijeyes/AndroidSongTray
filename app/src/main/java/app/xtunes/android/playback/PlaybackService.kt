// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.playback

import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.CommandButton
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import app.xtunes.android.Library
import app.xtunes.android.library
import app.xtunes.android.ui.MainActivity
import app.xtunes.core.PlayRequest
import app.xtunes.core.SavedQueue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Plays the queue and publishes the library to media browsers (Android
 * Auto, the system media controls, Bluetooth). Runs without the activity.
 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaLibraryService() {
    lateinit var player: ExoPlayer
        private set
    lateinit var prefs: AudioPrefs
        private set
    private var session: MediaLibrarySession? = null
    val main = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val lib: Library get() = library

    /** Party Mix source (`music` or `pl:<id>`) while Party Mix is playing. */
    var partySource: String? = null
        private set
    /** What the current queue was started from, saved for resume. */
    private var queueSource: String = ""
    private var countedIndex = -1
    private var consecutiveErrors = 0
    private var ticker: Job? = null

    override fun onCreate() {
        super.onCreate()
        prefs = AudioPrefs.get(this)
        val audioAttributes = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MUSIC)
            .build()
        // The renderers factory adds ReplayGain and the EQ.
        player = ExoPlayer.Builder(this, XtRenderersFactory(this, prefs))
            .setAudioAttributes(audioAttributes, prefs.handleAudioFocus)         // on: requests audio focus so the car (Android Auto) routes our audio and Bluetooth hands off cleanly; off keeps playing over other audio
            .setHandleAudioBecomingNoisy(true)                                    // pauses when headphones/earbuds are unplugged
            .setWakeMode(C.WAKE_MODE_LOCAL)                                       // holds a wake lock so music plays with the screen off
            .build()
        player.repeatMode = prefs.repeatMode
        player.addListener(QueueKeeper())
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        session = MediaLibrarySession.Builder(this, player, LibraryCallback(this))
            .setSessionActivity(open)
            .setMediaButtonPreferences(buttons())
            .build()
        instance = this
    }

    /** Applies the "pause for other audio" setting to the running player. */
    fun applyAudioFocus() {
        player.setAudioAttributes(player.audioAttributes, prefs.handleAudioFocus)
    }

    /** Tells connected browsers (Android Auto) to refresh their browse tree. */
    fun notifyTreeChanged() {
        val s = session ?: return
        for (parent in listOf(LibraryCallback.ROOT, "home", "artists", "albums", "playlists")) {
            s.notifyChildrenChanged(parent, Int.MAX_VALUE, null)
        }
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onTaskRemoved(rootIntent: Intent?) {
        saveQueue()
        if (!player.playWhenReady || player.mediaItemCount == 0) stopSelf()
    }

    override fun onDestroy() {
        saveQueue()
        instance = null
        session?.release()
        session = null
        player.release()
        main.cancel()
        super.onDestroy()
    }

    // ------------------------------------------------------------- queue

    /**
     * Turns a play request into queue items. Very long lists (all songs)
     * become a window of [MAX_QUEUE] around the start so the queue stays
     * light for the player and for connected controllers.
     */
    suspend fun itemsFor(req: PlayRequest): Pair<List<MediaItem>, Int> = withContext(Dispatchers.IO) {
        var ids = req.ids
        var start = req.start.toInt()
        if (req.party) {
            ids = lib.core.partyStart(req.source, PARTY_UPCOMING.toUInt())
            start = 0
        } else if (req.shuffle) {
            val first = ids.getOrNull(start)
            ids = ids.shuffled().take(MAX_QUEUE)
            start = 0
            // Keep a tapped song first.
            if (first != null && req.start > 0u) ids = (listOf(first) + (ids - first)).take(MAX_QUEUE)
        } else if (ids.size > MAX_QUEUE) {
            val from = (start - 100).coerceAtLeast(0)
            ids = ids.subList(from, (from + MAX_QUEUE).coerceAtMost(ids.size))
            start -= from
        }
        val items = lib.core.tracks(ids).filter { it.playable && !it.missing }.map(Items::track)
        val startId = ids.getOrNull(start)
        val idx = items.indexOfFirst { Items.trackId(it) == startId }.coerceAtLeast(0)
        items to idx
    }

    /** Called on the main thread once the session has set a request's items. */
    fun began(req: PlayRequest) {
        partySource = if (req.party) req.source else null
        queueSource = if (req.party) "party:${req.source}" else req.source
        prefs.shuffling = req.shuffle || player.shuffleModeEnabled
        countedIndex = -1
        consecutiveErrors = 0
        session?.setMediaButtonPreferences(buttons())
    }

    fun saveQueue() {
        if (!::player.isInitialized || player.mediaItemCount == 0) return
        val ids = (0 until player.mediaItemCount).mapNotNull { Items.trackId(player.getMediaItemAt(it)) }
        val q = SavedQueue(ids, player.currentMediaItemIndex.coerceAtLeast(0).toUInt(), player.currentPosition, queueSource)
        lib.scope.launch { runCatching { lib.core.saveQueue(q) } }
    }

    suspend fun resumeItems(): Pair<List<MediaItem>, Pair<Int, Long>>? = withContext(Dispatchers.IO) {
        val q = lib.core.loadQueue() ?: return@withContext null
        val items = lib.core.tracks(q.ids).filter { it.playable && !it.missing }.map(Items::track)
        if (items.isEmpty()) return@withContext null
        val want = q.ids.getOrNull(q.index.toInt())
        val idx = items.indexOfFirst { Items.trackId(it) == want }.coerceAtLeast(0)
        withContext(Dispatchers.Main) {
            partySource = q.source.removePrefix("party:").takeIf { q.source.startsWith("party:") }
            queueSource = q.source
        }
        items to (idx to q.positionMs)
    }

    private fun refillParty() {
        val src = partySource ?: return
        val current = player.currentMediaItemIndex
        main.launch {
            val upd = withContext(Dispatchers.IO) {
                runCatching { lib.core.partyRefresh(src, PARTY_UPCOMING.toUInt(), current.toUInt()) }.getOrNull()
            } ?: return@launch
            if (partySource != src) return@launch
            val removed = upd.removed.toInt().coerceAtMost(player.currentMediaItemIndex)
            if (removed > 0) player.removeMediaItems(0, removed)
            val have = player.mediaItemCount
            if (upd.ids.size > have) {
                val more = withContext(Dispatchers.IO) { lib.core.tracks(upd.ids.subList(have, upd.ids.size)) }
                player.addMediaItems(more.filter { it.playable && !it.missing }.map(Items::track))
            }
        }
    }

    /** Counts a play once a song passes half its length or four minutes. */
    private fun startTicker() {
        ticker?.cancel()
        ticker = main.launch {
            while (isActive) {
                delay(5_000)
                val idx = player.currentMediaItemIndex
                val dur = player.duration
                val pos = player.currentPosition
                if (idx != countedIndex && dur > 0 && (pos >= dur / 2 || pos >= 240_000)) {
                    countedIndex = idx
                    Items.trackId(player.currentMediaItem ?: continue)?.let { id ->
                        lib.scope.launch { runCatching { lib.core.recordPlay(id) } }
                    }
                }
            }
        }
    }

    private inner class QueueKeeper : Player.Listener {
        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            countedIndex = -1
            consecutiveErrors = 0
            refillParty()
            saveQueue()
            session?.setMediaButtonPreferences(buttons())
        }

        override fun onIsPlayingChanged(isPlaying: Boolean) {
            if (isPlaying) {
                consecutiveErrors = 0
                startTicker()
            } else {
                ticker?.cancel()
                saveQueue()
            }
        }

        override fun onShuffleModeEnabledChanged(shuffleModeEnabled: Boolean) {
            prefs.shuffling = shuffleModeEnabled
            session?.setMediaButtonPreferences(buttons())
        }

        override fun onRepeatModeChanged(repeatMode: Int) {
            prefs.setRepeatMode(repeatMode)
            session?.setMediaButtonPreferences(buttons())
        }

        override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
            Log.w(Library.TAG, "playback error on ${player.currentMediaItem?.mediaId}", error)
            consecutiveErrors++
            // Skip a file that can't be played rather than stopping, but stop if every track in the queue fails.
            if (player.hasNextMediaItem() && consecutiveErrors < player.mediaItemCount) {
                player.seekToNextMediaItem()
                player.prepare()
                player.play()
            }
        }
    }

    // ----------------------------------------------------- custom buttons

    fun buttons(): List<CommandButton> {
        if (!::player.isInitialized) return emptyList()
        val shuffle = CommandButton.Builder(
            if (player.shuffleModeEnabled) CommandButton.ICON_SHUFFLE_ON else CommandButton.ICON_SHUFFLE_OFF,
        ).setDisplayName("Shuffle").setSessionCommand(SessionCommand(CMD_SHUFFLE, Bundle.EMPTY))
            .setSlots(CommandButton.SLOT_OVERFLOW).build()
        val repeat = CommandButton.Builder(
            when (player.repeatMode) {
                Player.REPEAT_MODE_ALL -> CommandButton.ICON_REPEAT_ALL
                Player.REPEAT_MODE_ONE -> CommandButton.ICON_REPEAT_ONE
                else -> CommandButton.ICON_REPEAT_OFF
            },
        ).setDisplayName("Repeat").setSessionCommand(SessionCommand(CMD_REPEAT, Bundle.EMPTY))
            .setSlots(CommandButton.SLOT_OVERFLOW).build()
        val id = player.currentMediaItem?.let(Items::trackId)
        val loved = id != null && runCatching { lib.core.track(id)?.rating ?: 0 }.getOrDefault(0) >= 5
        val love = CommandButton.Builder(if (loved) CommandButton.ICON_HEART_FILLED else CommandButton.ICON_HEART_UNFILLED)
            .setDisplayName(if (loved) "Unrate" else "Rate 5 stars")
            .setSessionCommand(SessionCommand(CMD_LOVE, Bundle.EMPTY))
            .setSlots(CommandButton.SLOT_OVERFLOW).build()
        val party = CommandButton.Builder(CommandButton.ICON_RADIO)
            .setDisplayName("Party Mix")
            .setSessionCommand(SessionCommand(CMD_PARTY, Bundle.EMPTY))
            .setSlots(CommandButton.SLOT_OVERFLOW).build()
        return listOf(shuffle, repeat, love, party)
    }

    fun handleCommand(action: String) {
        when (action) {
            CMD_SHUFFLE -> player.shuffleModeEnabled = !player.shuffleModeEnabled
            CMD_REPEAT -> player.repeatMode = when (player.repeatMode) {
                Player.REPEAT_MODE_OFF -> Player.REPEAT_MODE_ALL
                Player.REPEAT_MODE_ALL -> Player.REPEAT_MODE_ONE
                else -> Player.REPEAT_MODE_OFF
            }
            CMD_LOVE -> {
                val id = player.currentMediaItem?.let(Items::trackId) ?: return
                main.launch {
                    withContext(Dispatchers.IO) {
                        val now = lib.core.track(id)?.rating ?: 0
                        lib.core.setRating(id, if (now >= 5) 0 else 5)
                    }
                    session?.setMediaButtonPreferences(buttons())
                }
            }
            CMD_PARTY -> main.launch { startParty("music") }
        }
    }

    suspend fun startParty(source: String) {
        val req = PlayRequest(emptyList(), 0u, 0, "Party Mix", source, shuffle = false, party = true)
        val (items, start) = itemsFor(req)
        if (items.isEmpty()) return
        player.setMediaItems(items, start, 0)
        began(req)
        player.prepare()
        player.play()
    }

    companion object {
        const val MAX_QUEUE = 1000
        const val PARTY_UPCOMING = 25
        const val CMD_SHUFFLE = "xt.shuffle"
        const val CMD_REPEAT = "xt.repeat"
        const val CMD_LOVE = "xt.love"
        const val CMD_PARTY = "xt.party"
        /** Set while the service runs (same process as the UI). */
        @Volatile var instance: PlaybackService? = null
            private set
    }
}
