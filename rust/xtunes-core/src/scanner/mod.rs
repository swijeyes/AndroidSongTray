// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! On-demand library scanner.
//!
//! 1. Walk every watched folder (in parallel), keeping supported extensions.
//! 2. Diff path/mtime/size against the database in one in-memory map.
//! 3. Read tags for new or changed files on the rayon pool.
//! 4. Write results in batched transactions so tracks appear as they arrive.
//! 5. Flag files under unreachable folders as missing; delete files that are
//!    gone from reachable folders.
//! 6. Report progress and a final summary.

pub mod art;
pub mod tags;

use art::ArtCache;
use rayon::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, UNIX_EPOCH};
use walkdir::WalkDir;

const BATCH: usize = 400;

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    /// walking | reading | done | cancelled | error
    pub phase: String,
    pub done: usize,
    pub total: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub missing: usize,
    pub restored: usize,
    pub files_seen: usize,
    pub elapsed_ms: u64,
    pub message: Option<String>,
    /// Playlist files (M3U, PLS, XSPF) seen under the watched folders.
    #[serde(skip)]
    pub playlist_files: Vec<String>,
}

pub struct FileStat {
    pub path: String,
    pub folder_id: i64,
    pub mtime: i64,
    pub size: i64,
}

pub fn stat(md: &std::fs::Metadata) -> (i64, i64) {
    let mtime =
        md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    (mtime, md.len() as i64)
}

/// What a quick scan knows from the last completed scan: each directory's
/// mtime and each file's (mtime, size).
pub struct Known<'a> {
    pub dirs: &'a HashMap<String, i64>,
    pub files: &'a HashMap<String, (i64, i64)>,
}

fn dir_mtime_ns(md: &std::fs::Metadata) -> i64 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0)
}

/// Lists the scannable files under `root`, every directory seen with its
/// mtime, and the playlist files found on the way. With `known`, files in a directory whose mtime is unchanged
/// are taken from the database instead of being stat'ed one by one.
fn walk(
    folder_id: i64,
    root: &Path,
    recursive: bool,
    cancel: &AtomicBool,
    known: Option<&Known>,
) -> (Vec<FileStat>, Vec<(String, i64)>, Vec<String>) {
    let mut out = Vec::new();
    let mut lists = Vec::new();
    let mut dirs: Vec<(String, i64)> = Vec::new();
    // Directories (by path) whose entries are unchanged since the last scan.
    let mut unchanged: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let w = WalkDir::new(root).follow_links(true).max_depth(if recursive { usize::MAX } else { 1 });
    for entry in w
        .into_iter()
        .filter_entry(|e| !e.file_name().to_str().map(|n| n.starts_with('.')).unwrap_or(false) || e.depth() == 0)
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(e) = entry else { continue };
        if e.file_type().is_dir() {
            let (Ok(md), Some(path)) = (e.metadata(), e.path().to_str()) else { continue };
            let m = dir_mtime_ns(&md);
            if known.and_then(|k| k.dirs.get(path)) == Some(&m) {
                unchanged.insert(e.path().to_path_buf());
            }
            dirs.push((path.to_string(), m));
            continue;
        }
        if !e.file_type().is_file() {
            continue;
        }
        if !tags::is_scannable(e.path()) {
            if crate::playlists::m3u::is_playlist(e.path()) {
                if let Some(path) = e.path().to_str() {
                    lists.push(path.to_string());
                }
            }
            continue;
        }
        let Some(path) = e.path().to_str() else { continue };
        if let (Some(k), Some(parent)) = (known, e.path().parent()) {
            if unchanged.contains(parent) {
                if let Some(&(mtime, size)) = k.files.get(path) {
                    out.push(FileStat { path: path.to_string(), folder_id, mtime, size });
                    continue;
                }
            }
        }
        let Ok(md) = e.metadata() else { continue };
        let (mtime, size) = stat(&md);
        out.push(FileStat { path: path.to_string(), folder_id, mtime, size });
    }
    (out, dirs, lists)
}

