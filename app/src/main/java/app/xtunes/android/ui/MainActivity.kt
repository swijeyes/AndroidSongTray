// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import android.Manifest
import android.content.Intent
import android.content.res.Configuration
import android.net.Uri
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.QueueMusic
import androidx.compose.material.icons.filled.Album
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Button
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import app.xtunes.android.LibrarySync
import app.xtunes.android.library
import app.xtunes.android.playback.AudioPrefs

/** Where the user is; a simple back stack of these drives navigation. */
sealed interface Screen {
    val title: String
    data class Tab(val tab: Tabs) : Screen { override val title get() = tab.label }
    data class Album(val artist: String, val album: String) : Screen { override val title get() = album }
    data class Artist(val name: String) : Screen { override val title get() = name }
    data class Playlist(val id: Long, val name: String, val smart: Boolean) : Screen { override val title get() = name }
    data class SmartEditor(val id: Long?, val name: String) : Screen { override val title get() = if (id == null) "New Smart Playlist" else name }
    data object Settings : Screen { override val title get() = "Settings" }
    data object Equalizer : Screen { override val title get() = "Equalizer" }
}

enum class Tabs(val label: String) { SONGS("Songs"), ALBUMS("Albums"), ARTISTS("Artists"), PLAYLISTS("Playlists"), SEARCH("Search") }

class MainActivity : ComponentActivity() {
    private lateinit var player: PlayerConnection
    private val hasStorage = mutableStateOf(false)

    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {}

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        player = PlayerConnection(this, lifecycleScope)
        permissions.launch(arrayOf(Manifest.permission.POST_NOTIFICATIONS, Manifest.permission.READ_MEDIA_AUDIO))
        setContent {
            SongTrayTheme {
                if (hasStorage.value) App(player) else PermissionScreen { askStorage() }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        val ok = Environment.isExternalStorageManager()
        if (ok && !hasStorage.value) LibrarySync.start(this)
        hasStorage.value = ok
    }

    override fun onDestroy() {
        player.release()
        super.onDestroy()
    }

    private fun askStorage() {
        val i = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:$packageName"))
        runCatching { startActivity(i) }.onFailure { startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)) }
    }
}

