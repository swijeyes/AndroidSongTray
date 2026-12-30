// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.QueueMusic
import androidx.compose.material.icons.automirrored.filled.Sort
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.DragHandle
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Shuffle
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.AssistChipDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import app.xtunes.android.ArtProvider
import app.xtunes.android.Library
import app.xtunes.android.library
import app.xtunes.android.playback.Items
import app.xtunes.core.NameEntry
import app.xtunes.core.PlaylistEntry
import app.xtunes.core.Track
import coil3.compose.AsyncImage
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

// ------------------------------------------------------------ track lists

/** Track rows fetched a page at a time for whatever is on screen. */
class RowCache(private val ids: List<Long>, private val lib: Library, private val scope: CoroutineScope) {
    private val rows = mutableStateMapOf<Long, Track>()
    private val requested = HashSet<Int>()

    fun get(index: Int): Track? {
        val id = ids.getOrNull(index) ?: return null
        rows[id]?.let { return it }
        val page = index / PAGE
        if (requested.add(page)) {
            scope.launch {
                val slice = ids.subList(page * PAGE, minOf(ids.size, (page + 1) * PAGE))
                val got = withContext(Dispatchers.IO) { runCatching { lib.core.tracks(slice) }.getOrDefault(emptyList()) }
                got.forEach { rows[it.id] = it }
            }
        }
        return null
    }

    companion object {
        const val PAGE = 100
    }
}

fun formatTime(ms: Long): String {
    val s = ms / 1000
    return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, (s / 60) % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
}

/**
 * A long list of songs. Tapping a song plays the whole list from there
 * (`context` is the list's browse node); long-press opens a menu.
 */
