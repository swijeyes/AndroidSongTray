// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Static playlists, playlist folders and Party Mix.
//!
//! Playlist rows are ordered by `position`; positions only need to sort, so
//! edits rewrite the whole playlist inside one transaction.

pub mod import;
pub mod m3u;
pub mod smart;

use rand::seq::SliceRandom;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistNode {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub parent_id: Option<i64>,
    pub position: i64,
    pub expanded: bool,
    /// folder | smart | regular for playlists mirrored from Music.app.
    pub music: Option<String>,
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<PlaylistNode>> {
    let mut st = conn.prepare(
        "SELECT id, name, kind, parent_id, COALESCE(position,0), COALESCE(expanded,1), music_kind FROM playlists
         WHERE kind <> 'party' ORDER BY COALESCE(parent_id,0), position, id",
    )?;
    let v = st
        .query_map([], |r| {
            Ok(PlaylistNode {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                parent_id: r.get(3)?,
                position: r.get(4)?,
                expanded: r.get::<_, i64>(5)? != 0,
                music: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

pub fn next_position(conn: &Connection, parent: Option<i64>) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COALESCE(max(position),0)+1 FROM playlists WHERE COALESCE(parent_id,0)=COALESCE(?,0)",
        [parent],
        |r| r.get(0),
    )
}

pub fn create(
    conn: &mut Connection,
    name: &str,
    kind: &str,
    parent: Option<i64>,
    track_ids: &[i64],
    rules: Option<&str>,
) -> rusqlite::Result<i64> {
    let tx = conn.transaction()?;
    let pos = next_position(&tx, parent)?;
    tx.execute(
        "INSERT INTO playlists(name, kind, parent_id, position, smart_rules) VALUES (?,?,?,?,?)",
        params![name, kind, parent, pos, rules],
    )?;
    let id = tx.last_insert_rowid();
    write_tracks(&tx, id, track_ids)?;
    tx.commit()?;
    Ok(id)
}

pub fn rename(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE playlists SET name=? WHERE id=?", params![name, id])?;
    Ok(())
}

pub fn delete(conn: &mut Connection, id: i64) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let mut stack = vec![id];
    while let Some(p) = stack.pop() {
        {
            let mut st = tx.prepare("SELECT id FROM playlists WHERE parent_id=?")?;
            for c in st.query_map([p], |r| r.get::<_, i64>(0))? {
                stack.push(c?);
            }
        }
        tx.execute("DELETE FROM playlist_tracks WHERE playlist_id=?", [p])?;
        tx.execute("DELETE FROM playlists WHERE id=?", [p])?;
    }
    tx.commit()
}

fn is_descendant(conn: &Connection, node: i64, maybe_ancestor: i64) -> rusqlite::Result<bool> {
    let mut cur = Some(node);
    let mut guard = 0;
    while let Some(c) = cur {
        if c == maybe_ancestor {
            return Ok(true);
        }
        cur = conn
            .query_row("SELECT parent_id FROM playlists WHERE id=?", [c], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten();
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    Ok(false)
}

/// Moves a playlist into `parent` (None = top level), before `before` if given.
pub fn move_node(conn: &mut Connection, id: i64, parent: Option<i64>, before: Option<i64>) -> Result<(), String> {
    let e = |x: rusqlite::Error| x.to_string();
    if let Some(p) = parent {
        if is_descendant(conn, p, id).map_err(e)? {
            return Err("A folder can't be moved inside itself.".into());
        }
    }
    let tx = conn.transaction().map_err(e)?;
    let mut siblings: Vec<i64> = {
        let mut st = tx
            .prepare("SELECT id FROM playlists WHERE COALESCE(parent_id,0)=COALESCE(?,0) AND id<>? AND kind<>'party' ORDER BY position, id")
            .map_err(e)?;
        let v = st
            .query_map(params![parent, id], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<Vec<i64>>>()
            .map_err(e)?;
        v
    };
    let at = before.and_then(|b| siblings.iter().position(|&s| s == b)).unwrap_or(siblings.len());
    siblings.insert(at, id);
    for (i, s) in siblings.iter().enumerate() {
        tx.execute("UPDATE playlists SET parent_id=?, position=? WHERE id=?", params![parent, i as i64 + 1, s])
            .map_err(e)?;
    }
    tx.commit().map_err(e)
}

pub fn set_expanded(conn: &Connection, id: i64, expanded: bool) -> rusqlite::Result<()> {
    conn.execute("UPDATE playlists SET expanded=? WHERE id=?", params![expanded as i64, id])?;
    Ok(())
}

pub fn track_ids(conn: &Connection, id: i64) -> rusqlite::Result<Vec<i64>> {
    let mut st = conn.prepare_cached("SELECT track_id FROM playlist_tracks WHERE playlist_id=? ORDER BY position")?;
    let v = st.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(v)
}

pub fn write_tracks(conn: &Connection, id: i64, ids: &[i64]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM playlist_tracks WHERE playlist_id=?", [id])?;
    let mut st = conn.prepare_cached("INSERT INTO playlist_tracks(playlist_id, track_id, position) VALUES (?,?,?)")?;
    for (i, t) in ids.iter().enumerate() {
        st.execute(params![id, t, i as i64])?;
    }
    Ok(())
}

pub fn set_tracks(conn: &mut Connection, id: i64, ids: &[i64]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    write_tracks(&tx, id, ids)?;
    tx.commit()
}

pub fn add_tracks(conn: &mut Connection, id: i64, ids: &[i64], at: Option<usize>) -> rusqlite::Result<()> {
    let mut cur = track_ids(conn, id)?;
    let at = at.unwrap_or(cur.len()).min(cur.len());
    cur.splice(at..at, ids.iter().copied());
    set_tracks(conn, id, &cur)
}

pub fn remove_indices(conn: &mut Connection, id: i64, indices: &[usize]) -> rusqlite::Result<()> {
    let cur = track_ids(conn, id)?;
    let drop: std::collections::HashSet<usize> = indices.iter().copied().collect();
    let kept: Vec<i64> = cur.into_iter().enumerate().filter(|(i, _)| !drop.contains(i)).map(|(_, t)| t).collect();
    set_tracks(conn, id, &kept)
}

/// Moves the rows at `indices` so they land before row `to` (in old numbering).
pub fn move_indices(conn: &mut Connection, id: i64, indices: &[usize], to: usize) -> rusqlite::Result<()> {
    let cur = track_ids(conn, id)?;
    let set: std::collections::HashSet<usize> = indices.iter().copied().collect();
    let moving: Vec<i64> = cur.iter().enumerate().filter(|(i, _)| set.contains(i)).map(|(_, &t)| t).collect();
    let before = (0..to.min(cur.len())).filter(|i| !set.contains(i)).count();
    let mut rest: Vec<i64> = cur.iter().enumerate().filter(|(i, _)| !set.contains(i)).map(|(_, &t)| t).collect();
    rest.splice(before..before, moving);
    set_tracks(conn, id, &rest)
}

/// Removes playlist rows whose track no longer exists.
pub fn prune_orphans(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM playlist_tracks WHERE track_id NOT IN (SELECT id FROM tracks)", [])?;
    Ok(())
}

// ---------------------------------------------------------------- Party Mix

pub const PARTY_RECENT: usize = 5;

pub fn party_id(conn: &Connection) -> rusqlite::Result<i64> {
    if let Some(id) = conn.query_row("SELECT id FROM playlists WHERE kind='party'", [], |r| r.get(0)).optional()? {
        return Ok(id);
    }
    conn.execute("INSERT INTO playlists(name, kind, position) VALUES ('Party Mix','party',0)", [])?;
    Ok(conn.last_insert_rowid())
}

fn random_from_source(conn: &Connection, source: &str, n: usize, exclude: &[i64]) -> rusqlite::Result<Vec<i64>> {
    let excl: std::collections::HashSet<i64> = exclude.iter().copied().collect();
    let mut pool: Vec<i64> = if source.starts_with("pl:") {
        crate::db::queries::view_ids(
            conn,
            &crate::db::queries::ViewParams { source: source.into(), ..Default::default() },
        )?
    } else {
        let mut st = conn.prepare(
            "SELECT id FROM tracks WHERE missing=0 AND playable=1 AND COALESCE(enabled,1)=1 AND podcast_id IS NULL ORDER BY random() LIMIT ?",
        )?;
        let v =
            st.query_map([(n + exclude.len() + 16) as i64], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
        v
    };
    pool.shuffle(&mut rand::rng());
    let mut out: Vec<i64> = pool.iter().copied().filter(|id| !excl.contains(id)).take(n).collect();
    // A small source may not have enough fresh tracks; allow repeats then.
    while out.len() < n && !pool.is_empty() {
        out.push(pool[out.len() % pool.len()]);
    }
    Ok(out)
}

/// Trims history before `current` to PARTY_RECENT rows and refills so that
/// `upcoming` rows follow it. Returns (rows removed from the front, new list).
pub fn party_refresh(
    conn: &mut Connection,
    source: &str,
    upcoming: usize,
    current: Option<usize>,
) -> rusqlite::Result<(usize, Vec<i64>)> {
    let pid = party_id(conn)?;
    let mut ids = track_ids(conn, pid)?;
    let mut removed = 0;
    if let Some(cur) = current {
        if cur > PARTY_RECENT {
            removed = cur - PARTY_RECENT;
            ids.drain(0..removed);
        }
    }
    let cur_after = current.map(|c| c - removed);
    let have_after = match cur_after {
        Some(c) => ids.len().saturating_sub(c + 1),
        None => ids.len(),
    };
    if have_after < upcoming {
        let more = random_from_source(conn, source, upcoming - have_after, &ids)?;
        ids.extend(more);
    }
    set_tracks(conn, pid, &ids)?;
    Ok((removed, ids))
}

/// Clears Party Mix and fills it fresh.
pub fn party_shuffle(conn: &mut Connection, source: &str, upcoming: usize) -> rusqlite::Result<Vec<i64>> {
    let pid = party_id(conn)?;
    set_tracks(conn, pid, &[])?;
    Ok(party_refresh(conn, source, upcoming, None)?.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn db() -> (Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("xt-pl-{}-{}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        db.with(|c| {
            for i in 0..40 {
                c.execute(
                    "INSERT INTO tracks(path, folder_id, mtime, size, title, date_added) VALUES (?,1,0,1,?,0)",
                    params![format!("/m/{i}"), format!("t{i}")],
                )?;
            }
            Ok(())
        })
        .unwrap();
        (db, dir)
    }

    #[test]
    fn edit_static_playlist() {
        let (db, dir) = db();
        db.with(|c| {
            let id = create(c, "untitled playlist", "static", None, &[1, 2, 3, 4], None)?;
            add_tracks(c, id, &[9], Some(1))?;
            assert_eq!(track_ids(c, id)?, vec![1, 9, 2, 3, 4]);
            move_indices(c, id, &[0, 1], 4)?;
            assert_eq!(track_ids(c, id)?, vec![2, 3, 1, 9, 4]);
            remove_indices(c, id, &[0, 4])?;
            assert_eq!(track_ids(c, id)?, vec![3, 1, 9]);
            Ok(())
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_cannot_nest_in_themselves() {
        let (db, dir) = db();
        db.with(|c| {
            let f = create(c, "f", "folder", None, &[], None)?;
            let g = create(c, "g", "folder", Some(f), &[], None)?;
            assert!(move_node(c, f, Some(g), None).is_err());
            delete(c, f)?;
            assert_eq!(list(c)?.len(), 0);
            Ok(())
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn party_mix_refills() {
        let (db, dir) = db();
        db.with(|c| {
            let ids = party_shuffle(c, "music", 10)?;
            assert_eq!(ids.len(), 10);
            let (removed, ids) = party_refresh(c, "music", 10, Some(8))?;
            assert_eq!(removed, 3);
            assert_eq!(ids.len(), 5 + 1 + 10);
            Ok(())
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