struct Existing {
    id: i64,
    folder_id: i64,
    mtime: i64,
    size: i64,
    missing: bool,
}

pub struct ReadResult {
    pub file: FileStat,
    pub meta: tags::TrackMeta,
    pub art: Option<String>,
}

pub fn read_one(f: FileStat, art: &ArtCache) -> ReadResult {
    let p = Path::new(&f.path);
    // A parser bug triggered by a malformed file must not abort the scan:
    // treat the file as untagged and unplayable instead.
    let mut meta = std::panic::catch_unwind(|| tags::read(p)).unwrap_or_else(|_| {
        log::warn!("tag reader panicked on {}", f.path);
        tags::TrackMeta {
            title: p.file_stem().and_then(|s| s.to_str()).map(str::to_string),
            codec: "Unreadable file".into(),
            playable: false,
            ..Default::default()
        }
    });
    let pic = meta.picture.take();
    let art_hash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pic.and_then(|d| art.store(&d)).or_else(|| art.folder_art(p))
    }))
    .unwrap_or(None);
    ReadResult { file: f, meta, art: art_hash }
}

const UPSERT: &str = "INSERT INTO tracks(path, folder_id, mtime, size, title, artist, album_artist, album, composer, genre,
   year, track_no, track_total, disc_no, disc_total, bpm, comment, duration_ms, bitrate, sample_rate, channels, codec,
   art_hash, compilation, date_added, missing, playable, sort_title, sort_artist, sort_album,
   rg_track_gain, rg_track_peak, rg_album_gain, rg_album_peak)
 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,0,?26,?27,?28,?29,?30,?31,?32,?33)
 ON CONFLICT(path) DO UPDATE SET folder_id=excluded.folder_id, mtime=excluded.mtime, size=excluded.size,
   title=excluded.title, artist=excluded.artist, album_artist=excluded.album_artist, album=excluded.album,
   composer=excluded.composer, genre=excluded.genre, year=excluded.year, track_no=excluded.track_no,
   track_total=excluded.track_total, disc_no=excluded.disc_no, disc_total=excluded.disc_total, bpm=excluded.bpm,
   comment=excluded.comment, duration_ms=excluded.duration_ms, bitrate=excluded.bitrate,
   sample_rate=excluded.sample_rate, channels=excluded.channels, codec=excluded.codec, art_hash=excluded.art_hash,
   compilation=excluded.compilation, missing=0, playable=excluded.playable, sort_title=excluded.sort_title,
   sort_artist=excluded.sort_artist, sort_album=excluded.sort_album, rg_track_gain=excluded.rg_track_gain,
   rg_track_peak=excluded.rg_track_peak, rg_album_gain=excluded.rg_album_gain, rg_album_peak=excluded.rg_album_peak,
   music_sig=NULL";

pub fn write_one(conn: &Connection, r: &ReadResult, now: i64) -> rusqlite::Result<i64> {
    let m = &r.meta;
    let mut st = conn.prepare_cached(UPSERT)?;
    st.execute(params![
        r.file.path,
        r.file.folder_id,
        r.file.mtime,
        r.file.size,
        m.title,
        m.artist,
        m.album_artist,
        m.album,
        m.composer,
        m.genre,
        m.year,
        m.track_no,
        m.track_total,
        m.disc_no,
        m.disc_total,
        m.bpm,
        m.comment,
        m.duration_ms,
        m.bitrate,
        m.sample_rate,
        m.channels,
        m.codec,
        r.art,
        m.compilation as i64,
        now,
        m.playable as i64,
        m.sort_title,
        m.sort_artist,
        m.sort_album,
        m.rg_track_gain,
        m.rg_track_peak,
        m.rg_album_gain,
        m.rg_album_peak,
    ])?;
    conn.query_row("SELECT id FROM tracks WHERE path=?", [&r.file.path], |row| row.get(0))
}