@Composable
fun TrackList(
    modifier: Modifier,
    player: PlayerConnection,
    ids: List<Long>,
    context: String,
    playlistId: Long? = null,
    numbered: Boolean = false,
    onRemoved: (() -> Unit)? = null,
    header: (LazyListScope.() -> Unit)? = null,
) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    val cache = remember(ids) { RowCache(ids, lib, scope) }
    val state = rememberLazyListState()
    val now by player.state.collectAsState()
    val currentId = now.item?.let(Items::trackId)
    Box(modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface)) {
        LazyColumn(state = state, modifier = Modifier.fillMaxSize()) {
            header?.invoke(this)
            items(ids.size, key = { "$it:${ids[it]}" }) { i ->
                val t = cache.get(i)
                val playing = currentId != null && ids[i] == currentId
                TrackRow(
                    t = t,
                    playing = playing,
                    numbered = numbered,
                    onClick = { player.play(Nodes.track(ids[i], context)) },
                ) { close ->
                    TrackMenu(t, player, close, removeFromPlaylist = playlistId?.let { pid ->
                        {
                            scope.launch {
                                lib.io { removeFromPlaylist(pid, listOf(i.toUInt())) }
                                onRemoved?.invoke()
                            }
                        }
                    })
                }
                HorizontalDivider(
                    modifier = Modifier.padding(start = 16.dp),
                    thickness = 0.5.dp,
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
            }
        }
        if (ids.size > 60) FastScroller(state, ids.size + (if (header != null) 1 else 0))
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TrackRow(
    t: Track?,
    playing: Boolean = false,
    numbered: Boolean = false,
    onClick: () -> Unit,
    menu: @Composable (close: () -> Unit) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    Box {
        ListItem(
            modifier = Modifier.combinedClickable(onClick = onClick, onLongClick = { open = true }),
            colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
            headlineContent = {
                Text(
                    t?.title ?: " ",
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    fontWeight = if (playing) FontWeight.SemiBold else FontWeight.Normal,
                    color = if (playing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                )
            },
            supportingContent = {
                Text(
                    listOfNotNull(t?.artist, t?.album).joinToString(" — "),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            },
            leadingContent = {
                if (numbered) {
                    Box(Modifier.width(28.dp), contentAlignment = Alignment.CenterStart) {
                        Text(
                            t?.trackNo?.toString() ?: "",
                            style = MaterialTheme.typography.bodyMedium,
                            color = if (playing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    Art(t?.artHash, 44)
                }
            },
            trailingContent = {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        t?.let { formatTime(it.durationMs) } ?: "",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (playing) {
                        Icon(
                            Icons.AutoMirrored.Filled.VolumeUp,
                            contentDescription = "Playing",
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            },
        )
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) { menu { open = false } }
    }
}

@Composable
private fun TrackMenu(t: Track?, player: PlayerConnection, close: () -> Unit, removeFromPlaylist: (() -> Unit)?) {
    t ?: return
    var addTo by remember { mutableStateOf(false) }
    val single = Nodes.track(t.id, Nodes.MUSIC)
    DropdownMenuItem(text = { Text("Play Next") }, onClick = { player.enqueue(single, next = true); close() })
    DropdownMenuItem(text = { Text("Add to Up Next") }, onClick = { player.enqueue(single, next = false); close() })
    DropdownMenuItem(text = { Text("Add to Playlist…") }, onClick = { addTo = true })
    DropdownMenuItem(text = { Text("Play Album") }, onClick = { player.play(Nodes.playAll(Nodes.album(t.groupArtist, t.album ?: "Unknown Album"))); close() })
    if (removeFromPlaylist != null) {
        DropdownMenuItem(text = { Text("Remove from Playlist") }, onClick = { removeFromPlaylist(); close() })
    }
    if (addTo) AddToPlaylistDialog(listOf(t.id)) { addTo = false; close() }
}

@Composable
fun AddToPlaylistDialog(ids: List<Long>, onDone: () -> Unit) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    val lists by produceState(emptyList<PlaylistEntry>()) { value = lib.io { playlists() }.filter { it.kind == "static" } }
    var newName by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDone,
        title = { Text("Add to Playlist") },
        text = {
            LazyColumn {
                items(lists, key = { it.id }) { p ->
                    ListItem(
                        headlineContent = { Text(p.name) },
                        modifier = Modifier.combinedClickableCompat {
                            scope.launch { lib.io { addToPlaylist(p.id, ids) }; onDone() }
                        },
                    )
                }
                item {
                    OutlinedTextField(newName, { newName = it }, label = { Text("New playlist") }, singleLine = true)
                }
            }
        },
        confirmButton = {
            TextButton(enabled = newName.isNotBlank(), onClick = {
                scope.launch { lib.io { createPlaylist(newName.trim(), null, ids) }; onDone() }
            }) { Text("Create") }
        },
        dismissButton = { TextButton(onClick = onDone) { Text("Cancel") } },
    )
}

@OptIn(ExperimentalFoundationApi::class)
fun Modifier.combinedClickableCompat(onLongClick: (() -> Unit)? = null, onClick: () -> Unit) =
    this.combinedClickable(onClick = onClick, onLongClick = onLongClick)

/** A thumb strip on the right edge: drag to jump anywhere in a long list. */
@Composable
fun FastScroller(state: LazyListState, count: Int) {
    val scope = rememberCoroutineScope()
    var height by remember { mutableStateOf(1f) }
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.CenterEnd) {
        Box(
            Modifier
                .width(28.dp)
                .fillMaxHeight()
                .pointerInput(count) {
                    height = size.height.toFloat()
                    detectVerticalDragGestures { change, _ ->
                        val f = (change.position.y / height).coerceIn(0f, 1f)
                        scope.launch { state.scrollToItem((f * (count - 1)).toInt()) }
                    }
                },
        ) {
            val frac = if (count > 1) state.firstVisibleItemIndex / (count - 1).toFloat() else 0f
            Box(
                Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = with(LocalDensity.current) { (frac * 0.94f * height).toDp() }, end = 4.dp)
                    .size(width = 6.dp, height = 40.dp)
                    .clip(RoundedCornerShape(3.dp))
                    .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
            )
        }
    }
}

@Composable
fun Art(hash: String?, size: Int, modifier: Modifier = Modifier) {
    val m = modifier.size(size.dp).clip(RoundedCornerShape(6.dp))
    if (hash.isNullOrEmpty()) {
        Box(m.background(MaterialTheme.colorScheme.surfaceContainerHighest), contentAlignment = Alignment.Center) {
            Icon(Icons.Filled.MusicNote, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    } else {
        AsyncImage(
            model = ArtProvider.uri(hash, if (size <= 64) 128 else 256),
            contentDescription = null,
            contentScale = ContentScale.Crop,
            modifier = m,
        )
    }
}

// ------------------------------------------------------------------ tabs

@Composable
fun SongsScreen(modifier: Modifier, player: PlayerConnection, version: ULong) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    var sortTick by remember { mutableStateOf(0) }
    val sort by produceState("name", sortTick) { value = lib.io { songSort() } }
    val ids by produceState(emptyList<Long>(), version, sortTick) { value = lib.io { librarySongIds() } }
    val scan by lib.scan.collectAsState()
    if (ids.isEmpty()) {
        EmptyLibrary(modifier, scan?.let { "${it.phase} · ${it.done}/${it.total}" })
        return
    }
    TrackList(modifier, player, ids, Nodes.MUSIC, header = {
        item {
            Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton(onClick = { player.play(Nodes.SHUFFLE_ALL) }) {
                    Icon(Icons.Filled.Shuffle, null); Spacer(Modifier.width(6.dp)); Text("Shuffle All")
                }
                FilledTonalButton(onClick = { player.play(Nodes.PARTY) }) { Text("Party Mix") }
            }
            Row(Modifier.padding(start = 16.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("${ids.size} songs", style = MaterialTheme.typography.labelMedium)
                Spacer(Modifier.weight(1f))
                SortButton(sort, SONG_SORTS) { scope.launch { lib.io { setSongSort(it) }; sortTick++ } }
            }
        }
    })
}

private val SONG_SORTS = listOf("name" to "A–Z", "album" to "Album", "dateAdded" to "Recently Added", "playCount" to "Most Played")
private val ALBUM_SORTS = listOf("name" to "A–Z", "dateAdded" to "Recently Added")
private val PLAYLIST_SORTS = listOf("name" to "A–Z", "created" to "Date Created", "manual" to "Manual")

/** A "sort by" button showing the current choice; `options` are (key, label). */
@Composable
fun SortButton(current: String, options: List<Pair<String, String>>, onPick: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        TextButton(onClick = { open = true }) {
            Icon(Icons.AutoMirrored.Filled.Sort, null); Spacer(Modifier.width(6.dp))
            Text(options.firstOrNull { it.first == current }?.second ?: "Sort")
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            options.forEach { (key, label) ->
                DropdownMenuItem(
                    text = { Text(label) },
                    onClick = { open = false; if (key != current) onPick(key) },
                    trailingIcon = { if (key == current) Icon(Icons.Filled.Check, null) },
                )
            }
        }
    }
}

@Composable
private fun EmptyLibrary(modifier: Modifier, progress: String?) {
    Column(modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
        Text("No songs yet", style = MaterialTheme.typography.titleMedium)
        Text(progress ?: "Add your music folder in Settings, then update the library.", Modifier.padding(top = 8.dp))
    }
}

@Composable
fun AlbumsScreen(modifier: Modifier, version: ULong, onOpen: (NameEntry) -> Unit) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    var sortTick by remember { mutableStateOf(0) }
    val sort by produceState("name", sortTick) { value = lib.io { albumSort() } }
    val albums by produceState(emptyList<NameEntry>(), version, sortTick) { value = lib.io { sortedAlbums() } }
    AlbumGrid(modifier, albums, showArtist = true, onOpen = onOpen) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("${albums.size} albums", Modifier.padding(start = 8.dp), style = MaterialTheme.typography.labelMedium)
            Spacer(Modifier.weight(1f))
            SortButton(sort, ALBUM_SORTS) { scope.launch { lib.io { setAlbumSort(it) }; sortTick++ } }
        }
    }
}

@Composable
fun AlbumGrid(modifier: Modifier, albums: List<NameEntry>, showArtist: Boolean, onOpen: (NameEntry) -> Unit, header: (@Composable () -> Unit)? = null) {
    LazyVerticalGrid(GridCells.Adaptive(150.dp), modifier.fillMaxSize(), contentPadding = androidx.compose.foundation.layout.PaddingValues(8.dp)) {
        if (header != null) item(span = { androidx.compose.foundation.lazy.grid.GridItemSpan(maxLineSpan) }) { header() }
        items(albums, key = { "${it.artist}\u001f${it.name}" }) { a ->
            Column(Modifier.padding(8.dp).combinedClickableCompat { onOpen(a) }) {
                Art(a.artHash, 150, Modifier.fillMaxWidth().aspectRatio(1f))
                Text(a.name, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.Medium, modifier = Modifier.padding(top = 4.dp))
                Text(
                    if (showArtist) a.artist ?: "" else a.year?.toString() ?: "",
                    maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall,
                )
            }
        }
    }
}

@Composable
fun ArtistsScreen(modifier: Modifier, version: ULong, onOpen: (String) -> Unit) {
    val lib = LocalContext.current.library
    val artists by produceState(emptyList<NameEntry>(), version) { value = lib.io { artists() } }
    val state = rememberLazyListState()
    Box(modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface)) {
        LazyColumn(state = state) {
            items(artists, key = { it.name }) { a ->
                ListItem(
                    modifier = Modifier.combinedClickableCompat { onOpen(a.name) },
                    colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
                    headlineContent = { Text(a.name, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.Medium) },
                    supportingContent = { Text("${a.count} songs", color = MaterialTheme.colorScheme.onSurfaceVariant) },
                    leadingContent = { Art(a.artHash, 52) },
                )
                HorizontalDivider(
                    modifier = Modifier.padding(start = 16.dp),
                    thickness = 0.5.dp,
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
            }
        }
        if (artists.size > 60) FastScroller(state, artists.size)
    }
}

@Composable
fun ArtistScreen(modifier: Modifier, player: PlayerConnection, artist: String, version: ULong, onAlbum: (String) -> Unit) {
    val lib = LocalContext.current.library
    val albums by produceState(emptyList<NameEntry>(), artist, version) { value = lib.io { albumsByArtist(artist) } }
    AlbumGrid(modifier, albums, showArtist = false, onOpen = { onAlbum(it.name) }) {
        Row(Modifier.padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilledTonalButton(onClick = { player.play(Nodes.playAll(Nodes.artist(artist))) }) {
                Icon(Icons.Filled.Shuffle, null); Spacer(Modifier.width(6.dp)); Text("Shuffle")
            }
            PinChip(Nodes.artist(artist))
        }
    }
}

@Composable
fun PinChip(node: String) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    var pinned by remember(node) { mutableStateOf(false) }
    LaunchedEffect(node) { pinned = lib.io { pinned() }.contains(node) }
    AssistChip(
        onClick = { scope.launch { pinned = lib.io { setPinned(node, !pinned) }.contains(node) } },
        label = { Text(if (pinned) "Pinned in car" else "Pin to car") },
        leadingIcon = { Icon(Icons.Filled.PushPin, null) },
        colors = if (pinned) {
            AssistChipDefaults.assistChipColors(
                containerColor = MaterialTheme.colorScheme.primaryContainer,
                labelColor = MaterialTheme.colorScheme.onPrimaryContainer,
                leadingIconContentColor = MaterialTheme.colorScheme.onPrimaryContainer,
            )
        } else {
            AssistChipDefaults.assistChipColors()
        },
    )
}

