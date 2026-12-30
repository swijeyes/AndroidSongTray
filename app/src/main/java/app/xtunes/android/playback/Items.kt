// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.playback

import android.net.Uri
import android.os.Bundle
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.session.MediaConstants
import app.xtunes.android.ArtProvider
import app.xtunes.core.BrowseItem
import app.xtunes.core.ItemKind
import app.xtunes.core.Track
import java.io.File

/** MediaItems for the queue (tracks) and for browsing (nodes). */
object Items {
    const val RG_TG = "xt.rg.tg"
    const val RG_TP = "xt.rg.tp"
    const val RG_AG = "xt.rg.ag"
    const val RG_AP = "xt.rg.ap"
    const val TRACK_ID = "xt.track"

    /** Queue items: `q:<trackId>`. */
    const val QUEUE_PREFIX = "q:"

    fun trackId(item: MediaItem): Long? =
        item.mediaId.takeIf { it.startsWith(QUEUE_PREFIX) }?.substring(QUEUE_PREFIX.length)?.toLongOrNull()

    fun track(t: Track): MediaItem {
        val extras = Bundle().apply {
            putLong(TRACK_ID, t.id)
            t.rgTrackGain?.let { putFloat(RG_TG, it.toFloat()) }
            t.rgTrackPeak?.let { putFloat(RG_TP, it.toFloat()) }
            t.rgAlbumGain?.let { putFloat(RG_AG, it.toFloat()) }
            t.rgAlbumPeak?.let { putFloat(RG_AP, it.toFloat()) }
        }
        val md = MediaMetadata.Builder()
            .setTitle(t.title)
            .setArtist(t.artist)
            .setAlbumTitle(t.album)
            .setAlbumArtist(t.albumArtist)
            .setGenre(t.genre)
            .setTrackNumber(t.trackNo?.toInt())
            .setDiscNumber(t.discNo?.toInt())
            .setReleaseYear(t.year?.toInt())
            .setDurationMs(t.durationMs)
            .setArtworkUri(ArtProvider.uri(t.artHash, 600))
            .setUserRating(androidx.media3.common.StarRating(5, t.rating.toFloat().coerceIn(0f, 5f)).takeIf { t.rating > 0 }
                ?: androidx.media3.common.StarRating(5))
            .setIsPlayable(true)
            .setIsBrowsable(false)
            .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
            .setExtras(extras)
            .build()
        return MediaItem.Builder()
            .setMediaId("$QUEUE_PREFIX${t.id}")
            .setUri(Uri.fromFile(File(t.path)))
            .setMediaMetadata(md)
            .build()
    }

    fun node(b: BrowseItem, tapToPlay: Boolean = true): MediaItem {
        val type = when (b.kind) {
            ItemKind.ARTIST -> MediaMetadata.MEDIA_TYPE_ARTIST
            ItemKind.ALBUM -> MediaMetadata.MEDIA_TYPE_ALBUM
            ItemKind.PLAYLIST -> MediaMetadata.MEDIA_TYPE_PLAYLIST
            ItemKind.TRACK -> MediaMetadata.MEDIA_TYPE_MUSIC
            ItemKind.FOLDER, ItemKind.ACTION -> MediaMetadata.MEDIA_TYPE_FOLDER_MIXED
        }
        val browseInstead = !tapToPlay && (b.kind == ItemKind.ALBUM || b.kind == ItemKind.PLAYLIST || b.kind == ItemKind.ARTIST)
        val playable = if (browseInstead) false else b.playable
        val browsable = if (browseInstead) true else b.browsable
        val extras = Bundle()
        val childStyle = if (b.gridChildren) {
            MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM
        } else {
            MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM
        }
        extras.putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, childStyle)
        extras.putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, childStyle)
        b.group?.let { group ->
            extras.putString(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_GROUP_TITLE, group)
            val singleStyle = when (b.kind) {
                ItemKind.ALBUM, ItemKind.ARTIST -> MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM
                else -> MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM
            }
            extras.putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_SINGLE_ITEM, singleStyle)
        }
        val md = MediaMetadata.Builder()
            .setTitle(b.title)
            .setSubtitle(b.subtitle)
            .setArtist(if (b.kind == ItemKind.TRACK || b.kind == ItemKind.ALBUM) b.subtitle else null)
            .setArtworkUri(ArtProvider.uri(b.artHash, 256))
            .setIsPlayable(playable)
            .setIsBrowsable(browsable)
            .setMediaType(type)
            .setExtras(extras)
            .build()
        return MediaItem.Builder().setMediaId(b.id).setMediaMetadata(md).build()
    }
}
