// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! XTunes+ for Android: the shared library core (`xtunes-core`) exposed to
//! Kotlin through UniFFI.
//!
//! Calls are coarse: one call returns a whole id list or a page of rows, so
//! the JNI boundary is crossed rarely. All calls block; Kotlin runs them on
//! background threads.

uniffi::setup_scaffolding!();

mod tree;

use parking_lot::Mutex;
use rusqlite::{params, OptionalExtension};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use xtunes_core::db::browse::{self, BrowseName};
use xtunes_core::db::queries::{self, ViewParams, ALBUM_EXPR, GROUP_ARTIST};
use xtunes_core::db::Db;
use xtunes_core::playlists::{self, import, m3u, smart};
use xtunes_core::scanner::{self, art::ArtCache, ScanProgress};
use xtunes_core::settings;

pub use tree::{BrowseItem, ItemKind, PlayRequest};

#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    Failed { reason: String },
    Busy,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Failed { reason } => f.write_str(reason),
            CoreError::Busy => f.write_str("The library is being updated."),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<rusqlite::Error> for CoreError {
    fn from(e: rusqlite::Error) -> Self {
        CoreError::Failed { reason: e.to_string() }
    }
}

impl From<String> for CoreError {
    fn from(reason: String) -> Self {
        CoreError::Failed { reason }
    }
}

pub type R<T> = Result<T, CoreError>;

#[derive(Debug, Clone, uniffi::Record)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    /// The artist group used for albums (album artist, or "Compilations").
    pub group_artist: String,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub duration_ms: i64,
    pub codec: Option<String>,
    pub art_hash: Option<String>,
    pub rating: i64,
    pub play_count: i64,
    pub playable: bool,
    pub missing: bool,
    pub rg_track_gain: Option<f64>,
    pub rg_track_peak: Option<f64>,
    pub rg_album_gain: Option<f64>,
    pub rg_album_peak: Option<f64>,
}

const TRACK_COLS: &str = "t.id, t.path, COALESCE(t.title,''), t.artist, t.album_artist, t.album, \
 (CASE WHEN t.compilation=1 THEN 'Compilations' ELSE COALESCE(NULLIF(t.album_artist,''), NULLIF(t.artist,''), 'Unknown Artist') END), \
 t.genre, t.year, t.track_no, t.disc_no, COALESCE(t.duration_ms,0), t.codec, t.art_hash, COALESCE(t.rating,0), \
 COALESCE(t.play_count,0), COALESCE(t.playable,1), COALESCE(t.missing,0), \
 t.rg_track_gain, t.rg_track_peak, t.rg_album_gain, t.rg_album_peak";