@Composable
fun AlbumScreen(modifier: Modifier, player: PlayerConnection, artist: String, album: String, version: ULong) {
    val lib = LocalContext.current.library
    val node = Nodes.album(artist, album)
    val ids by produceState(emptyList<Long>(), node, version) { value = lib.io { albumTrackIds(artist, album) } }
    val first by produceState<Track?>(null, ids) { value = ids.firstOrNull()?.let { id -> lib.io { track(id) } } }
    TrackList(modifier, player, ids, node, numbered = true, header = {
        item {
            Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                Art(first?.artHash, 120)
                Column(Modifier.padding(start = 16.dp)) {
                    Text(album, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, maxLines = 2)
                    Text(artist, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.primary)
                    Text(
                        listOfNotNull(first?.year?.toString(), "${ids.size} songs").joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) {
                        FilledTonalButton(onClick = { player.play(Nodes.playAll(node)) }) { Icon(Icons.Filled.PlayArrow, null) }
                        FilledTonalButton(onClick = { player.play(Nodes.shuffle(node)) }) { Icon(Icons.Filled.Shuffle, null) }
                    }
                    PinChip(node)
                }
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
        }
    })
}

@Composable
fun PlaylistsScreen(modifier: Modifier, player: PlayerConnection, version: ULong, go: (Screen) -> Unit) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    var tick by remember { mutableStateOf(0) }
    var lists by remember { mutableStateOf(emptyList<PlaylistEntry>()) }
    LaunchedEffect(version, tick) { lists = lib.io { playlists() } }
    val sort by produceState("name", tick) { value = lib.io { playlistSort() } }
    var creating by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf<PlaylistEntry?>(null) }
    val byId = remember(lists) { lists.associateBy { it.id } }

    // The order within each folder (null = top level). Folders come first
    // when sorting by name or date; `playlists()` is already in manual order.
    val siblings = remember(lists, sort) {
        lists.groupBy { it.parentId }.mapValues { (_, v) ->
            when (sort) {
                "name" -> v.sortedWith(compareBy({ it.kind != "folder" }, { it.name.lowercase() }))
                "created" -> v.sortedWith(compareBy({ it.kind != "folder" }, { -it.id }))
                else -> v
            }.map { it.id }
        }
    }
    // While dragging (manual order), the rearranged order not yet saved.
    var dragOrder by remember { mutableStateOf<Map<Long?, List<Long>>?>(null) }
    var dragging by remember { mutableStateOf<Long?>(null) }
    var dragOffset by remember { mutableStateOf(0f) }
    var rowHeight by remember { mutableStateOf(1f) }
    val order = dragOrder ?: siblings

    // Folders first-level, children indented beneath their folder.
    val ordered = remember(order, byId) {
        val out = ArrayList<Pair<PlaylistEntry, Int>>()
        fun add(parent: Long?, depth: Int) {
            order[parent].orEmpty().forEach { id ->
                val p = byId[id] ?: return@forEach
                out.add(p to depth)
                if (p.kind == "folder") add(p.id, depth + 1)
            }
        }
        add(null, 0)
        out
    }

    /** Rows taken by a playlist, or a folder and everything inside it. */
    fun rows(id: Long, o: Map<Long?, List<Long>>): Int = 1 + o[id].orEmpty().sumOf { rows(it, o) }

    fun inDragged(p: PlaylistEntry): Boolean {
        val d = dragging ?: return false
        var cur: PlaylistEntry? = p
        while (cur != null) {
            if (cur.id == d) return true
            cur = cur.parentId?.let { byId[it] }
        }
        return false
    }

    /** Swaps the dragged row with a neighbour once it has passed half of it. */
    fun step() {
        val id = dragging ?: return
        val o = dragOrder ?: return
        val parent = byId[id]?.parentId
        val cur = o[parent] ?: return
        val i = cur.indexOf(id)
        val j = if (dragOffset > 0) i + 1 else i - 1
        if (j !in cur.indices) return
        val h = rows(cur[j], o) * rowHeight
        if (kotlin.math.abs(dragOffset) < h / 2) return
        val next = cur.toMutableList().apply { this[i] = cur[j]; this[j] = id }
        dragOrder = o + (parent to next)
        dragOffset -= if (dragOffset > 0) h else -h
    }

    fun drop() {
        val id = dragging ?: return
        val o = dragOrder
        dragging = null
        dragOffset = 0f
        if (o == null) return
        val parent = byId[id]?.parentId
        scope.launch {
            val fresh = lib.io { reorderPlaylists(parent, o[parent].orEmpty()); playlists() }
            lists = fresh
            dragOrder = null
        }
    }

    LazyColumn(modifier.fillMaxSize()) {
        item {
            Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton(onClick = { player.play(Nodes.PARTY) }) { Text("Party Mix") }
                FilledTonalButton(onClick = { creating = true }) { Text("New") }
                FilledTonalButton(onClick = { go(Screen.SmartEditor(null, "")) }) { Text("New Smart") }
            }
            Row(Modifier.padding(start = 16.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (sort == "manual") Text("Drag ≡ to reorder", style = MaterialTheme.typography.labelMedium)
                Spacer(Modifier.weight(1f))
                SortButton(sort, PLAYLIST_SORTS) { scope.launch { lib.io { setPlaylistSort(it) }; tick++ } }
            }
            HorizontalDivider()
        }
        items(ordered, key = { it.first.id }) { (p, depth) ->
            var menu by remember { mutableStateOf(false) }
            val lifted = inDragged(p)
            Box(
                (if (lifted) Modifier.zIndex(1f).graphicsLayer { translationY = dragOffset } else Modifier.animateItem())
                    .onSizeChanged { rowHeight = it.height.toFloat() },
            ) {
                Column {
                    ListItem(
                        modifier = Modifier
                            .padding(start = (depth * 20).dp)
                            .combinedClickableCompat(onLongClick = { menu = true }) {
                                if (p.kind != "folder") go(Screen.Playlist(p.id, p.name, p.kind == "smart"))
                            },
                        colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
                        headlineContent = { Text(p.name) },
                        leadingContent = {
                            Icon(
                                when (p.kind) {
                                    "folder" -> Icons.Filled.Folder
                                    "smart" -> Icons.Filled.Star
                                    else -> Icons.AutoMirrored.Filled.QueueMusic
                                },
                                null,
                                tint = MaterialTheme.colorScheme.primary,
                            )
                        },
                        trailingContent = if (sort != "manual") null else {
                            {
                                Box(
                                    Modifier
                                        .size(48.dp)
                                        .pointerInput(p.id, siblings) {
                                            detectDragGestures(
                                                onDragStart = { dragOrder = siblings; dragging = p.id; dragOffset = 0f },
                                                onDragEnd = { drop() },
                                                onDragCancel = { drop() },
                                            ) { change, amount ->
                                                change.consume()
                                                dragOffset += amount.y
                                                step()
                                            }
                                        },
                                    contentAlignment = Alignment.Center,
                                ) { Icon(Icons.Filled.DragHandle, "Drag to reorder") }
                            }
                        },
                        shadowElevation = if (lifted) 6.dp else 0.dp,
                    )
                    HorizontalDivider(
                        modifier = Modifier.padding(start = (16 + depth * 20).dp),
                        thickness = 0.5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(text = { Text("Play") }, onClick = { player.play(Nodes.playAll(Nodes.playlist(p.id))); menu = false })
                    DropdownMenuItem(text = { Text("Party Mix from this") }, onClick = {
                        menu = false
                        scope.launch { app.xtunes.android.playback.PlaybackService.instance?.startParty("pl:${p.id}") }
                    })
                    DropdownMenuItem(text = { Text("Pin to car / unpin") }, onClick = {
                        menu = false
                        scope.launch {
                            val n = Nodes.playlist(p.id)
                            val on = !lib.io { pinned() }.contains(n)
                            lib.io { setPinned(n, on) }
                        }
                    })
                    if (p.kind == "smart") DropdownMenuItem(text = { Text("Edit Rules") }, onClick = { menu = false; go(Screen.SmartEditor(p.id, p.name)) })
                    if (p.parentId != null) DropdownMenuItem(text = { Text("Move Up a Folder") }, onClick = {
                        menu = false
                        val up = lists.firstOrNull { it.id == p.parentId }?.parentId
                        scope.launch { runCatching { lib.io { movePlaylist(p.id, up) } }; tick++ }
                    })
                    DropdownMenuItem(text = { Text("Rename") }, onClick = { menu = false; renaming = p })
                    DropdownMenuItem(text = { Text("Delete") }, onClick = {
                        menu = false
                        scope.launch { lib.io { deletePlaylist(p.id) }; tick++ }
                    })
                }
            }
        }
    }

    if (creating) NameDialog("New Playlist", "") { name ->
        creating = false
        if (name != null) scope.launch { lib.io { createPlaylist(name, null, emptyList()) }; tick++ }
    }
    renaming?.let { p ->
        NameDialog("Rename", p.name) { name ->
            renaming = null
            if (name != null) scope.launch { lib.io { renamePlaylist(p.id, name) }; tick++ }
        }
    }
}