@Composable
private fun PermissionScreen(onGrant: () -> Unit) {
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text("SongTray reads your music folder directly so it can scan it quickly and keep it up to date.")
        Text(
            "On the next screen, turn on “Allow access to manage all files” for SongTray, then come back.",
            Modifier.padding(top = 12.dp),
        )
        Button(onClick = onGrant, modifier = Modifier.padding(top = 24.dp)) { Text("Allow access") }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun App(player: PlayerConnection) {
    val stack = remember { mutableStateListOf<Screen>(Screen.Tab(Tabs.SONGS)) }
    val screen = stack.last()
    var nowPlayingOpen by remember { mutableStateOf(false) }
    val now by player.state.collectAsState()
    val ctx = LocalContext.current
    val version by ctx.library.version.collectAsState()
    val prefs = remember { AudioPrefs.get(ctx) }
    val isLandscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
    val showAlbumCarousel = isLandscape && prefs.albumCarouselInLandscape &&
        screen !is Screen.SmartEditor && screen != Screen.Settings && screen != Screen.Equalizer

    val view = LocalView.current
    DisposableEffect(showAlbumCarousel) {
        val window = (ctx as? ComponentActivity)?.window
        val controller = window?.let { WindowCompat.getInsetsController(it, view) }
        if (showAlbumCarousel && controller != null) {
            controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(WindowInsetsCompat.Type.systemBars())
        }
        onDispose {
            controller?.show(WindowInsetsCompat.Type.systemBars())
        }
    }

    if (showAlbumCarousel) {
        AlbumCarouselScreen(player, version)
        return
    }

    fun go(s: Screen) { stack.add(s) }
    fun tab(t: Tabs) { stack.clear(); stack.add(Screen.Tab(t)) }

    BackHandler(enabled = nowPlayingOpen || stack.size > 1) {
        if (nowPlayingOpen) nowPlayingOpen = false else stack.removeAt(stack.lastIndex)
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            Column {
                CenterAlignedTopAppBar(
                    title = {
                        Text(
                            screen.title,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            fontWeight = FontWeight.Bold,
                            fontSize = 17.sp,
                        )
                    },
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                        titleContentColor = MaterialTheme.colorScheme.onSurface,
                        navigationIconContentColor = MaterialTheme.colorScheme.primary,
                        actionIconContentColor = MaterialTheme.colorScheme.primary,
                    ),
                    navigationIcon = {
                        if (stack.size > 1) {
                            IconButton(onClick = { stack.removeAt(stack.lastIndex) }) {
                                Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back")
                            }
                        } else if (screen != Screen.Settings) {
                            IconButton(onClick = { go(Screen.Settings) }) {
                                Icon(Icons.Filled.Settings, "Settings")
                            }
                        }
                    },
                    actions = {
                        if (now.item != null) {
                            NowPlayingPill(onClick = { nowPlayingOpen = true })
                        } else if (stack.size > 1 && screen != Screen.Settings) {
                            IconButton(onClick = { go(Screen.Settings) }) {
                                Icon(Icons.Filled.Settings, "Settings")
                            }
                        }
                    },
                )
                HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outline)
            }
        },
        bottomBar = {
            Column {
                MiniPlayer(now, player, onOpen = { nowPlayingOpen = true })
                HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outline)
                NavigationBar(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    val current = (stack.firstOrNull() as? Screen.Tab)?.tab
                    val navColors = NavigationBarItemDefaults.colors(
                        selectedIconColor = MaterialTheme.colorScheme.onSecondaryContainer,
                        selectedTextColor = MaterialTheme.colorScheme.onSecondaryContainer,
                        indicatorColor = MaterialTheme.colorScheme.secondaryContainer,
                        unselectedIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        unselectedTextColor = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Tabs.entries.forEach { t ->
                        NavigationBarItem(
                            selected = current == t,
                            onClick = { tab(t) },
                            colors = navColors,
                            icon = {
                                Icon(
                                    when (t) {
                                        Tabs.SONGS -> Icons.Filled.MusicNote
                                        Tabs.ALBUMS -> Icons.Filled.Album
                                        Tabs.ARTISTS -> Icons.Filled.Person
                                        Tabs.PLAYLISTS -> Icons.AutoMirrored.Filled.QueueMusic
                                        Tabs.SEARCH -> Icons.Filled.Search
                                    },
                                    t.label,
                                )
                            },
                            label = {
                                Text(
                                    t.label,
                                    fontWeight = if (current == t) FontWeight.Bold else FontWeight.Medium,
                                    fontSize = 11.sp,
                                )
                            },
                        )
                    }
                }
            }
        },
    ) { pad ->
        val mod = Modifier.padding(pad)
        when (val s = screen) {
            is Screen.Tab -> when (s.tab) {
                Tabs.SONGS -> SongsScreen(mod, player, version)
                Tabs.ALBUMS -> AlbumsScreen(mod, version) { a -> go(Screen.Album(a.artist ?: "", a.name)) }
                Tabs.ARTISTS -> ArtistsScreen(mod, version) { a -> go(Screen.Artist(a)) }
                Tabs.PLAYLISTS -> PlaylistsScreen(mod, player, version, ::go)
                Tabs.SEARCH -> SearchScreen(mod, player, version, ::go)
            }
            is Screen.Album -> AlbumScreen(mod, player, s.artist, s.album, version)
            is Screen.Artist -> ArtistScreen(mod, player, s.name, version) { a -> go(Screen.Album(s.name, a)) }
            is Screen.Playlist -> PlaylistScreen(mod, player, s, version, ::go)
            is Screen.SmartEditor -> SmartPlaylistEditor(mod, s.id, s.name) { stack.removeAt(stack.lastIndex) }
            Screen.Settings -> SettingsScreen(mod, ::go)
            Screen.Equalizer -> EqualizerScreen(mod)
        }
    }

    if (nowPlayingOpen) NowPlayingSheet(now, player) { nowPlayingOpen = false }
}

/** iOS-style blush-red "Now Playing ›" pill button for the top navigation bar. */
@Composable
private fun NowPlayingPill(onClick: () -> Unit) {
    Row(
        modifier = Modifier
            .padding(end = 8.dp)
            .clip(RoundedCornerShape(15.dp))
            .background(MaterialTheme.colorScheme.primaryContainer)
            .clickable(onClick = onClick)
            .padding(start = 11.dp, end = 6.dp, top = 5.dp, bottom = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            "Now Playing",
            color = MaterialTheme.colorScheme.onPrimaryContainer,
            fontSize = 12.sp,
            fontWeight = FontWeight.Bold,
            maxLines = 1,
        )
        Spacer(Modifier.width(2.dp))
        Icon(
            Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onPrimaryContainer,
            modifier = Modifier.size(16.dp),
        )
    }
}
