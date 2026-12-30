// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Imports playlist files (VLC's XSPF, M3U/M3U8, PLS) as static playlists,
//! and keeps imported playlists in step with their files.
//!
//! Entries are matched to library songs by exact path first, then by the
//! longest matching tail of the path ("Artist/Album/01 Song.flac"), so a
//! playlist saved by VLC on a Mac or PC still finds the copies on the phone.
//! Imported files are remembered in `playlist_imports`; a later sync only
//! re-reads a file whose mtime or size changed, and never brings back a
//! playlist the user deleted.

use super::m3u;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// The playlist folder that imported playlists go in.
pub const FOLDER_NAME: &str = "Imported";
const FOLDER_KEY: &str = "import_folder_id";
/// Settings key: "1" puts new imported playlists at the top level instead.
pub const ROOT_KEY: &str = "import_to_root";

#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub playlist_id: i64,
    pub name: String,
    pub matched: usize,
    pub missing: usize,
    /// False when an existing imported playlist was updated instead.
    pub created: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    pub created: usize,
    pub updated: usize,
}

/// Library songs keyed by lower-cased, NFC-normalised file name.
pub struct Matcher {
    by_path: HashMap<String, i64>,
    by_name: HashMap<String, Vec<(i64, Vec<String>)>>,
}

fn norm(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

/// Path components, normalised, last first.
fn tail(p: &str) -> Vec<String> {
    p.split(['/', '\\']).filter(|c| !c.is_empty()).rev().map(norm).collect()
}

impl Matcher {
    pub fn load(conn: &Connection) -> rusqlite::Result<Matcher> {
        let mut by_path = HashMap::new();
        let mut by_name: HashMap<String, Vec<(i64, Vec<String>)>> = HashMap::new();
        let mut st = conn.prepare("SELECT id, path FROM tracks WHERE missing=0")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, path) = row?;
            let t = tail(&path);
            if let Some(name) = t.first() {
                by_name.entry(name.clone()).or_default().push((id, t.into_iter().take(4).collect()));
            }
            by_path.insert(path, id);
        }
        Ok(Matcher { by_path, by_name })
    }

    /// The library song for a playlist entry, if any.
    pub fn find(&self, path: &Path) -> Option<i64> {
        let s = path.to_str()?;
        if let Some(&id) = self.by_path.get(s) {
            return Some(id);
        }
        let want = tail(s);
        let cands = self.by_name.get(want.first()?)?;
        if cands.len() == 1 {
            return Some(cands[0].0);
        }
        // Several songs share the file name ("01 Intro.mp3"): take the one
        // whose parent folders match furthest; give up on a tie.
        let score = |c: &Vec<String>| c.iter().zip(&want).take_while(|(a, b)| a == b).count();
        let mut best: Option<(usize, i64)> = None;
        let mut tie = false;
        for (id, comps) in cands {
            let s = score(comps);
            match best {
                Some((b, _)) if s < b => {}
                Some((b, _)) if s == b => tie = true,
                _ => {
                    best = Some((s, *id));
                    tie = false;
                }
            }
        }
        match best {
            Some((s, id)) if s >= 2 && !tie => Some(id),
            _ => None,
        }
    }
}

/// A playlist name: one line, trimmed and not too long.
fn clean_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.trim();
    if s.is_empty() {
        "Imported Playlist".into()
    } else {
        s.chars().take(120).collect()
    }
}

/// The name for a playlist from `file_name`, or the title inside the file.
pub fn name_for(parsed: &m3u::Parsed, file_name: &str) -> String {
    match &parsed.title {
        Some(t) if !t.trim().is_empty() => clean_name(t),
        _ => clean_name(Path::new(file_name).file_stem().and_then(|s| s.to_str()).unwrap_or(file_name)),
    }
}

