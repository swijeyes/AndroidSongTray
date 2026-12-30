// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import app.xtunes.android.ArtProvider
import app.xtunes.android.library
import app.xtunes.android.playback.AudioPrefs
import app.xtunes.android.playback.Items
import app.xtunes.core.NameEntry
import app.xtunes.core.Track
import coil3.compose.AsyncImage
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sign

private const val SIDE_COVERS = 10

private fun NameEntry.albumKey(): String = "${artist.orEmpty()}\u001f$name"

/**
 * Full-screen landscape 3D album art carousel, ported from the iOS/desktop
 * Album Art Carousel: covers beside the center turn 68° away with floor reflections,
 * a critically damped spring settles the row, and tapping the center album flips it
 * over to reveal its playable track list.
 */
@Composable
fun AlbumCarouselScreen(player: PlayerConnection, version: ULong) {
    val ctx = LocalContext.current
    val lib = ctx.library
    val prefs = remember { AudioPrefs.get(ctx) }
    val scope = rememberCoroutineScope()
    val now by player.state.collectAsState()
    val currentTrackId = now.item?.let(Items::trackId)

    val albums by produceState(emptyList<NameEntry>(), version) {
        value = lib.io { sortedAlbums() }
    }

    val pos = remember { Animatable(0f) }
    var target by remember { mutableIntStateOf(0) }
    var initialized by remember { mutableStateOf(false) }
    var flippedIndex by remember { mutableStateOf<Int?>(null) }
    var scrubbing by remember { mutableStateOf(false) }

    // Start on the currently playing song's album, or where the carousel was last left.
    LaunchedEffect(albums) {
        if (albums.isEmpty()) return@LaunchedEffect
        if (!initialized) {
            val md = now.item?.mediaMetadata
            val curAlbum = md?.albumTitle?.toString()?.lowercase()
            val curArtist = (md?.albumArtist ?: md?.artist)?.toString()?.lowercase()
            val start = albums.indexOfFirst { a ->
                curAlbum != null && a.name.lowercase() == curAlbum &&
                    (curArtist == null || (a.artist ?: "").lowercase() == curArtist)
            }.takeIf { it >= 0 }
                ?: prefs.lastCarouselAlbum?.let { key -> albums.indexOfFirst { it.albumKey() == key }.takeIf { it >= 0 } }
                ?: 0
            target = start
            pos.snapTo(start.toFloat())
            initialized = true
        } else if (target >= albums.size) {
            target = (albums.size - 1).coerceAtLeast(0)
            pos.snapTo(target.toFloat())
        }
    }

    fun goTo(index: Int) {
        if (albums.isEmpty()) return
        val clamped = index.coerceIn(0, albums.lastIndex)
        if (clamped != target && flippedIndex != null) flippedIndex = null
        target = clamped
        prefs.setLastCarouselAlbum(albums[clamped].albumKey())
        scope.launch {
            pos.animateTo(
                targetValue = clamped.toFloat(),
                animationSpec = spring(
                    dampingRatio = Spring.DampingRatioNoBouncy,
                    stiffness = 140f,
                ),
            )
        }
    }

    BackHandler(enabled = flippedIndex != null) {
        flippedIndex = null
    }

    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .background(Color.Black)
            .safeDrawingPadding(),
    ) {
        if (albums.isEmpty()) {
            Text(
                "No albums yet.",
                color = Color(0xFF9E9E9E),
                fontSize = 17.sp,
                modifier = Modifier.align(Alignment.Center),
            )
            return@BoxWithConstraints
        }

        val density = LocalDensity.current
        val stageW = maxWidth
        val stageH = maxHeight
        val coverSize = min(stageH.value * 0.52f, stageW.value * 0.28f).coerceIn(110f, 280f).dp
        val spacing = coverSize * 0.22f
        val shift = coverSize * 0.72f
        val spacingPx = with(density) { spacing.toPx() }
        val shiftPx = with(density) { shift.toPx() }

        val center = pos.value.roundToInt().coerceIn(0, albums.lastIndex)
        val lo = max(0, center - SIDE_COVERS)
        val hi = min(albums.lastIndex, center + SIDE_COVERS)

        // Tap outside the flipped card to flip back.
        Box(
            Modifier
                .fillMaxSize()
                .pointerInput(albums.size, spacingPx, flippedIndex) {
                    if (flippedIndex != null) return@pointerInput
                    val tracker = VelocityTracker()
                    var dragStart = 0f
                    var totalDrag = 0f
                    detectHorizontalDragGestures(
                        onDragStart = {
                            tracker.resetTracking()
                            dragStart = pos.value
                            totalDrag = 0f
                        },
                        onHorizontalDrag = { change, dragAmount ->
                            change.consume()
                            tracker.addPosition(change.uptimeMillis, change.position)
                            totalDrag += dragAmount
                            val next = (dragStart - totalDrag / spacingPx).coerceIn(0f, albums.lastIndex.toFloat())
                            scope.launch { pos.snapTo(next) }
                            val rounded = next.roundToInt().coerceIn(0, albums.lastIndex)
                            if (rounded != target) target = rounded
                        },
                        onDragEnd = {
                            val vx = tracker.calculateVelocity().x / spacingPx
                            val projected = (dragStart - totalDrag / spacingPx - vx * 0.16f).roundToInt()
                            goTo(projected)
                        },
                        onDragCancel = {
                            goTo(pos.value.roundToInt())
                        },
                    )
                }
                .clickable(
                    enabled = flippedIndex != null,
                    indication = null,
                    interactionSource = remember { MutableInteractionSource() },
                ) { flippedIndex = null },
        ) {
            // 3D album art carousel stage (positioned slightly above vertical center to leave room for reflection & caption).
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(stageH * 0.78f)
                    .align(Alignment.TopCenter),
                contentAlignment = Alignment.Center,
            ) {
                for (i in lo..hi) {
                    val album = albums[i]
                    val o = i - pos.value
                    val a = min(1f, abs(o))
                    val sgn = o.sign
                    val tx = sgn * (a * shiftPx + max(0f, abs(o) - 1f) * spacingPx)
                    val rotY = -sgn * a * 68f
                    val scale = 1f - a * 0.18f
                    val isFlipped = flippedIndex == i
                    val isCenter = i == target && abs(pos.value - target) < 0.08f

                    if (!isFlipped) {
                        CoverTile(
                            album = album,
                            size = coverSize,
                            dimAlpha = (a * 0.35f).coerceIn(0f, 0.45f),
                            modifier = Modifier
                                .zIndex(-abs(o))
                                .graphicsLayer {
                                    translationX = tx
                                    rotationY = rotY
                                    scaleX = scale
                                    scaleY = scale
                                    cameraDistance = 12f * density.density
                                }
                                .clickable(
                                    indication = null,
                                    interactionSource = remember { MutableInteractionSource() },
                                ) {
                                    if (flippedIndex != null) {
                                        flippedIndex = null
                                    } else if (isCenter) {
                                        flippedIndex = i
                                    } else {
                                        goTo(i)
                                    }
                                },
                        )
                    }
                }
            }

            // Flipped-over album track list card (3D flip-in animation).
            flippedIndex?.let { idx ->
                if (idx in albums.indices) {
                    val album = albums[idx]
                    FlippedAlbumCard(
                        album = album,
                        cardWidth = min(stageW.value * 0.56f, coverSize.value * 1.65f).coerceAtLeast(280f).dp,
                        cardHeight = min(stageH.value * 0.76f, coverSize.value * 1.38f).coerceAtLeast(220f).dp,
                        currentTrackId = currentTrackId,
                        player = player,
                        onClose = { flippedIndex = null },
                        modifier = Modifier
                            .align(Alignment.Center)
                            .offset(y = (-14).dp)
                            .zIndex(100f),
                    )
                }
            }

            // Bottom metadata + playback/scrubber bar.
            val focused = albums[target.coerceIn(0, albums.lastIndex)]
            Column(
                Modifier
                    .fillMaxWidth()
                    .align(Alignment.BottomCenter)
                    .padding(horizontal = 24.dp, vertical = 6.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(
                    focused.name,
                    color = Color.White,
                    fontSize = 17.sp,
                    fontWeight = FontWeight.Bold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.Center,
                )
                Text(
                    focused.artist ?: "Unknown Artist",
                    color = Color(0xFFA0A0A8),
                    fontSize = 14.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.Center,
                )
                Row(
                    Modifier
                        .fillMaxWidth()
                        .padding(top = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (now.item != null) {
                        IconButton(
                            onClick = { player.controller?.let { if (it.isPlaying) it.pause() else it.play() } },
                            modifier = Modifier.size(38.dp),
                        ) {
                            Icon(
                                if (now.playing) Icons.Filled.Pause else Icons.Filled.PlayArrow,
                                contentDescription = "Play/Pause",
                                tint = Color.White,
                            )
                        }
                    } else {
                        Spacer(Modifier.width(38.dp))
                    }
                    if (albums.size > 1) {
                        Slider(
                            value = if (scrubbing) target.toFloat() else pos.value.coerceIn(0f, albums.lastIndex.toFloat()),
                            onValueChange = { v ->
                                scrubbing = true
                                val idx = v.roundToInt().coerceIn(0, albums.lastIndex)
                                if (idx != target) goTo(idx)
                            },
                            onValueChangeFinished = { scrubbing = false },
                            valueRange = 0f..albums.lastIndex.toFloat(),
                            colors = SliderDefaults.colors(
                                thumbColor = MaterialTheme.colorScheme.primary,
                                activeTrackColor = MaterialTheme.colorScheme.primary,
                                inactiveTrackColor = Color(0xFF404045),
                            ),
                            modifier = Modifier.weight(1f).padding(horizontal = 12.dp),
                        )
                    } else {
                        Spacer(Modifier.weight(1f))
                    }
                    Text(
                        "${target + 1} / ${albums.size}",
                        color = Color(0xFF8E8E93),
                        fontSize = 12.sp,
                        modifier = Modifier.width(56.dp),
                        textAlign = TextAlign.End,
                    )
                }
            }
        }
    }
}

