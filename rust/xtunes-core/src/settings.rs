// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Watched folders and key/value preferences.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchedFolder {
    pub id: i64,
    pub path: String,
    pub recursive: bool,
    pub last_scan: Option<i64>,
    pub track_count: i64,
    pub reachable: bool,
}

pub fn folders(conn: &Connection) -> rusqlite::Result<Vec<WatchedFolder>> {
    let mut st = conn.prepare(
        "SELECT f.id, f.path, COALESCE(f.recursive,1), f.last_scan,
           (SELECT count(*) FROM tracks t WHERE t.folder_id = f.id)
         FROM watched_folders f ORDER BY lower(f.path)",
    )?;
    let v = st
        .query_map([], |r| {
            let path: String = r.get(1)?;
            Ok(WatchedFolder {
                id: r.get(0)?,
                reachable: Path::new(&path).is_dir(),
                path,
                recursive: r.get::<_, i64>(2)? != 0,
                last_scan: r.get(3)?,
                track_count: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

/// Adds a folder. Rejects folders that overlap one already watched, since a
/// file must belong to exactly one folder.
pub fn add_folder(conn: &Connection, path: &str, recursive: bool) -> Result<i64, String> {
    let p = Path::new(path);
    if !p.is_dir() {
        return Err(format!("“{path}” is not a folder."));
    }
    for f in folders(conn).map_err(|e| e.to_string())? {
        let existing = Path::new(&f.path);
        if existing == p {
            return Err("That folder is already in your library.".into());
        }
        if f.recursive && p.starts_with(existing) {
            return Err(format!("“{path}” is already inside the watched folder “{}”.", f.path));
        }
        if recursive && existing.starts_with(p) {
            return Err(format!("“{path}” contains the watched folder “{}”. Remove that folder first.", f.path));
        }
    }
    conn.execute("INSERT INTO watched_folders(path, recursive) VALUES (?, ?)", params![path, recursive as i64])
        .map_err(|e| e.to_string())?;
    let id = conn.last_insert_rowid();
    // Adopt previously imported loose files that live inside the new folder.
    let like = format!("{}/%", path.trim_end_matches('/'));
    let _ = conn.execute("UPDATE tracks SET folder_id=? WHERE folder_id=0 AND path LIKE ?", params![id, like]);
    Ok(id)
}

pub fn set_recursive(conn: &Connection, id: i64, recursive: bool) -> rusqlite::Result<()> {
    conn.execute("UPDATE watched_folders SET recursive=? WHERE id=?", params![recursive as i64, id])?;
    Ok(())
}

/// Removes a folder and the tracks that came from it.
pub fn remove_folder(conn: &mut Connection, id: i64) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    let n = tx.execute("DELETE FROM tracks WHERE folder_id=?", [id])?;
    tx.execute("DELETE FROM watched_folders WHERE id=?", [id])?;
    crate::playlists::prune_orphans(&tx)?;
    tx.commit()?;
    Ok(n)
}

pub fn get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key=?", [key], |r| r.get(0)).optional()
}

pub fn set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn all(conn: &Connection) -> rusqlite::Result<serde_json::Map<String, serde_json::Value>> {
    let mut st = conn.prepare("SELECT key, value FROM settings")?;
    let mut map = serde_json::Map::new();
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (k, v) = row?;
        map.insert(k, serde_json::from_str(&v).unwrap_or(serde_json::Value::String(v)));
    }
    Ok(map)
}