/// The "Imported" playlist folder, created when first needed (and again if
/// the user deleted it).
fn folder(conn: &mut Connection) -> rusqlite::Result<i64> {
    let saved: Option<i64> = crate::settings::get(conn, FOLDER_KEY)?.and_then(|s| s.parse().ok());
    if let Some(id) = saved {
        let ok: Option<i64> =
            conn.query_row("SELECT id FROM playlists WHERE id=? AND kind='folder'", [id], |r| r.get(0)).optional()?;
        if ok.is_some() {
            return Ok(id);
        }
    }
    let id = super::create(conn, FOLDER_NAME, "folder", None, &[], None)?;
    crate::settings::set(conn, FOLDER_KEY, &id.to_string())?;
    Ok(id)
}

/// Where a new imported playlist goes: the "Imported" folder, or the top
/// level when the user chose that.
fn parent(conn: &mut Connection) -> rusqlite::Result<Option<i64>> {
    if crate::settings::get(conn, ROOT_KEY)?.as_deref() == Some("1") {
        return Ok(None);
    }
    folder(conn).map(Some)
}

/// Moves everything in the "Imported" folder up into the folder's parent,
/// keeping their order, and removes the then-empty folder. Returns how many
/// playlists moved.
pub fn move_out_of_folder(conn: &mut Connection) -> rusqlite::Result<usize> {
    let saved: Option<i64> = crate::settings::get(conn, FOLDER_KEY)?.and_then(|s| s.parse().ok());
    let Some(id) = saved else { return Ok(0) };
    let Some(up) = conn
        .query_row("SELECT parent_id FROM playlists WHERE id=? AND kind='folder'", [id], |r| r.get::<_, Option<i64>>(0))
        .optional()?
    else {
        return Ok(0);
    };
    let kids: Vec<i64> = {
        let mut st = conn.prepare("SELECT id FROM playlists WHERE parent_id=? ORDER BY position, id")?;
        let v = st.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        v
    };
    for &k in &kids {
        // Each goes just before the folder, so they end up where it was.
        super::move_node(conn, k, up, Some(id)).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    }
    super::delete(conn, id)?;
    Ok(kids.len())
}

fn playlist_exists(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM playlists WHERE id=? AND kind='static'", [id], |_| Ok(())).optional()?.is_some())
}

/// Library ids for the entries that match, and how many didn't.
fn match_all(m: &Matcher, paths: &[PathBuf]) -> (Vec<i64>, usize) {
    let mut ids = Vec::with_capacity(paths.len());
    let mut missing = 0;
    for p in paths {
        match m.find(p) {
            Some(id) => ids.push(id),
            None => missing += 1,
        }
    }
    (ids, missing)
}

/// Imports a parsed playlist. With `source` (the file's path, mtime and
/// size), the import is remembered; importing the same file again updates
/// its playlist instead of making a second one.
pub fn import(
    conn: &mut Connection,
    matcher: &Matcher,
    parsed: &m3u::Parsed,
    name: &str,
    source: Option<(&str, i64, i64)>,
) -> rusqlite::Result<ImportReport> {
    let (ids, missing) = match_all(matcher, &parsed.paths);
    let prior: Option<i64> = match source {
        Some((path, _, _)) => conn
            .query_row("SELECT playlist_id FROM playlist_imports WHERE path=?", [path], |r| r.get(0))
            .optional()?,
        None => None,
    };
    let (id, created) = match prior {
        Some(id) if playlist_exists(conn, id)? => {
            super::set_tracks(conn, id, &ids)?;
            (id, false)
        }
        _ => {
            let parent = parent(conn)?;
            (super::create(conn, name, "static", parent, &ids, None)?, true)
        }
    };
    if let Some((path, mtime, size)) = source {
        conn.execute(
            "INSERT OR REPLACE INTO playlist_imports(path, playlist_id, mtime, size) VALUES (?,?,?,?)",
            params![path, id, mtime, size],
        )?;
    }
    Ok(ImportReport { playlist_id: id, name: name.to_string(), matched: ids.len(), missing, created })
}