/// Runs a full scan of all watched folders.
pub fn scan(
    conn: &mut Connection,
    art: &ArtCache,
    cancel: &AtomicBool,
    progress: &dyn Fn(&ScanProgress, bool),
) -> rusqlite::Result<ScanProgress> {
    scan_with(conn, art, cancel, progress, false)
}

/// Like [`scan`]. With `quick`, files in directories whose modification time
/// is unchanged since the last completed scan are not stat'ed. Adding,
/// removing or renaming a file changes its directory's mtime, so only
/// in-place edits of a file are missed (a full scan picks those up).
pub fn scan_with(
    conn: &mut Connection,
    art: &ArtCache,
    cancel: &AtomicBool,
    progress: &dyn Fn(&ScanProgress, bool),
    quick: bool,
) -> rusqlite::Result<ScanProgress> {
    let start = Instant::now();
    let mut p = ScanProgress { phase: "walking".into(), ..Default::default() };
    progress(&p, false);
    art.reset_folder_cache();

    let folders: Vec<(i64, String, bool)> = {
        let mut st = conn.prepare("SELECT id, path, COALESCE(recursive,1) FROM watched_folders")?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };

    // The library as of the last scan.
    let mut existing: HashMap<String, Existing> = HashMap::new();
    {
        // Podcast episodes live outside the watched folders and are managed
        // separately, so the scanner never touches them.
        let mut st = conn.prepare("SELECT id, path, folder_id, mtime, size, missing FROM tracks WHERE podcast_id IS NULL")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                Existing {
                    id: r.get(0)?,
                    folder_id: r.get(2)?,
                    mtime: r.get(3)?,
                    size: r.get(4)?,
                    missing: r.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0,
                },
            ))
        })?;
        for row in rows {
            let (k, v) = row?;
            existing.insert(k, v);
        }
    }

    let known_dirs: HashMap<String, i64> = if quick {
        let mut st = conn.prepare("SELECT path, mtime FROM scanned_dirs")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        v
    } else {
        HashMap::new()
    };
    let known_files: HashMap<String, (i64, i64)> =
        if quick { existing.iter().map(|(k, e)| (k.clone(), (e.mtime, e.size))).collect() } else { HashMap::new() };
    let known = Known { dirs: &known_dirs, files: &known_files };

    // 1. Walk all roots in parallel.
    type Walked = (i64, bool, Vec<FileStat>, Vec<(String, i64)>, Vec<String>);
    let walked: Vec<Walked> = folders
        .par_iter()
        .map(|(id, path, rec)| {
            let root = PathBuf::from(path);
            let reachable = root.is_dir() && std::fs::read_dir(&root).is_ok();
            let (files, dirs, lists) = if reachable {
                walk(*id, &root, *rec, cancel, quick.then_some(&known))
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            (*id, reachable, files, dirs, lists)
        })
        .collect();
    if cancel.load(Ordering::Relaxed) {
        p.phase = "cancelled".into();
        return Ok(p);
    }
    let mut seen_dirs: Vec<(String, i64)> = Vec::new();
    let walked: Vec<(i64, bool, Vec<FileStat>)> = walked
        .into_iter()
        .map(|(id, r, files, dirs, lists)| {
            seen_dirs.extend(dirs);
            p.playlist_files.extend(lists);
            (id, r, files)
        })
        .collect();

    // 2. Diff against the database.

    let excluded: std::collections::HashSet<String> = {
        let mut st = conn.prepare("SELECT path FROM excluded_paths")?;
        let v = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        v
    };
    let mut todo: Vec<FileStat> = Vec::new();
    let mut restore: Vec<i64> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let reachable: HashMap<i64, bool> = walked.iter().map(|(id, r, _)| (*id, *r)).collect();
    for (_, _, files) in walked {
        for f in files {
            p.files_seen += 1;
            if excluded.contains(&f.path) || !seen.insert(f.path.clone()) {
                continue;
            }
            match existing.get(&f.path) {
                Some(e) if e.mtime == f.mtime && e.size == f.size => {
                    if e.missing {
                        restore.push(e.id);
                    }
                    if e.folder_id != f.folder_id {
                        todo.push(f);
                    }
                }
                Some(_) => todo.push(f),
                None => todo.push(f),
            }
        }
    }

    let mut to_delete: Vec<i64> = Vec::new();
    let mut to_missing: Vec<i64> = Vec::new();
    for (path, e) in &existing {
        if seen.contains(path) {
            continue;
        }
        match reachable.get(&e.folder_id) {
            Some(true) => to_delete.push(e.id),
            Some(false) => {
                if !e.missing {
                    to_missing.push(e.id)
                }
            }
            // Tracks outside any watched folder (imported files).
            None => {
                let exists = Path::new(path).exists();
                if !exists && !e.missing {
                    to_missing.push(e.id);
                } else if exists && e.missing {
                    restore.push(e.id);
                }
            }
        }
    }

    {
        let tx = conn.transaction()?;
        for id in &to_delete {
            tx.execute("DELETE FROM tracks WHERE id=?", [id])?;
        }
        for id in &to_missing {
            tx.execute("UPDATE tracks SET missing=1 WHERE id=?", [id])?;
        }
        for id in &restore {
            tx.execute("UPDATE tracks SET missing=0 WHERE id=?", [id])?;
        }
        if !to_delete.is_empty() {
            crate::playlists::prune_orphans(&tx)?;
        }
        tx.commit()?;
    }
    p.removed = to_delete.len();
    p.missing = to_missing.len();
    p.restored = restore.len();
    p.total = todo.len();
    p.phase = "reading".into();
    p.elapsed_ms = start.elapsed().as_millis() as u64;
    progress(&p, p.removed + p.missing + p.restored > 0);

    // 3/4. Read tags in parallel, write in batches.
    let now = crate::db::now_secs();
    let mut remaining = todo;
    while !remaining.is_empty() {
        if cancel.load(Ordering::Relaxed) {
            p.phase = "cancelled".into();
            break;
        }
        let rest = remaining.split_off(remaining.len().min(BATCH));
        let chunk = std::mem::replace(&mut remaining, rest);
        let results: Vec<ReadResult> = chunk.into_par_iter().map(|f| read_one(f, art)).collect();
        let tx = conn.transaction()?;
        for r in &results {
            let is_new = !existing.contains_key(&r.file.path);
            write_one(&tx, r, now)?;
            if is_new {
                p.added += 1;
            } else {
                p.updated += 1;
            }
        }
        tx.commit()?;
        p.done += results.len();
        p.elapsed_ms = start.elapsed().as_millis() as u64;
        progress(&p, true);
    }

    if p.phase != "cancelled" {
        let ts = crate::db::now_secs();
        for (id, ok) in &reachable {
            if *ok {
                conn.execute("UPDATE watched_folders SET last_scan=? WHERE id=?", params![ts, id])?;
            }
        }
        // Only now is every file in these directories in the database, so
        // the next quick scan may trust their mtimes.
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM scanned_dirs", [])?;
        {
            let mut st = tx.prepare("INSERT OR REPLACE INTO scanned_dirs(path, mtime) VALUES (?, ?)")?;
            for (path, m) in &seen_dirs {
                st.execute(params![path, m])?;
            }
        }
        tx.commit()?;
        p.phase = "done".into();
    }
    p.elapsed_ms = start.elapsed().as_millis() as u64;
    let _ = conn.execute_batch("PRAGMA optimize;");
    Ok(p)
}

