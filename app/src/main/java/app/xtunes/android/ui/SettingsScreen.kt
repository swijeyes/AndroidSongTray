// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.os.Environment
import android.provider.DocumentsContract
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.xtunes.android.library
import app.xtunes.android.playback.AudioPrefs
import app.xtunes.android.playback.EQ_BANDS
import app.xtunes.android.playback.EQ_PRESETS
import app.xtunes.android.playback.EqParams
import app.xtunes.android.playback.RgMode
import app.xtunes.core.Folder
import app.xtunes.core.ImportResult
import kotlinx.coroutines.launch

/** A folder picked with the system picker, as a real path (primary storage only). */
private fun treeToPath(uri: Uri): String? {
    val id = DocumentsContract.getTreeDocumentId(uri) ?: return null
    val (volume, rel) = id.split(':', limit = 2).let { it[0] to it.getOrElse(1) { "" } }
    if (volume != "primary") return null
    @Suppress("DEPRECATION")
    val root = Environment.getExternalStorageDirectory().path
    return if (rel.isEmpty()) root else "$root/$rel"
}

/** A picked document's real path, where the provider reveals one. */
private fun documentToPath(uri: Uri): String? {
    val id = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull() ?: return null
    @Suppress("DEPRECATION")
    val root = Environment.getExternalStorageDirectory().path
    return when (uri.authority) {
        "com.android.externalstorage.documents" ->
            id.split(':', limit = 2).takeIf { it.size == 2 && it[0] == "primary" }?.let { "$root/${it[1]}" }
        "com.android.providers.downloads.documents" -> id.removePrefix("raw:").takeIf { id.startsWith("raw:") }
        else -> null
    }?.takeIf { !it.contains("/../") && !it.endsWith("/..") }
}

/** Reads a picked playlist file (at most 8 MB) and imports it. */
private fun importDocument(ctx: Context, uri: Uri): ImportResult {
    val cr = ctx.contentResolver
    var name = uri.lastPathSegment?.substringAfterLast('/') ?: "playlist"
    var size = -1L
    cr.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
        if (c.moveToFirst()) {
            c.getString(0)?.let { name = it }
            if (!c.isNull(1)) size = c.getLong(1)
        }
    }
    if (size > MAX_PLAYLIST_BYTES) throw IllegalArgumentException("$name is too large to be a playlist.")
    val bytes = cr.openInputStream(uri)?.use { input ->
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(64 * 1024)
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            out.write(buf, 0, n)
            if (out.size() > MAX_PLAYLIST_BYTES) throw IllegalArgumentException("$name is too large to be a playlist.")
        }
        out.toByteArray()
    } ?: throw IllegalArgumentException("Couldn't open $name.")
    return ctx.library.core.importPlaylist(name, bytes, documentToPath(uri))
}

private const val MAX_PLAYLIST_BYTES = 8L * 1024 * 1024

@Composable
private fun SectionCard(title: String, footer: String? = null, content: @Composable ColumnScope.() -> Unit) {
    Text(
        title.uppercase(),
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 28.dp, end = 28.dp, top = 20.dp, bottom = 6.dp),
    )
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
    ) {
        Column(Modifier.padding(vertical = 8.dp), content = content)
    }
    if (footer != null) {
        Text(
            footer,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(start = 28.dp, end = 28.dp, top = 6.dp),
        )
    }
}