/// Brings playlists in from `files` (found by the scanner) and from files
/// imported before: new files become playlists, changed files update theirs.
/// A file whose songs aren't in the library yet is left for the next sync.
pub fn sync(conn: &mut Connection, files: &[String]) -> rusqlite::Result<SyncReport> {
    let mut known: HashMap<String, (i64, i64, i64)> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT path, playlist_id, mtime, size FROM playlist_imports")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?;
        for row in rows {
            let (k, v) = row?;
            known.insert(k, v);
        }
    }
    let mut all: Vec<String> = files.to_vec();
    all.extend(known.keys().cloned());
    all.sort();
    all.dedup();

    let mut report = SyncReport::default();
    let mut matcher: Option<Matcher> = None;
    for path in &all {
        let p = Path::new(path);
        let Ok(md) = std::fs::metadata(p) else { continue };
        if !md.is_file() || !m3u::is_playlist(p) {
            continue;
        }
        let (mtime, size) = crate::scanner::stat(&md);
        match known.get(path) {
            Some(&(_, m, s)) if m == mtime && s == size => continue,
            // Deleted by the user: remember the new mtime, but don't recreate it.
            Some(&(id, _, _)) if !playlist_exists(conn, id)? => {
                conn.execute("UPDATE playlist_imports SET mtime=?, size=? WHERE path=?", params![mtime, size, path])?;
                continue;
            }
            _ => {}
        }
        let Ok(parsed) = m3u::read_parsed(p) else { continue };
        if matcher.is_none() {
            matcher = Some(Matcher::load(conn)?);
        }
        let m = matcher.as_ref().unwrap();
        let is_new = !known.contains_key(path);
        if is_new && match_all(m, &parsed.paths).0.is_empty() {
            continue;
        }
        let name = name_for(&parsed, p.file_name().and_then(|n| n.to_str()).unwrap_or("Playlist"));
        let r = import(conn, m, &parsed, &name, Some((path, mtime, size)))?;
        if r.created {
            report.created += 1;
        } else {
            report.updated += 1;
        }
    }
    Ok(report)
}