/** One square album cover with a faded floor reflection underneath. */
@Composable
private fun CoverTile(
    album: NameEntry,
    size: Dp,
    dimAlpha: Float,
    modifier: Modifier = Modifier,
) {
    val artUri = remember(album.artHash) { ArtProvider.uri(album.artHash, 512) }
    Column(modifier = modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        // Main album artwork
        Box(
            Modifier
                .size(size)
                .clip(RoundedCornerShape(4.dp))
                .background(Color(0xFF26262A)),
            contentAlignment = Alignment.Center,
        ) {
            if (artUri != null) {
                AsyncImage(
                    model = artUri,
                    contentDescription = album.name,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                Column(
                    Modifier.padding(12.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Icon(Icons.Filled.MusicNote, null, tint = Color(0xFF6E6E75), modifier = Modifier.size(40.dp))
                    Spacer(Modifier.height(6.dp))
                    Text(
                        album.name,
                        color = Color(0xFFC0C0C6),
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                        textAlign = TextAlign.Center,
                    )
                }
            }
            if (dimAlpha > 0.01f) {
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = dimAlpha)))
            }
        }

        // Subtle floor reflection directly below the cover
        Box(
            Modifier
                .padding(top = 1.dp)
                .size(width = size, height = size * 0.34f)
                .graphicsLayer {
                    compositingStrategy = CompositingStrategy.Offscreen
                }
                .drawWithContent {
                    drawContent()
                    drawRect(
                        brush = Brush.verticalGradient(
                            0f to Color.Black.copy(alpha = 0.30f),
                            0.75f to Color.Transparent,
                            1f to Color.Transparent,
                        ),
                        blendMode = BlendMode.DstIn,
                    )
                },
        ) {
            if (artUri != null) {
                AsyncImage(
                    model = artUri,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier
                        .size(size)
                        .graphicsLayer { scaleY = -1f },
                )
            } else {
                Box(
                    Modifier
                        .size(size)
                        .background(Color(0xFF26262A)),
                )
            }
        }
    }
}