pub fn watched_folders(conn: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut st = conn.prepare("SELECT id, path FROM watched_folders")?;
    let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

/// The watched folder a file lives in, or 0 for a file outside them all.
pub fn folder_for(folders: &[(i64, String)], path: &str) -> i64 {
    folders.iter().find(|(_, root)| Path::new(path).starts_with(root)).map(|(id, _)| *id).unwrap_or(0)
}

/// Adds individual files (drag-and-drop or playlist import). Returns ids in
/// the same order; files that can't be added are skipped.
pub fn import_files(conn: &mut Connection, art: &ArtCache, paths: &[PathBuf]) -> rusqlite::Result<Vec<i64>> {
    let folders = watched_folders(conn)?;
    let mut files: Vec<PathBuf> = Vec::new();
    for p in paths {
        if p.is_dir() {
            for e in WalkDir::new(p).into_iter().flatten() {
                if e.file_type().is_file() && tags::is_scannable(e.path()) {
                    files.push(e.path().to_path_buf());
                }
            }
        } else if tags::is_scannable(p) {
            files.push(p.clone());
        }
    }
    let stats: Vec<FileStat> = files
        .iter()
        .filter_map(|p| {
            let md = std::fs::metadata(p).ok()?;
            let (mtime, size) = stat(&md);
            let path = p.to_str()?.to_string();
            let folder_id = folder_for(&folders, &path);
            Some(FileStat { path, folder_id, mtime, size })
        })
        .collect();
    let mut ids = Vec::new();
    let mut need: Vec<FileStat> = Vec::new();
    let mut order: Vec<String> = Vec::new();
    for f in stats {
        order.push(f.path.clone());
        let known: Option<(i64, i64, i64)> = conn
            .query_row("SELECT id, mtime, size FROM tracks WHERE path=?", [&f.path], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .ok();
        match known {
            Some((_, m, s)) if m == f.mtime && s == f.size => {}
            _ => need.push(f),
        }
    }
    let results: Vec<ReadResult> = need.into_par_iter().map(|f| read_one(f, art)).collect();
    let now = crate::db::now_secs();
    let tx = conn.transaction()?;
    for r in &results {
        write_one(&tx, r, now)?;
    }
    tx.commit()?;
    for path in order {
        if let Ok(id) = conn.query_row("SELECT id FROM tracks WHERE path=?", [&path], |r| r.get(0)) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Re-reads one file's tags after an edit.
pub fn refresh_file(conn: &Connection, art: &ArtCache, id: i64) -> rusqlite::Result<()> {
    let (path, folder_id): (String, i64) =
        conn.query_row("SELECT path, folder_id FROM tracks WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let md = std::fs::metadata(&path).map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
    let (mtime, size) = stat(&md);
    let r = read_one(FileStat { path, folder_id, mtime, size }, art);
    write_one(conn, &r, crate::db::now_secs())?;
    Ok(())
}

/// Brings specific files up to date, for change notifications (Android's
/// MediaStore). New or changed files are read; files that no longer exist
/// are removed, or flagged missing if their watched folder is unreachable.
/// Returns (added, updated, removed).
pub fn refresh_paths(conn: &mut Connection, art: &ArtCache, paths: &[String]) -> rusqlite::Result<(usize, usize, usize)> {
    let folders = watched_folders(conn)?;
    let mut need: Vec<FileStat> = Vec::new();
    let mut new_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut gone: Vec<(i64, bool)> = Vec::new();
    for path in paths {
        let p = Path::new(path);
        let known: Option<(i64, i64, i64)> = conn
            .query_row("SELECT id, mtime, size FROM tracks WHERE path=?", [path], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        match std::fs::metadata(p) {
            Ok(md) if md.is_file() && tags::is_scannable(p) => {
                let excluded: bool =
                    conn.query_row("SELECT count(*) FROM excluded_paths WHERE path=?", [path], |r| r.get::<_, i64>(0))?
                        > 0;
                let (mtime, size) = stat(&md);
                match known {
                    Some((_, m, s)) if m == mtime && s == size => {}
                    _ if excluded => {}
                    _ => {
                        if known.is_none() {
                            new_paths.insert(path.clone());
                        }
                        need.push(FileStat { path: path.clone(), folder_id: folder_for(&folders, path), mtime, size });
                    }
                }
            }
            _ => {
                if let Some((id, _, _)) = known {
                    let root = folders.iter().find(|(_, r)| p.starts_with(r)).map(|(_, r)| r.as_str());
                    let reachable = root.map(|r| Path::new(r).is_dir()).unwrap_or(false);
                    gone.push((id, reachable));
                }
            }
        }
    }
    let results: Vec<ReadResult> = need.into_par_iter().map(|f| read_one(f, art)).collect();
    let now = crate::db::now_secs();
    let tx = conn.transaction()?;
    let (mut added, mut updated, mut removed) = (0, 0, 0);
    for r in &results {
        write_one(&tx, r, now)?;
        if new_paths.contains(&r.file.path) {
            added += 1;
        } else {
            updated += 1;
        }
    }
    for (id, reachable) in &gone {
        if *reachable {
            tx.execute("DELETE FROM tracks WHERE id=?", [id])?;
            removed += 1;
        } else {
            tx.execute("UPDATE tracks SET missing=1 WHERE id=?", [id])?;
        }
    }
    if removed > 0 {
        crate::playlists::prune_orphans(&tx)?;
    }
    tx.commit()?;
    Ok((added, updated, removed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    /// Writes a tiny valid WAV so lofty and the walker have something real.
    fn wav(path: &Path, frames: u32) {
        let mut b = Vec::new();
        let data_len = frames * 4;
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&44100u32.to_le_bytes());
        b.extend_from_slice(&(44100u32 * 4).to_le_bytes());
        b.extend_from_slice(&4u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn scan_add_change_remove_missing() {
        let dir = std::env::temp_dir().join(format!("xt-scan-{}-{}", std::process::id(), rand::random::<u32>()));
        let lib = dir.join("lib");
        std::fs::create_dir_all(lib.join("Artist/Album")).unwrap();
        for i in 0..5 {
            wav(&lib.join(format!("Artist/Album/{i:02} Song.wav")), 4410);
        }
        std::fs::write(lib.join("notes.txt"), "x").unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        let art = ArtCache::new(dir.join("art"));
        let mut conn = db.open_secondary().unwrap();
        conn.execute("INSERT INTO watched_folders(path) VALUES (?)", [lib.to_str().unwrap()]).unwrap();
        let cancel = AtomicBool::new(false);
        let noop = |_: &ScanProgress, _: bool| {};

        let r = scan(&mut conn, &art, &cancel, &noop).unwrap();
        assert_eq!((r.added, r.updated, r.removed), (5, 0, 0));
        let dur: i64 = conn.query_row("SELECT duration_ms FROM tracks LIMIT 1", [], |r| r.get(0)).unwrap();
        assert_eq!(dur, 100);

        // No-op rescan touches nothing.
        let r = scan(&mut conn, &art, &cancel, &noop).unwrap();
        assert_eq!((r.added, r.updated, r.removed, r.total), (0, 0, 0, 0));

        // Change one, delete one, add one.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        wav(&lib.join("Artist/Album/00 Song.wav"), 8820);
        std::fs::remove_file(lib.join("Artist/Album/01 Song.wav")).unwrap();
        wav(&lib.join("new.wav"), 100);
        let r = scan(&mut conn, &art, &cancel, &noop).unwrap();
        assert_eq!((r.added, r.updated, r.removed), (1, 1, 1));

        // Unreachable folder: tracks are flagged missing, not deleted.
        let moved = dir.join("moved");
        std::fs::rename(&lib, &moved).unwrap();
        let r = scan(&mut conn, &art, &cancel, &noop).unwrap();
        assert_eq!(r.missing, 5);
        let n: i64 = conn.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 5);
        std::fs::rename(&moved, &lib).unwrap();
        let r = scan(&mut conn, &art, &cancel, &noop).unwrap();
        assert_eq!(r.restored, 5);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn quick_scan_skips_unchanged_dirs() {
        let dir = std::env::temp_dir().join(format!("xt-quick-{}-{}", std::process::id(), rand::random::<u32>()));
        let lib = dir.join("lib");
        std::fs::create_dir_all(lib.join("A/One")).unwrap();
        std::fs::create_dir_all(lib.join("B/Two")).unwrap();
        for i in 0..3 {
            wav(&lib.join(format!("A/One/{i}.wav")), 4410);
            wav(&lib.join(format!("B/Two/{i}.wav")), 4410);
        }
        let db = Db::open(&dir.join("t.db")).unwrap();
        let art = ArtCache::new(dir.join("art"));
        let mut conn = db.open_secondary().unwrap();
        conn.execute("INSERT INTO watched_folders(path) VALUES (?)", [lib.to_str().unwrap()]).unwrap();
        let cancel = AtomicBool::new(false);
        let noop = |_: &ScanProgress, _: bool| {};

        let r = scan_with(&mut conn, &art, &cancel, &noop, true).unwrap();
        assert_eq!(r.added, 6);
        let dirs: i64 = conn.query_row("SELECT count(*) FROM scanned_dirs", [], |r| r.get(0)).unwrap();
        assert_eq!(dirs, 5);

        // Nothing changed.
        let r = scan_with(&mut conn, &art, &cancel, &noop, true).unwrap();
        assert_eq!((r.added, r.updated, r.removed, r.files_seen), (0, 0, 0, 6));

        // Add, delete and rename in different folders.
        std::thread::sleep(std::time::Duration::from_millis(20));
        wav(&lib.join("A/One/new.wav"), 100);
        std::fs::remove_file(lib.join("B/Two/0.wav")).unwrap();
        std::fs::rename(lib.join("B/Two/1.wav"), lib.join("B/Two/renamed.wav")).unwrap();
        let r = scan_with(&mut conn, &art, &cancel, &noop, true).unwrap();
        assert_eq!((r.added, r.removed), (2, 2));

        // An in-place edit is invisible to a quick scan but not to a full one.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let f = lib.join("A/One/2.wav");
        let before = std::fs::metadata(lib.join("A/One")).unwrap().modified().unwrap();
        wav(&f, 8820);
        assert_eq!(std::fs::metadata(lib.join("A/One")).unwrap().modified().unwrap(), before);
        let r = scan_with(&mut conn, &art, &cancel, &noop, true).unwrap();
        assert_eq!(r.updated, 0);
        let r = scan(&mut conn, &art, &cancel, &noop).unwrap();
        assert_eq!(r.updated, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refresh_paths_adds_updates_removes() {
        let dir = std::env::temp_dir().join(format!("xt-refresh-{}-{}", std::process::id(), rand::random::<u32>()));
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        wav(&lib.join("a.wav"), 4410);
        wav(&lib.join("b.wav"), 4410);
        let db = Db::open(&dir.join("t.db")).unwrap();
        let art = ArtCache::new(dir.join("art"));
        let mut conn = db.open_secondary().unwrap();
        conn.execute("INSERT INTO watched_folders(path) VALUES (?)", [lib.to_str().unwrap()]).unwrap();
        scan(&mut conn, &art, &AtomicBool::new(false), &|_: &ScanProgress, _: bool| {}).unwrap();

        std::thread::sleep(std::time::Duration::from_millis(1100));
        wav(&lib.join("a.wav"), 8820);
        std::fs::remove_file(lib.join("b.wav")).unwrap();
        wav(&lib.join("c.wav"), 100);
        let p = |n: &str| lib.join(n).to_str().unwrap().to_string();
        let r = refresh_paths(&mut conn, &art, &[p("a.wav"), p("b.wav"), p("c.wav"), p("nope.wav")]).unwrap();
        assert_eq!(r, (1, 1, 1));
        let folder: i64 = conn.query_row("SELECT folder_id FROM tracks WHERE path=?", [p("c.wav")], |r| r.get(0)).unwrap();
        assert!(folder > 0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