/// Playlist files under `root` (hidden folders skipped), at most `max`.
pub fn find_files(root: &Path, depth: usize, max: usize) -> Vec<String> {
    walkdir::WalkDir::new(root)
        .max_depth(depth)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_str().map(|n| n.starts_with('.')).unwrap_or(true))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && m3u::is_playlist(e.path()))
        .filter_map(|e| e.path().to_str().map(str::to_string))
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn add(c: &Connection, path: &str) -> i64 {
        c.execute("INSERT INTO tracks(path, folder_id, mtime, size, title, date_added) VALUES (?,1,0,1,'x',0)", [path])
            .unwrap();
        c.last_insert_rowid()
    }

    #[test]
    fn vlc_xspf_from_a_mac_matches_by_suffix() {
        let dir = std::env::temp_dir().join(format!("xt-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("lib.db")).unwrap();
        let xspf = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE x [<!ENTITY boom "&boom;&boom;">]>
<playlist xmlns="http://xspf.org/ns/0/" version="1">
  <title>Road &amp; Trip</title>
  <trackList>
    <track><location>file:///Users/me/Music/Miles%20Davis/Kind%20of%20Blue/01%20So%20What.flac</location><title>So What</title></track>
    <track><location>file:///Users/me/Music/Other/Live/01%20Intro.mp3</location></track>
    <track><location>file:///C:/Music/Cafe%CC%81/02%20Song.mp3</location></track>
    <track><location>http://radio.example/stream</location></track>
    <track><location>file:///Users/me/Music/Nope/missing.mp3</location></track>
  </trackList>
</playlist>"#;
        db.with(|c| {
            let so_what = add(c, "/storage/emulated/0/Music/Miles Davis/Kind of Blue/01 So What.flac");
            add(c, "/storage/emulated/0/Music/A/Live/01 Intro.mp3");
            let intro = add(c, "/storage/emulated/0/Music/Other/Live/01 Intro.mp3");
            let cafe = add(c, "/storage/emulated/0/Music/Café/02 Song.mp3");
            let parsed = m3u::parse(xspf.as_bytes(), "road.xspf", None).unwrap();
            assert_eq!(parsed.title.as_deref(), Some("Road & Trip"));
            assert_eq!(parsed.paths.len(), 4, "the stream is skipped");
            let m = Matcher::load(c)?;
            let name = name_for(&parsed, "road.xspf");
            let r = import(c, &m, &parsed, &name, None)?;
            assert!(r.created);
            assert_eq!((r.matched, r.missing), (3, 1));
            assert_eq!(super::super::track_ids(c, r.playlist_id)?, vec![so_what, intro, cafe]);
            let parent: Option<i64> =
                c.query_row("SELECT parent_id FROM playlists WHERE id=?", [r.playlist_id], |x| x.get(0))?;
            assert!(parent.is_some());

            // Moved up out of "Imported": the folder goes, the playlist stays.
            assert_eq!(move_out_of_folder(c)?, 1);
            let parent: Option<i64> =
                c.query_row("SELECT parent_id FROM playlists WHERE id=?", [r.playlist_id], |x| x.get(0))?;
            assert!(parent.is_none());
            let folders: i64 = c.query_row("SELECT COUNT(*) FROM playlists WHERE kind='folder'", [], |x| x.get(0))?;
            assert_eq!(folders, 0);

            // With the top-level option on, new imports skip the folder.
            crate::settings::set(c, ROOT_KEY, "1")?;
            let r2 = import(c, &m, &parsed, "Second", None)?;
            let parent: Option<i64> =
                c.query_row("SELECT parent_id FROM playlists WHERE id=?", [r2.playlist_id], |x| x.get(0))?;
            assert!(parent.is_none());
            Ok(())
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sync_creates_updates_and_respects_deletes() {
        let dir = std::env::temp_dir().join(format!("xt-sync-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("lib.db")).unwrap();
        let a = dir.join("a.mp3").to_str().unwrap().to_string();
        let b = dir.join("b.mp3").to_str().unwrap().to_string();
        let list = dir.join("Mix.m3u8");
        let list_s = list.to_str().unwrap().to_string();
        std::fs::write(&list, "#EXTM3U\n#EXTVLCOPT:start-time=1\na.mp3\n").unwrap();
        db.with(|c| {
            // Nothing matches yet: no playlist, and it's tried again later.
            assert_eq!(sync(c, &[list_s.clone()])?.created, 0);
            let ia = add(c, &a);
            let ib = add(c, &b);
            let r = sync(c, &[list_s.clone()])?;
            assert_eq!((r.created, r.updated), (1, 0));
            let id: i64 = c.query_row("SELECT playlist_id FROM playlist_imports", [], |x| x.get(0))?;
            assert_eq!(c.query_row("SELECT name FROM playlists WHERE id=?", [id], |x| x.get::<_, String>(0))?, "Mix");
            // Unchanged: nothing to do.
            assert_eq!(sync(c, &[list_s.clone()])?.updated, 0);
            // Edited (size changes): the playlist follows.
            std::fs::write(&list, "#EXTM3U\na.mp3\nb.mp3\n").unwrap();
            assert_eq!(sync(c, &[])?.updated, 1, "known files are checked even if not passed in");
            assert_eq!(super::super::track_ids(c, id)?, vec![ia, ib]);
            // Deleted by the user: not brought back.
            super::super::delete(c, id)?;
            std::fs::write(&list, "#EXTM3U\nb.mp3\n").unwrap();
            let r = sync(c, &[list_s.clone()])?;
            assert_eq!((r.created, r.updated), (0, 0));
            Ok(())
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