@Composable
fun NameDialog(title: String, initial: String, onDone: (String?) -> Unit) {
    var text by remember { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = { onDone(null) },
        title = { Text(title) },
        text = { OutlinedTextField(text, { text = it }, singleLine = true) },
        confirmButton = { TextButton(enabled = text.isNotBlank(), onClick = { onDone(text.trim()) }) { Text("OK") } },
        dismissButton = { TextButton(onClick = { onDone(null) }) { Text("Cancel") } },
    )
}

@Composable
fun PlaylistScreen(modifier: Modifier, player: PlayerConnection, s: Screen.Playlist, version: ULong, go: (Screen) -> Unit) {
    val lib = LocalContext.current.library
    var tick by remember { mutableStateOf(0) }
    val node = Nodes.playlist(s.id)
    val ids by produceState(emptyList<Long>(), s.id, version, tick) { value = lib.io { playlistTrackIds(s.id) } }
    TrackList(
        modifier, player, ids, node,
        playlistId = if (s.smart) null else s.id,
        onRemoved = { tick++ },
        header = {
            item {
                Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    FilledTonalButton(onClick = { player.play(Nodes.playAll(node)) }) { Icon(Icons.Filled.PlayArrow, null) }
                    FilledTonalButton(onClick = { player.play(Nodes.shuffle(node)) }) { Icon(Icons.Filled.Shuffle, null) }
                    PinChip(node)
                    if (s.smart) TextButton(onClick = { go(Screen.SmartEditor(s.id, s.title)) }) { Text("Rules") }
                }
                Text("${ids.size} songs", Modifier.padding(horizontal = 16.dp), style = MaterialTheme.typography.labelMedium)
            }
        },
    )
}