@Composable
fun SettingsScreen(modifier: Modifier, go: (Screen) -> Unit) {
    val ctx = LocalContext.current
    val lib = ctx.library
    val scope = rememberCoroutineScope()
    var tick by remember { mutableStateOf(0) }
    var error by remember { mutableStateOf<String?>(null) }
    val folders by produceState(emptyList<Folder>(), tick) { value = lib.io { folders() } }
    val scan by lib.scan.collectAsState()
    val count by produceState(0L, scan?.phase, tick) { value = lib.io { trackCount() } }
    val prefs = remember { AudioPrefs.get(ctx) }
    var rgMode by remember { mutableStateOf(prefs.rgMode) }
    var rgPreamp by remember { mutableStateOf(prefs.rgPreamp) }
    var rgUntagged by remember { mutableStateOf(prefs.rgUntagged) }

    var importEnabled by remember { mutableStateOf(true) }
    var importToRoot by remember { mutableStateOf(false) }
    val playlistFolders by produceState(emptyList<String>(), tick) {
        value = lib.io { playlistFolders() }
        importEnabled = lib.io { importPlaylistsEnabled() }
        importToRoot = lib.io { importToRoot() }
    }
    var importMessage by remember { mutableStateOf<String?>(null) }
    val pickPlaylists = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isEmpty()) return@rememberLauncherForActivityResult
        scope.launch {
            val lines = uris.map { uri ->
                runCatching { lib.io { importDocument(ctx, uri) } }.fold(
                    { r ->
                        val what = if (r.created) "added" else "updated"
                        "“${r.name}” $what: ${r.matched} songs" + if (r.missing > 0u) ", ${r.missing} not found" else ""
                    },
                    { e -> e.message ?: "Couldn't import a file." },
                )
            }
            importMessage = lines.joinToString("\n")
            lib.changed()
        }
    }
    val pickPlaylistFolder = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        val path = uri?.let(::treeToPath) ?: return@rememberLauncherForActivityResult
        scope.launch {
            importMessage = runCatching { lib.io { addPlaylistFolder(path) } }.fold(
                { r -> "Playlist folder added: ${r.created} new, ${r.updated} updated." },
                { e -> e.message },
            )
            lib.changed()
            tick++
        }
    }

    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        val path = uri?.let(::treeToPath) ?: return@rememberLauncherForActivityResult
        scope.launch {
            error = runCatching { lib.io { addFolder(path, true) } }.exceptionOrNull()?.message
            tick++
            if (error == null) lib.scanNow(quick = true)
        }
    }

    Column(
        modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .verticalScroll(rememberScrollState()),
    ) {
        SectionCard(
            title = "Library",
            footer = "New and changed files are picked up automatically. Update Library skips folders that haven't changed; Full Rescan re-checks every file.",
        ) {
            folders.forEach { f ->
                ListItem(
                    colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
                    headlineContent = { Text(f.path) },
                    trailingContent = {
                        IconButton(onClick = {
                            scope.launch {
                                error = runCatching { lib.io { removeFolder(f.id) } }.exceptionOrNull()?.message
                                lib.changed()
                                tick++
                            }
                        }) { Icon(Icons.Filled.Delete, "Remove", tint = MaterialTheme.colorScheme.primary) }
                    },
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = { pick.launch(null) }) { Text("Add Folder…") }
                Button(onClick = { lib.scanAsync(quick = true) }) { Text("Update Library") }
            }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = { lib.scanAsync(quick = false) }) { Text("Full Rescan") }
                if (scan?.phase == "walking" || scan?.phase == "reading") {
                    OutlinedButton(onClick = { lib.core.cancelScan() }) { Text("Stop") }
                }
            }
            scan?.let { s ->
                val running = s.phase == "walking" || s.phase == "reading"
                if (running && s.total > 0u) {
                    LinearProgressIndicator(
                        progress = { (s.done.toFloat() / s.total.toFloat()).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                    )
                }
                Text(
                    when {
                        running -> "${s.phase.replaceFirstChar { it.uppercase() }}… ${s.done}/${s.total}"
                        else -> "Last update: ${s.added} added, ${s.updated} updated, ${s.removed} removed in ${s.elapsedMs} ms" +
                            if (s.playlistsAdded + s.playlistsUpdated > 0u) {
                                "; playlists: ${s.playlistsAdded} new, ${s.playlistsUpdated} updated"
                            } else {
                                ""
                            }
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 2.dp),
                )
            }
            Text("$count songs", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
        }

        SectionCard(
            title = "Playlists from VLC",
            footer = "Imports VLC playlist files (.xspf, .m3u, .m3u8, .pls), including ones saved by VLC on a computer: songs are " +
                "matched by their folder and file names. Imported playlists go in the “Imported” folder (or the top level of " +
                "Playlists, if chosen above) and follow later changes to their files.",
        ) {
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Import playlists found in music folders when scanning", Modifier.weight(1f))
                Switch(importEnabled, { on ->
                    importEnabled = on
                    scope.launch { lib.io { setImportPlaylistsEnabled(on) } }
                })
            }
            HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Put new playlists at the top level instead of the “Imported” folder", Modifier.weight(1f))
                Switch(importToRoot, { on ->
                    importToRoot = on
                    scope.launch { lib.io { setImportToRoot(on) } }
                })
            }
            playlistFolders.forEach { path ->
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                ListItem(
                    colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surface),
                    headlineContent = { Text(path) },
                    supportingContent = { Text("Checked on every scan") },
                    trailingContent = {
                        IconButton(onClick = {
                            scope.launch {
                                lib.io { removePlaylistFolder(path) }
                                tick++
                            }
                        }) { Icon(Icons.Filled.Delete, "Remove", tint = MaterialTheme.colorScheme.primary) }
                    },
                )
            }
            HorizontalDivider(modifier = Modifier.padding(start = 16.dp, top = 4.dp, bottom = 8.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = { pickPlaylists.launch(arrayOf("*/*")) }) { Text("Import Files…") }
                OutlinedButton(onClick = { pickPlaylistFolder.launch(null) }) { Text("Add Playlist Folder…") }
            }
            OutlinedButton(
                onClick = {
                    scope.launch {
                        importMessage = runCatching { lib.io { moveImportedUp() } }.fold(
                            { n -> if (n == 0u) "Nothing in the “Imported” folder to move." else "Moved $n out of the “Imported” folder." },
                            { e -> e.message },
                        )
                        lib.changed()
                    }
                },
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            ) { Text("Move Imported Playlists Up") }
            importMessage?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
            }
        }

        SectionCard(
            title = "Display",
            footer = "Turn your phone sideways to browse albums in a 3D album art carousel. Tap the center album to flip it over and play songs.",
        ) {
            var albumCarousel by remember { mutableStateOf(prefs.albumCarouselInLandscape) }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Album art carousel in landscape", Modifier.weight(1f))
                Switch(albumCarousel, { on ->
                    albumCarousel = on
                    prefs.setAlbumCarouselInLandscape(on)
                })
            }
        }

        SectionCard(
            title = "Playback",
            footer = "When off, SongTray keeps playing at full volume over other sounds — which can stop audio from routing to a car (Android Auto) or Bluetooth. Leave on for car playback.",
        ) {
            var audioFocus by remember { mutableStateOf(prefs.handleAudioFocus) }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Pause or lower the volume for other audio (calls, navigation, other apps)", Modifier.weight(1f))
                Switch(audioFocus, { on ->
                    audioFocus = on
                    prefs.setHandleAudioFocus(on)
                    app.xtunes.android.playback.PlaybackService.instance?.applyAudioFocus()
                })
            }
        }

        SectionCard(title = "Volume Levelling (ReplayGain)") {
            var modeMenu by remember { mutableStateOf(false) }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Mode", Modifier.width(120.dp))
                OutlinedButton(onClick = { modeMenu = true }) { Text(rgMode.label()) }
                DropdownMenu(modeMenu, { modeMenu = false }) {
                    RgMode.entries.forEach { m ->
                        DropdownMenuItem(text = { Text(m.label()) }, onClick = {
                            rgMode = m; modeMenu = false
                            prefs.setReplayGain(rgMode, rgPreamp, rgUntagged)
                        })
                    }
                }
            }
            DbSlider("Pre-amp", rgPreamp, -15f, 15f) { rgPreamp = it; prefs.setReplayGain(rgMode, rgPreamp, rgUntagged) }
            DbSlider("Untagged songs", rgUntagged, -15f, 15f) { rgUntagged = it; prefs.setReplayGain(rgMode, rgPreamp, rgUntagged) }
        }

        SectionCard(title = "Equalizer") {
            FilledTonalButton(onClick = { go(Screen.Equalizer) }, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                Text(if (prefs.eq.enabled) "Equalizer: ${prefs.eqPreset}" else "Equalizer: Off")
            }
        }

        SectionCard(
            title = "Android Auto",
            footer = "When on, tapping an album, playlist or pin in Android Auto starts playing right away (use the queue button on " +
                "Now Playing to see the track list). When off, tapping opens the track list first. Long lists are split into short " +
                "ranges so they never hit the in-car list limit. Pin albums, artists or playlists (“Pin to car”) to put them on the car's Home tab.",
        ) {
            var autoTapToPlay by remember { mutableStateOf(prefs.autoTapToPlay) }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Tap to play albums, playlists and pins", Modifier.weight(1f))
                Switch(autoTapToPlay, { on ->
                    autoTapToPlay = on
                    prefs.setAutoTapToPlay(on)
                    app.xtunes.android.playback.PlaybackService.instance?.notifyTreeChanged()
                })
            }
        }
        Spacer(Modifier.height(24.dp))
    }
}

