// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! SQLite storage: schema, migrations and connection handling.
//!
//! The UI-facing connection lives behind a mutex in [`Db`]; long-running
//! work (scanner, play-count updates) opens its own connection with
//! [`Db::open_secondary`] so WAL mode lets readers proceed while it writes.

pub mod browse;
pub mod queries;

use parking_lot::Mutex;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub struct Db {
    pub path: PathBuf,
    conn: Mutex<Connection>,
}

const SCHEMA_VERSION: i64 = 7;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS tracks (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  folder_id INTEGER NOT NULL,
  mtime INTEGER NOT NULL, size INTEGER NOT NULL,
  title TEXT, artist TEXT, album_artist TEXT, album TEXT, composer TEXT,
  genre TEXT, year INTEGER, track_no INTEGER, track_total INTEGER,
  disc_no INTEGER, disc_total INTEGER, bpm INTEGER, comment TEXT,
  duration_ms INTEGER, bitrate INTEGER, sample_rate INTEGER, channels INTEGER,
  codec TEXT, art_hash TEXT, compilation INTEGER DEFAULT 0,
  rating INTEGER DEFAULT 0, play_count INTEGER DEFAULT 0,
  last_played INTEGER, date_added INTEGER NOT NULL, missing INTEGER DEFAULT 0,
  playable INTEGER DEFAULT 1,
  sort_title TEXT, sort_artist TEXT, sort_album TEXT
);
CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(sort_artist, sort_album, disc_no, track_no);
CREATE INDEX IF NOT EXISTS idx_tracks_album  ON tracks(sort_album, disc_no, track_no);
CREATE INDEX IF NOT EXISTS idx_tracks_genre  ON tracks(genre);
CREATE INDEX IF NOT EXISTS idx_tracks_folder ON tracks(folder_id);
CREATE INDEX IF NOT EXISTS idx_tracks_added  ON tracks(date_added);
CREATE INDEX IF NOT EXISTS idx_tracks_played ON tracks(last_played);

CREATE VIRTUAL TABLE IF NOT EXISTS tracks_fts USING fts5(
  title, artist, album, composer, genre, album_artist,
  content='tracks', content_rowid='id', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS tracks_ai AFTER INSERT ON tracks BEGIN
  INSERT INTO tracks_fts(rowid, title, artist, album, composer, genre, album_artist)
  VALUES (new.id, new.title, new.artist, new.album, new.composer, new.genre, new.album_artist);
END;
CREATE TRIGGER IF NOT EXISTS tracks_ad AFTER DELETE ON tracks BEGIN
  INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album, composer, genre, album_artist)
  VALUES ('delete', old.id, old.title, old.artist, old.album, old.composer, old.genre, old.album_artist);
END;
CREATE TRIGGER IF NOT EXISTS tracks_au AFTER UPDATE OF title, artist, album, composer, genre, album_artist ON tracks BEGIN
  INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album, composer, genre, album_artist)
  VALUES ('delete', old.id, old.title, old.artist, old.album, old.composer, old.genre, old.album_artist);
  INSERT INTO tracks_fts(rowid, title, artist, album, composer, genre, album_artist)
  VALUES (new.id, new.title, new.artist, new.album, new.composer, new.genre, new.album_artist);
END;

CREATE TABLE IF NOT EXISTS watched_folders (
  id INTEGER PRIMARY KEY, path TEXT UNIQUE, last_scan INTEGER, recursive INTEGER DEFAULT 1
);