@Composable
fun SearchScreen(modifier: Modifier, player: PlayerConnection, version: ULong, go: (Screen) -> Unit) {
    val lib = LocalContext.current.library
    var query by remember { mutableStateOf("") }
    var ids by remember { mutableStateOf(emptyList<Long>()) }
    var names by remember { mutableStateOf(emptyList<app.xtunes.core.BrowseItem>()) }
    LaunchedEffect(query, version) {
        delay(120)
        val q = query.trim()
        if (q.isEmpty()) { ids = emptyList(); names = emptyList(); return@LaunchedEffect }
        ids = lib.io { searchIds(q) }
        names = lib.io { searchItems(q, 8u) }.filter { it.kind != app.xtunes.core.ItemKind.TRACK }
    }
    Column(modifier.fillMaxSize()) {
        OutlinedTextField(
            query, { query = it },
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            placeholder = { Text("Songs, albums, artists, playlists") },
            singleLine = true,
        )
        TrackList(Modifier, player, ids, Nodes.search(query.trim()), header = {
            items(names, key = { it.id }) { n ->
                ListItem(
                    modifier = Modifier.combinedClickableCompat {
                        val f = n.id.split('\u001f')
                        when (f.firstOrNull()) {
                            "al" -> go(Screen.Album(f[1], f[2]))
                            "ar" -> go(Screen.Artist(f[1]))
                            "pl" -> go(Screen.Playlist(f[1].toLong(), n.title, n.subtitle == "Smart playlist"))
                        }
                    },
                    headlineContent = { Text(n.title) },
                    supportingContent = { Text(n.kind.name.lowercase().replaceFirstChar { it.uppercase() } + (n.subtitle?.let { " · $it" } ?: "")) },
                    leadingContent = { Art(n.artHash, 44) },
                )
            }
            if (names.isNotEmpty()) item { HorizontalDivider() }
        })
    }
}