fn track_from(r: &rusqlite::Row) -> rusqlite::Result<Track> {
    Ok(Track {
        id: r.get(0)?,
        path: r.get(1)?,
        title: r.get(2)?,
        artist: r.get(3)?,
        album_artist: r.get(4)?,
        album: r.get(5)?,
        group_artist: r.get(6)?,
        genre: r.get(7)?,
        year: r.get(8)?,
        track_no: r.get(9)?,
        disc_no: r.get(10)?,
        duration_ms: r.get(11)?,
        codec: r.get(12)?,
        art_hash: r.get(13)?,
        rating: r.get(14)?,
        play_count: r.get(15)?,
        playable: r.get::<_, i64>(16)? != 0,
        missing: r.get::<_, i64>(17)? != 0,
        rg_track_gain: r.get(18)?,
        rg_track_peak: r.get(19)?,
        rg_album_gain: r.get(20)?,
        rg_album_peak: r.get(21)?,
    })
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ScanStatus {
    /// walking | reading | done | cancelled | error
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub added: u64,
    pub updated: u64,
    pub removed: u64,
    pub missing: u64,
    pub files_seen: u64,
    pub elapsed_ms: u64,
    /// Playlists brought in from playlist files after the scan.
    pub playlists_added: u64,
    pub playlists_updated: u64,
}

impl From<&ScanProgress> for ScanStatus {
    fn from(p: &ScanProgress) -> Self {
        ScanStatus {
            phase: p.phase.clone(),
            done: p.done as u64,
            total: p.total as u64,
            added: p.added as u64,
            updated: p.updated as u64,
            removed: p.removed as u64,
            missing: p.missing as u64,
            files_seen: p.files_seen as u64,
            elapsed_ms: p.elapsed_ms,
            playlists_added: 0,
            playlists_updated: 0,
        }
    }
}

#[uniffi::export(callback_interface)]
pub trait ScanListener: Send + Sync {
    /// `changed` is true when the library's contents changed since the last call.
    fn on_progress(&self, status: ScanStatus, changed: bool);
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub recursive: bool,
    pub last_scan: Option<i64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct NameEntry {
    pub name: String,
    pub artist: Option<String>,
    pub count: i64,
    pub art_hash: Option<String>,
    pub year: Option<i64>,
}

impl From<&BrowseName> for NameEntry {
    fn from(b: &BrowseName) -> Self {
        NameEntry { name: b.name.clone(), artist: b.artist.clone(), count: b.count, art_hash: b.art_hash.clone(), year: b.year }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PlaylistEntry {
    pub id: i64,
    pub name: String,
    /// static | smart | folder
    pub kind: String,
    pub parent_id: Option<i64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ImportResult {
    pub playlist_id: i64,
    pub name: String,
    /// Entries found in the library.
    pub matched: u32,
    /// Entries with no matching song (or streams).
    pub missing: u32,
    pub created: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncResult {
    pub created: u32,
    pub updated: u32,
}

/// Settings keys for playlist import.
const KEY_IMPORT: &str = "import_playlists";
const KEY_PLAYLIST_FOLDERS: &str = "playlist_folders";
/// How deep and how many playlist files are looked for in a playlist folder.
const PLAYLIST_DEPTH: usize = 4;
const PLAYLIST_MAX: usize = 2_000;
const MAX_PLAYLIST_FOLDERS: usize = 20;

/// Settings keys for the phone's sort choices.
const KEY_SONG_SORT: &str = "android_song_sort";
const KEY_ALBUM_SORT: &str = "android_album_sort";
const KEY_PLAYLIST_SORT: &str = "android_playlist_sort";
const SONG_SORTS: [&str; 4] = ["name", "album", "dateAdded", "playCount"];
const ALBUM_SORTS: [&str; 2] = ["name", "dateAdded"];
const PLAYLIST_SORTS: [&str; 3] = ["name", "created", "manual"];

/// An absolute, existing directory, with `..` and links resolved.
fn real_dir(path: &str) -> R<PathBuf> {
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        return Err(CoreError::Failed { reason: "Not a full path.".into() });
    }
    let p = p.canonicalize().map_err(|e| e.to_string())?;
    if !p.is_dir() {
        return Err(CoreError::Failed { reason: "Not a folder.".into() });
    }
    Ok(p)
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PartyUpdate {
    /// Rows removed from the front of the list.
    pub removed: u32,
    pub ids: Vec<i64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SavedQueue {
    pub ids: Vec<i64>,
    pub index: u32,
    pub position_ms: i64,
    /// What the queue was started from (e.g. `party:music`, `pl:3`).
    pub source: String,
}

/// Sorted artist and album lists, rebuilt when the library changes.
pub(crate) struct Names {
    pub version: u64,
    pub artists: Vec<BrowseName>,
    pub artist_keys: Vec<String>,
    pub artist_names: Vec<String>,
    pub albums: Vec<BrowseName>,
    pub album_keys: Vec<String>,
    pub album_names: Vec<String>,
}

#[derive(uniffi::Object)]
pub struct Core {
    pub(crate) db: Db,
    art: ArtCache,
    cancel: AtomicBool,
    scanning: Mutex<()>,
    version: AtomicU64,
    names: Mutex<Option<Arc<Names>>>,
}

impl Core {
    /// Imports new or changed playlist files: those the scan found in the
    /// music folders (if enabled), those in the playlist folders, and any
    /// imported before.
    fn sync_playlist_files(&self, conn: &mut rusqlite::Connection, found: &[String]) -> R<import::SyncReport> {
        let mut files: Vec<String> = if self.import_playlists_enabled()? { found.to_vec() } else { Vec::new() };
        for dir in self.playlist_folders()? {
            if let Ok(d) = real_dir(&dir) {
                files.extend(import::find_files(&d, PLAYLIST_DEPTH, PLAYLIST_MAX));
            }
        }
        let r = import::sync(conn, &files)?;
        if r.created + r.updated > 0 {
            self.bump();
        }
        Ok(r)
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn names(&self) -> R<Arc<Names>> {
        let v = self.version.load(Ordering::Acquire);
        if let Some(n) = self.names.lock().as_ref() {
            if n.version == v {
                return Ok(n.clone());
            }
        }
        let (artists, albums) = self.db.with(|c| Ok((browse::artists(c)?, browse::albums(c)?)))?;
        let n = Arc::new(Names {
            version: v,
            artist_keys: artists.iter().map(|a| a.key.clone()).collect(),
            artist_names: artists.iter().map(|a| a.name.clone()).collect(),
            artists,
            album_keys: albums.iter().map(|a| a.key.clone()).collect(),
            album_names: albums.iter().map(|a| a.name.clone()).collect(),
            albums,
        });
        *self.names.lock() = Some(n.clone());
        Ok(n)
    }

    /// A stored sort choice, or the first (default) one if unset or unknown.
    fn sort_setting(&self, key: &str, allowed: &[&str]) -> R<String> {
        let v = self.setting(key.into())?.unwrap_or_default();
        Ok(if allowed.contains(&v.as_str()) { v } else { allowed[0].to_string() })
    }

    fn set_sort_setting(&self, key: &str, allowed: &[&str], value: String) -> R<()> {
        if !allowed.contains(&value.as_str()) {
            return Err(CoreError::Failed { reason: format!("Unknown sort: {value}") });
        }
        self.set_setting(key.into(), value)
    }

    pub(crate) fn view(&self, source: &str) -> R<Vec<i64>> {
        Ok(self.db.with(|c| queries::view_ids(c, &ViewParams { source: source.into(), ..Default::default() }))?)
    }
}

#[uniffi::export]
impl Core {
    /// Opens (or creates) the library under `data_dir`.
    #[uniffi::constructor]
    pub fn open(data_dir: String) -> R<Arc<Core>> {
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let db = Db::open(&dir.join("library.db"))?;
        let art = ArtCache::new(dir.join("art"));
        Ok(Arc::new(Core {
            db,
            art,
            cancel: AtomicBool::new(false),
            scanning: Mutex::new(()),
            version: AtomicU64::new(1),
            names: Mutex::new(None),
        }))
    }

    /// Changes whenever the library's contents change.
    pub fn library_version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn track_count(&self) -> R<i64> {
        Ok(self.db.with(|c| c.query_row("SELECT count(*) FROM tracks WHERE missing=0", [], |r| r.get(0)))?)
    }

    // ------------------------------------------------------------ folders

    pub fn folders(&self) -> R<Vec<Folder>> {
        let v = self.db.with(|c| settings::folders(c))?;
        Ok(v.into_iter()
            .map(|f| Folder { id: f.id, path: f.path, recursive: f.recursive, last_scan: f.last_scan })
            .collect())
    }

    pub fn add_folder(&self, path: String, recursive: bool) -> R<i64> {
        let r = self.db.with(|c| Ok(settings::add_folder(c, &path, recursive)))?;
        Ok(r?)
    }

    pub fn remove_folder(&self, id: i64) -> R<()> {
        let _guard = self.scanning.try_lock().ok_or(CoreError::Busy)?;
        self.db.with(|c| settings::remove_folder(c, id))?;
        self.bump();
        Ok(())
    }

    // ------------------------------------------------------------- scanning

    /// Updates the library from the watched folders. `quick` skips files in
    /// directories that haven't changed since the last scan.
    pub fn scan(&self, quick: bool, listener: Box<dyn ScanListener>) -> R<ScanStatus> {
        let _guard = self.scanning.try_lock().ok_or(CoreError::Busy)?;
        self.cancel.store(false, Ordering::Release);
        let mut conn = self.db.open_secondary()?;
        let progress = |p: &ScanProgress, changed: bool| {
            if changed {
                self.bump();
            }
            listener.on_progress(p.into(), changed);
        };
        let p = scanner::scan_with(&mut conn, &self.art, &self.cancel, &progress, quick)?;
        if p.added + p.updated + p.removed + p.missing + p.restored > 0 {
            self.bump();
        }
        let mut status: ScanStatus = (&p).into();
        if p.phase == "done" {
            match self.sync_playlist_files(&mut conn, &p.playlist_files) {
                Ok(r) => {
                    status.playlists_added = r.created as u64;
                    status.playlists_updated = r.updated as u64;
                }
                Err(e) => log::warn!("playlist import: {e}"),
            }
        }
        listener.on_progress(status.clone(), false);
        Ok(status)
    }

    pub fn cancel_scan(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Brings specific files up to date. Returns true if anything changed.
    pub fn refresh_paths(&self, paths: Vec<String>) -> R<bool> {
        let _guard = self.scanning.try_lock().ok_or(CoreError::Busy)?;
        let mut conn = self.db.open_secondary()?;
        let (a, u, r) = scanner::refresh_paths(&mut conn, &self.art, &paths)?;
        let changed = a + u + r > 0;
        if changed {
            self.bump();
        }
        Ok(changed)
    }

    // ------------------------------------------------------ playlist import

    /// Imports a playlist file (VLC XSPF, M3U/M3U8 or PLS) given as bytes.
    /// `path` is the file's real path when known: relative entries are
    /// resolved against its folder, and the file is re-checked on each scan.
    pub fn import_playlist(&self, file_name: String, data: Vec<u8>, path: Option<String>) -> R<ImportResult> {
        if !m3u::is_playlist(std::path::Path::new(&file_name)) && !path.as_deref().is_some_and(|p| m3u::is_playlist(std::path::Path::new(p))) {
            return Err(CoreError::Failed { reason: "Not a playlist file (.xspf, .m3u, .m3u8 or .pls).".into() });
        }
        // Only a real, readable playlist file is remembered.
        let source = path
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .and_then(|p| p.canonicalize().ok())
            .and_then(|p| std::fs::metadata(&p).ok().filter(|m| m.is_file()).map(|m| (p, scanner::stat(&m))))
            .filter(|(p, _)| m3u::is_playlist(p));
        let base = source.as_ref().and_then(|(p, _)| p.parent().map(PathBuf::from));
        let parsed = m3u::parse(&data, &file_name, base.as_deref())?;
        if parsed.paths.is_empty() {
            return Err(CoreError::Failed { reason: "The playlist has no songs in it.".into() });
        }
        let name = import::name_for(&parsed, &file_name);
        let r = self.db.with(|c| {
            let m = import::Matcher::load(c)?;
            let src = source.as_ref().and_then(|(p, (mtime, size))| p.to_str().map(|s| (s, *mtime, *size)));
            import::import(c, &m, &parsed, &name, src)
        })?;
        self.bump();
        Ok(ImportResult {
            playlist_id: r.playlist_id,
            name: r.name,
            matched: r.matched as u32,
            missing: r.missing as u32,
            created: r.created,
        })
    }

    /// Whether playlist files found in the music folders are imported on
    /// each scan (on unless turned off).
    pub fn import_playlists_enabled(&self) -> R<bool> {
        Ok(self.setting(KEY_IMPORT.into())?.as_deref() != Some("0"))
    }

    pub fn set_import_playlists_enabled(&self, on: bool) -> R<()> {
        self.set_setting(KEY_IMPORT.into(), if on { "1" } else { "0" }.into())
    }

    /// Whether new imported playlists go at the top level of Playlists
    /// instead of the "Imported" folder.
    pub fn import_to_root(&self) -> R<bool> {
        Ok(self.setting(import::ROOT_KEY.into())?.as_deref() == Some("1"))
    }

    pub fn set_import_to_root(&self, on: bool) -> R<()> {
        self.set_setting(import::ROOT_KEY.into(), if on { "1" } else { "0" }.into())
    }

    /// Moves every playlist out of the "Imported" folder, up one level, and
    /// removes the folder. Returns how many moved.
    pub fn move_imported_up(&self) -> R<u32> {
        let n = self.db.with(|c| import::move_out_of_folder(c))?;
        self.bump();
        Ok(n as u32)
    }

    /// Extra folders checked for playlist files on each scan (such as a
    /// folder of playlists saved by VLC).
    pub fn playlist_folders(&self) -> R<Vec<String>> {
        let v = self.setting(KEY_PLAYLIST_FOLDERS.into())?;
        Ok(v.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok()).unwrap_or_default())
    }

    /// Adds a playlist folder and imports its playlists now.
    pub fn add_playlist_folder(&self, path: String) -> R<SyncResult> {
        let dir = real_dir(&path)?;
        let dir_s = dir.to_str().ok_or_else(|| CoreError::Failed { reason: "Unsupported folder name.".into() })?.to_string();
        let mut list = self.playlist_folders()?;
        if !list.contains(&dir_s) {
            if list.len() >= MAX_PLAYLIST_FOLDERS {
                return Err(CoreError::Failed { reason: "Too many playlist folders.".into() });
            }
            list.push(dir_s.clone());
            self.set_setting(KEY_PLAYLIST_FOLDERS.into(), serde_json::to_string(&list).map_err(|e| e.to_string())?)?;
        }
        let files = import::find_files(&dir, PLAYLIST_DEPTH, PLAYLIST_MAX);
        let r = self.db.with(|c| import::sync(c, &files))?;
        if r.created + r.updated > 0 {
            self.bump();
        }
        Ok(SyncResult { created: r.created as u32, updated: r.updated as u32 })
    }

    pub fn remove_playlist_folder(&self, path: String) -> R<()> {
        let list: Vec<String> = self.playlist_folders()?.into_iter().filter(|p| *p != path).collect();
        self.set_setting(KEY_PLAYLIST_FOLDERS.into(), serde_json::to_string(&list).map_err(|e| e.to_string())?)
    }

    // ---------------------------------------------------------------- views

    /// Every song, sorted by `sort` (a desktop column name: name, artist,
    /// album, time, year, added, plays, rating…; empty for artist order).
    pub fn song_ids(&self, sort: String, desc: bool) -> R<Vec<i64>> {
        let p = ViewParams {
            source: "library".into(),
            sort: (!sort.is_empty()).then_some(sort),
            desc,
            ..Default::default()
        };
        Ok(self.db.with(|c| queries::view_ids(c, &p))?)
    }

    /// The Songs list's sort: name (default), album, dateAdded or playCount.
    pub fn song_sort(&self) -> R<String> {
        self.sort_setting(KEY_SONG_SORT, &SONG_SORTS)
    }

    pub fn set_song_sort(&self, sort: String) -> R<()> {
        self.set_sort_setting(KEY_SONG_SORT, &SONG_SORTS, sort)
    }

    /// Every song in the Songs list's chosen order (newest first by date
    /// added, most played first by play count). Playing from the list uses
    /// this order too.
    pub fn library_song_ids(&self) -> R<Vec<i64>> {
        let sort = self.song_sort()?;
        let desc = matches!(sort.as_str(), "dateAdded" | "playCount");
        self.song_ids(sort, desc)
    }

    /// Songs matching a search, in artist order.
    pub fn search_ids(&self, query: String) -> R<Vec<i64>> {
        let p = ViewParams { source: "library".into(), search: Some(query), ..Default::default() };
        Ok(self.db.with(|c| queries::view_ids(c, &p))?)
    }

    /// Rows for `ids`, in the same order (unknown ids are skipped).
    pub fn tracks(&self, ids: Vec<i64>) -> R<Vec<Track>> {
        let json = serde_json::to_string(&ids).unwrap_or_default();
        let sql = format!("SELECT {TRACK_COLS} FROM json_each(?) je JOIN tracks t ON t.id = je.value ORDER BY je.key");
        Ok(self.db.with(|c| {
            let mut st = c.prepare_cached(&sql)?;
            let v = st.query_map([json], track_from)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })?)
    }

    pub fn track(&self, id: i64) -> R<Option<Track>> {
        Ok(self.tracks(vec![id])?.into_iter().next())
    }

    pub fn artists(&self) -> R<Vec<NameEntry>> {
        Ok(self.names()?.artists.iter().map(NameEntry::from).collect())
    }

    pub fn albums(&self) -> R<Vec<NameEntry>> {
        Ok(self.names()?.albums.iter().map(NameEntry::from).collect())
    }

    /// The Albums list's sort: name (default) or dateAdded.
    pub fn album_sort(&self) -> R<String> {
        self.sort_setting(KEY_ALBUM_SORT, &ALBUM_SORTS)
    }

    pub fn set_album_sort(&self, sort: String) -> R<()> {
        self.set_sort_setting(KEY_ALBUM_SORT, &ALBUM_SORTS, sort)
    }

    /// Every album in the Albums list's chosen order: by name, or newest
    /// first by when its latest song was added.
    pub fn sorted_albums(&self) -> R<Vec<NameEntry>> {
        let names = self.names()?;
        if self.album_sort()? != "dateAdded" {
            return Ok(names.albums.iter().map(NameEntry::from).collect());
        }
        // Grouped exactly as `browse::albums`, so the max() values match its names.
        let sql = format!(
            "SELECT max({ALBUM_EXPR}), max({GROUP_ARTIST}), max(t.date_added) FROM tracks t WHERE t.missing=0
             GROUP BY lower({ALBUM_EXPR}), lower({GROUP_ARTIST})"
        );
        let added: std::collections::HashMap<(String, String), i64> = self.db.with(|c| {
            let mut st = c.prepare_cached(&sql)?;
            let v = st
                .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get::<_, Option<i64>>(2)?.unwrap_or(0))))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(v)
        })?;
        let mut v: Vec<(i64, &BrowseName)> = names
            .albums
            .iter()
            .map(|a| (added.get(&(a.name.clone(), a.artist.clone().unwrap_or_default())).copied().unwrap_or(0), a))
            .collect();
        // Stable: albums added together stay in name order.
        v.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(v.into_iter().map(|(_, a)| NameEntry::from(a)).collect())
    }

    pub fn albums_by_artist(&self, artist: String) -> R<Vec<NameEntry>> {
        Ok(self.db.with(|c| browse::albums_by_artist(c, &artist))?.iter().map(NameEntry::from).collect())
    }

    pub fn album_track_ids(&self, artist: String, album: String) -> R<Vec<i64>> {
        Ok(self.db.with(|c| browse::album_track_ids(c, &artist, &album))?)
    }

    pub fn artist_track_ids(&self, artist: String) -> R<Vec<i64>> {
        Ok(self.db.with(|c| browse::artist_track_ids(c, &artist))?)
    }

    pub fn recently_added_ids(&self, limit: u32) -> R<Vec<i64>> {
        Ok(self.db.with(|c| browse::recently_added(c, limit as usize))?)
    }

    // ------------------------------------------------------------ playlists

    pub fn playlists(&self) -> R<Vec<PlaylistEntry>> {
        let v = self.db.with(|c| playlists::list(c))?;
        Ok(v.into_iter()
            .map(|p| PlaylistEntry { id: p.id, name: p.name, kind: p.kind, parent_id: p.parent_id })
            .collect())
    }

    /// The Playlists list's sort: name (default), created (newest first) or
    /// manual (the order set by dragging).
    pub fn playlist_sort(&self) -> R<String> {
        self.sort_setting(KEY_PLAYLIST_SORT, &PLAYLIST_SORTS)
    }

    pub fn set_playlist_sort(&self, sort: String) -> R<()> {
        self.set_sort_setting(KEY_PLAYLIST_SORT, &PLAYLIST_SORTS, sort)
    }

    /// Saves the manual order of the playlists and folders in one folder
    /// (`parent_id` None = top level). Ids not in that folder are ignored;
    /// siblings left out keep their relative order after the listed ones.
    pub fn reorder_playlists(&self, parent_id: Option<i64>, ids: Vec<i64>) -> R<()> {
        self.db.with(|c| {
            let tx = c.transaction()?;
            let siblings: Vec<i64> = {
                let mut st = tx.prepare(
                    "SELECT id FROM playlists WHERE COALESCE(parent_id,0)=COALESCE(?,0) AND kind<>'party' ORDER BY position, id",
                )?;
                let v = st.query_map([parent_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                v
            };
            let mut order: Vec<i64> = Vec::with_capacity(siblings.len());
            for id in ids.iter().chain(siblings.iter()) {
                if siblings.contains(id) && !order.contains(id) {
                    order.push(*id);
                }
            }
            for (i, id) in order.iter().enumerate() {
                tx.execute("UPDATE playlists SET position=? WHERE id=?", params![i as i64 + 1, id])?;
            }
            tx.commit()
        })?;
        self.bump();
        Ok(())
    }

    /// A playlist's songs (smart playlists are evaluated, folders combined).
    pub fn playlist_track_ids(&self, id: i64) -> R<Vec<i64>> {
        self.view(&format!("pl:{id}"))
    }

    pub fn create_playlist(&self, name: String, parent_id: Option<i64>, ids: Vec<i64>) -> R<i64> {
        Ok(self.db.with(|c| playlists::create(c, &name, "static", parent_id, &ids, None))?)
    }

    pub fn create_folder(&self, name: String, parent_id: Option<i64>) -> R<i64> {
        Ok(self.db.with(|c| playlists::create(c, &name, "folder", parent_id, &[], None))?)
    }

    /// Creates a smart playlist from desktop-format rules JSON.
    pub fn create_smart_playlist(&self, name: String, parent_id: Option<i64>, rules_json: String) -> R<i64> {
        let rules = parse_rules(&rules_json)?;
        let json = serde_json::to_string(&rules).map_err(|e| e.to_string())?;
        Ok(self.db.with(|c| playlists::create(c, &name, "smart", parent_id, &[], Some(&json)))?)
    }

    pub fn smart_rules(&self, id: i64) -> R<Option<String>> {
        Ok(self.db.with(|c| {
            c.query_row("SELECT smart_rules FROM playlists WHERE id=? AND kind='smart'", [id], |r| r.get(0))
                .optional()
                .map(|v| v.flatten())
        })?)
    }

    pub fn set_smart_rules(&self, id: i64, rules_json: String) -> R<()> {
        let rules = parse_rules(&rules_json)?;
        let json = serde_json::to_string(&rules).map_err(|e| e.to_string())?;
        self.db.with(|c| c.execute("UPDATE playlists SET smart_rules=? WHERE id=? AND kind='smart'", params![json, id]))?;
        Ok(())
    }

    pub fn rename_playlist(&self, id: i64, name: String) -> R<()> {
        Ok(self.db.with(|c| playlists::rename(c, id, &name))?)
    }

    /// Moves a playlist or folder into `parent_id` (None = top level), at the end.
    pub fn move_playlist(&self, id: i64, parent_id: Option<i64>) -> R<()> {
        self.db.with(|c| Ok(playlists::move_node(c, id, parent_id, None)))?.map_err(|reason| CoreError::Failed { reason })?;
        self.bump();
        Ok(())
    }

    pub fn delete_playlist(&self, id: i64) -> R<()> {
        Ok(self.db.with(|c| playlists::delete(c, id))?)
    }

    pub fn add_to_playlist(&self, id: i64, ids: Vec<i64>) -> R<()> {
        Ok(self.db.with(|c| playlists::add_tracks(c, id, &ids, None))?)
    }

    pub fn remove_from_playlist(&self, id: i64, indices: Vec<u32>) -> R<()> {
        let v: Vec<usize> = indices.into_iter().map(|i| i as usize).collect();
        Ok(self.db.with(|c| playlists::remove_indices(c, id, &v))?)
    }

    pub fn move_in_playlist(&self, id: i64, indices: Vec<u32>, to: u32) -> R<()> {
        let v: Vec<usize> = indices.into_iter().map(|i| i as usize).collect();
        Ok(self.db.with(|c| playlists::move_indices(c, id, &v, to as usize))?)
    }

    // ------------------------------------------------------------ Party Mix

    /// Clears Party Mix and fills it from `source` (`music` or `pl:<id>`).
    pub fn party_start(&self, source: String, upcoming: u32) -> R<Vec<i64>> {
        Ok(self.db.with(|c| playlists::party_shuffle(c, &source, upcoming as usize))?)
    }

    /// Trims history before `current` and refills upcoming songs.
    pub fn party_refresh(&self, source: String, upcoming: u32, current: Option<u32>) -> R<PartyUpdate> {
        let (removed, ids) =
            self.db.with(|c| playlists::party_refresh(c, &source, upcoming as usize, current.map(|c| c as usize)))?;
        Ok(PartyUpdate { removed: removed as u32, ids })
    }

    // ---------------------------------------------------------------- stats

    pub fn record_play(&self, id: i64) -> R<()> {
        self.db.with(|c| {
            c.execute(
                "UPDATE tracks SET play_count = COALESCE(play_count,0) + 1, last_played = ? WHERE id = ?",
                params![xtunes_core::db::now_secs(), id],
            )
        })?;
        Ok(())
    }

    /// Sets a 0–5 star rating.
    pub fn set_rating(&self, id: i64, stars: i64) -> R<()> {
        self.db.with(|c| c.execute("UPDATE tracks SET rating=? WHERE id=?", params![stars.clamp(0, 5), id]))?;
        Ok(())
    }

    // ------------------------------------------------------------------ art

    /// A cached JPEG of the artwork at roughly `size` px (64, 128, 256, 600).
    pub fn art_file(&self, hash: String, size: u32) -> Option<String> {
        self.art.thumb_path(&hash, size).and_then(|p| p.to_str().map(str::to_string))
    }

    // ------------------------------------------------------------- settings

    pub fn setting(&self, key: String) -> R<Option<String>> {
        Ok(self.db.with(|c| settings::get(c, &key))?)
    }

    pub fn set_setting(&self, key: String, value: String) -> R<()> {
        Ok(self.db.with(|c| settings::set(c, &key, &value))?)
    }

    pub fn save_queue(&self, queue: SavedQueue) -> R<()> {
        let json = serde_json::json!({
            "ids": queue.ids, "index": queue.index, "positionMs": queue.position_ms, "source": queue.source,
        });
        Ok(self.db.with(|c| settings::set(c, "android_queue", &json.to_string()))?)
    }

    pub fn load_queue(&self) -> R<Option<SavedQueue>> {
        let Some(s) = self.db.with(|c| settings::get(c, "android_queue"))? else { return Ok(None) };
        let v: serde_json::Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
        let ids: Vec<i64> = v["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
        if ids.is_empty() {
            return Ok(None);
        }
        Ok(Some(SavedQueue {
            index: (v["index"].as_u64().unwrap_or(0) as u32).min(ids.len() as u32 - 1),
            ids,
            position_ms: v["positionMs"].as_i64().unwrap_or(0),
            source: v["source"].as_str().unwrap_or("").to_string(),
        }))
    }

    /// Browse ids pinned to the car's Home tab.
    pub fn pinned(&self) -> R<Vec<String>> {
        Ok(self.db.with(|c| browse::pinned(c))?)
    }

    pub fn set_pinned(&self, id: String, on: bool) -> R<Vec<String>> {
        Ok(self.db.with(|c| browse::set_pinned(c, &id, on))?)
    }

    // ---------------------------------------------- browse tree (Android Auto)

    /// Children of a browse node, never more than `cap` (a list longer than
    /// that is split into ranges).
    pub fn children(&self, node: String, cap: u32) -> R<Vec<BrowseItem>> {
        tree::children(self, &node, cap.max(4) as usize)
    }

    /// The node itself (title, art, flags), for re-resolving saved ids.
    pub fn item(&self, node: String) -> R<Option<BrowseItem>> {
        tree::item(self, &node)
    }

    /// What to play for a playable node: the songs and where to start.
    pub fn resolve(&self, node: String) -> R<Option<PlayRequest>> {
        tree::resolve(self, &node)
    }

    /// Search results for the car's search screen: matching albums, artists
    /// and playlists first, then songs.
    pub fn search_items(&self, query: String, limit: u32) -> R<Vec<BrowseItem>> {
        tree::search(self, &query, limit as usize)
    }

    /// Resolves a voice request ("play …"). The structured hints come from
    /// the assistant when it recognised them.
    pub fn voice(&self, query: String, artist: Option<String>, album: Option<String>, title: Option<String>) -> R<Option<PlayRequest>> {
        tree::voice(self, &query, artist.as_deref(), album.as_deref(), title.as_deref())
    }
}

fn parse_rules(json: &str) -> R<smart::SmartRules> {
    let rules: smart::SmartRules = serde_json::from_str(json).map_err(|e| format!("Invalid rules: {e}"))?;
    rules.validate()?;
    Ok(rules)
}