private fun RgMode.label() = when (this) {
    RgMode.OFF -> "Off"
    RgMode.TRACK -> "Track"
    RgMode.ALBUM -> "Album"
    RgMode.AUTO -> "Automatic"
}

@Composable
private fun DbSlider(label: String, value: Float, min: Float, max: Float, onChange: (Float) -> Unit) {
    Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.width(120.dp))
        Slider(value, { onChange((it * 2).toInt() / 2f) }, valueRange = min..max, modifier = Modifier.weight(1f))
        Text("%+.1f dB".format(value), Modifier.width(72.dp), style = MaterialTheme.typography.labelSmall)
    }
}

@Composable
fun EqualizerScreen(modifier: Modifier) {
    val prefs = AudioPrefs.get(LocalContext.current)
    var p by remember { mutableStateOf(prefs.eq) }
    var preset by remember { mutableStateOf(prefs.eqPreset) }
    var presetMenu by remember { mutableStateOf(false) }
    fun save(np: EqParams, name: String) { p = np; preset = name; prefs.setEq(np, name) }

    Column(
        modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .verticalScroll(rememberScrollState()),
    ) {
        SectionCard(title = "Equalizer") {
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Enabled", Modifier.weight(1f))
                Switch(p.enabled, { save(p.copy(enabled = it), preset) })
            }
            HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Preset", Modifier.weight(1f))
                OutlinedButton(onClick = { presetMenu = true }) { Text(preset) }
                DropdownMenu(presetMenu, { presetMenu = false }) {
                    EQ_PRESETS.forEach { (name, gains) ->
                        DropdownMenuItem(text = { Text(name) }, onClick = {
                            presetMenu = false
                            save(p.copy(gains = gains.copyOf()), name)
                        })
                    }
                }
            }
        }
        SectionCard(title = "Bands") {
            DbSlider("Pre-amp", p.preamp, -12f, 12f) { save(p.copy(preamp = it), preset) }
            EQ_BANDS.forEachIndexed { i, hz ->
                val label = if (hz >= 1000) "${(hz / 1000).toInt()} kHz" else "${hz.toInt()} Hz"
                DbSlider(label, p.gains[i], -12f, 12f) {
                    val g = p.gains.copyOf().also { a -> a[i] = it }
                    save(p.copy(gains = g), "Manual")
                }
            }
        }
        Spacer(Modifier.height(24.dp))
    }
}