/** The flipped-over album card showing all songs in the album, ready to play. */
@Composable
private fun FlippedAlbumCard(
    album: NameEntry,
    cardWidth: Dp,
    cardHeight: Dp,
    currentTrackId: Long?,
    player: PlayerConnection,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val lib = LocalContext.current.library
    val artist = album.artist ?: ""
    val node = remember(artist, album.name) { Nodes.album(artist, album.name) }
    val tracks by produceState(emptyList<Track>(), artist, album.name) {
        val ids = lib.io { albumTrackIds(artist, album.name) }
        value = if (ids.isEmpty()) emptyList() else lib.io { tracks(ids) }
    }

    val key = album.albumKey()
    var revealed by remember(key) { mutableStateOf(false) }
    LaunchedEffect(key) { revealed = true }
    val flipRotation by animateFloatAsState(
        targetValue = if (revealed) 0f else -90f,
        animationSpec = tween(durationMillis = 320, easing = FastOutSlowInEasing),
        label = "album-flip",
    )
    val density = LocalDensity.current.density
    val accent = MaterialTheme.colorScheme.primary

    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surface,
        tonalElevation = 4.dp,
        shadowElevation = 16.dp,
        modifier = modifier
            .size(width = cardWidth, height = cardHeight)
            .graphicsLayer {
                rotationY = flipRotation
                cameraDistance = 12f * density
            },
    ) {
        Column(Modifier.fillMaxSize()) {
            // Card header: tap title to flip back, or tap Play to play the whole album.
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceVariant)
                    .clickable(onClick = onClose)
                    .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(
                        album.name,
                        fontWeight = FontWeight.Bold,
                        fontSize = 15.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        artist.ifEmpty { "Unknown Artist" },
                        fontSize = 12.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(
                    onClick = { player.play(Nodes.playAll(node)) },
                    modifier = Modifier.size(34.dp),
                ) {
                    Icon(Icons.Filled.PlayArrow, "Play Album", tint = accent)
                }
                IconButton(onClick = onClose, modifier = Modifier.size(34.dp)) {
                    Icon(Icons.Filled.Close, "Flip back", tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                }
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outline)

            LazyColumn(Modifier.fillMaxSize()) {
                itemsIndexed(tracks, key = { i, t -> "$i:${t.id}" }) { i, t ->
                    val playing = currentTrackId != null && t.id == currentTrackId
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clickable(enabled = t.playable && !t.missing) {
                                player.play(Nodes.track(t.id, node))
                            }
                            .padding(horizontal = 14.dp, vertical = 9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            "${t.trackNo ?: (i + 1)}.",
                            fontSize = 13.sp,
                            color = if (playing) accent else MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.width(28.dp),
                        )
                        Text(
                            t.title,
                            fontSize = 14.sp,
                            fontWeight = if (playing) FontWeight.Bold else FontWeight.Normal,
                            color = when {
                                !t.playable || t.missing -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f)
                                playing -> accent
                                else -> MaterialTheme.colorScheme.onSurface
                            },
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            formatTime(t.durationMs),
                            fontSize = 12.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        if (playing) {
                            Spacer(Modifier.width(6.dp))
                            Icon(
                                Icons.AutoMirrored.Filled.VolumeUp,
                                contentDescription = "Playing",
                                tint = accent,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                    HorizontalDivider(
                        modifier = Modifier.padding(start = 14.dp),
                        thickness = 0.5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                }
            }
        }
    }
}