CREATE TABLE IF NOT EXISTS playlists (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL,
  kind TEXT NOT NULL,
  parent_id INTEGER, position INTEGER,
  smart_rules TEXT,
  match_all INTEGER DEFAULT 1, limit_value INTEGER, limit_unit TEXT, limit_sort TEXT,
  live_update INTEGER DEFAULT 1,
  expanded INTEGER DEFAULT 1
);
CREATE TABLE IF NOT EXISTS playlist_tracks (
  playlist_id INTEGER, track_id INTEGER, position INTEGER,
  PRIMARY KEY (playlist_id, position)
);
CREATE INDEX IF NOT EXISTS idx_pt_track ON playlist_tracks(track_id);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS excluded_paths (path TEXT PRIMARY KEY);
"#;

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=OFF;
         PRAGMA temp_store=MEMORY; PRAGMA cache_size=-32000; PRAGMA busy_timeout=5000;",
    )
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        let conn = Connection::open(path)?;
        configure(&conn)?;
        migrate(&conn)?;
        Ok(Db { path: path.to_path_buf(), conn: Mutex::new(conn) })
    }

    /// A separate connection for background work.
    pub fn open_secondary(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.path)?;
        configure(&conn)?;
        Ok(conn)
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        let mut c = self.conn.lock();
        f(&mut c).map_err(|e| e.to_string())
    }
}

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        conn.execute_batch(SCHEMA_V1)?;
    }
    if version < 2 {
        // ReplayGain. Zeroing mtime makes the next Update Library re-read
        // every file so existing tracks pick up their gain tags.
        conn.execute_batch(
            "ALTER TABLE tracks ADD COLUMN rg_track_gain REAL;
             ALTER TABLE tracks ADD COLUMN rg_track_peak REAL;
             ALTER TABLE tracks ADD COLUMN rg_album_gain REAL;
             ALTER TABLE tracks ADD COLUMN rg_album_peak REAL;
             UPDATE tracks SET mtime = 0;",
        )?;
    }
    if version < 3 {
        // Music.app sync: the Music persistent id and a signature of Music's
        // metadata per song, and the id of each mirrored playlist.
        conn.execute_batch(
            "ALTER TABLE tracks ADD COLUMN music_pid TEXT;
             ALTER TABLE tracks ADD COLUMN music_sig TEXT;
             CREATE INDEX IF NOT EXISTS idx_tracks_music ON tracks(music_pid);
             ALTER TABLE playlists ADD COLUMN music_pid TEXT;
             ALTER TABLE playlists ADD COLUMN music_kind TEXT;",
        )?;
    }
    if version < 4 {
        // Quick rescans: each scanned directory's modification time (ns).
        // A directory whose mtime is unchanged has the same entries, so its
        // files needn't be stat'ed again.
        conn.execute_batch("CREATE TABLE IF NOT EXISTS scanned_dirs (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL);")?;
    }
    if version < 5 {
        // Playlist files imported as playlists (VLC XSPF, M3U, PLS), so a
        // rescan can update them when the file changes.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS playlist_imports (
               path TEXT PRIMARY KEY, playlist_id INTEGER NOT NULL, mtime INTEGER NOT NULL, size INTEGER NOT NULL
             );",
        )?;
    }
    if version < 6 {
        // Podcasts. Each subscription is a row in `podcasts`; its episodes are
        // stored as normal `tracks` rows tagged with `podcast_id`, so they play
        // through the same engine, queue and Now Playing. `source_url` keeps the
        // episode's original enclosure URL (the `path` becomes the downloaded
        // file once played). Podcast tracks are excluded from the music library,
        // the scanner and Party Mix.
        conn.execute_batch(
            "ALTER TABLE tracks ADD COLUMN podcast_id INTEGER;
             ALTER TABLE tracks ADD COLUMN source_url TEXT;
             CREATE INDEX IF NOT EXISTS idx_tracks_podcast ON tracks(podcast_id);
             CREATE TABLE IF NOT EXISTS podcasts (
               id INTEGER PRIMARY KEY,
               feed_url TEXT NOT NULL UNIQUE,
               title TEXT, author TEXT, image_url TEXT, description TEXT,
               art_hash TEXT, last_refresh INTEGER
             );",
        )?;
    }
    if version < 7 {
        // Track checkboxes (classic iTunes style): unchecked tracks are skipped
        // during sequential and shuffled playback unless played explicitly.
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN enabled INTEGER DEFAULT 1;")?;
    }
    if version < SCHEMA_VERSION {
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    }
    Ok(())
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Lower-cased sort key with a leading English article removed.
pub fn sort_key(s: &str) -> String {
    let l = s.trim().to_lowercase();
    for art in ["the ", "a ", "an "] {
        if let Some(rest) = l.strip_prefix(art) {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_keys() {
        assert_eq!(sort_key("The Beatles"), "beatles");
        assert_eq!(sort_key("A"), "a");
        assert_eq!(sort_key("  Abba "), "abba");
    }

    #[test]
    fn schema_creates() {
        let dir = std::env::temp_dir().join(format!("xt-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        let n: i64 = db.with(|c| c.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))).unwrap();
        assert_eq!(n, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
