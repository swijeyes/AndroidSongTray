// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Library queries: view id lists, row pages, browser facets and albums.
//!
//! A "view" is a source (library, built-in list or playlist) narrowed by the
//! column browser and the search box, then sorted. The frontend fetches the
//! full ordered id list once (as packed binary) and pulls rows for whatever
//! is visible on screen.

use crate::playlists::smart;
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Expression used to group tracks by artist in the browser, grid and albums.
pub const GROUP_ARTIST: &str = "(CASE WHEN t.compilation=1 THEN 'Compilations' ELSE COALESCE(NULLIF(t.album_artist,''), NULLIF(t.artist,''), 'Unknown Artist') END)";
pub const ALBUM_EXPR: &str = "COALESCE(NULLIF(t.album,''), 'Unknown Album')";
pub const GENRE_EXPR: &str = "COALESCE(NULLIF(t.genre,''), 'Unknown Genre')";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewParams {
    pub source: String,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackRow {
    pub id: i64,
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub composer: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub track_total: Option<i64>,
    pub disc_no: Option<i64>,
    pub disc_total: Option<i64>,
    pub bpm: Option<i64>,
    pub comment: Option<String>,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub codec: Option<String>,
    pub art_hash: Option<String>,
    pub compilation: bool,
    pub rating: i64,
    pub play_count: i64,
    pub last_played: Option<i64>,
    pub date_added: i64,
    pub missing: bool,
    pub playable: bool,
    pub enabled: bool,
    pub size: i64,
    /// Synced from Music.app.
    pub music: bool,
}

pub const ROW_COLS: &str = "t.id, t.path, t.title, t.artist, t.album_artist, t.album, t.composer, t.genre, t.year, \
 t.track_no, t.track_total, t.disc_no, t.disc_total, t.bpm, t.comment, t.duration_ms, t.bitrate, t.sample_rate, \
 t.channels, t.codec, t.art_hash, t.compilation, t.rating, t.play_count, t.last_played, t.date_added, t.missing, \
 t.playable, t.size, t.music_pid IS NOT NULL, COALESCE(t.enabled, 1)";

pub fn row_from(r: &rusqlite::Row) -> rusqlite::Result<TrackRow> {
    Ok(TrackRow {
        id: r.get(0)?,
        path: r.get(1)?,
        title: r.get(2)?,
        artist: r.get(3)?,
        album_artist: r.get(4)?,
        album: r.get(5)?,
        composer: r.get(6)?,
        genre: r.get(7)?,
        year: r.get(8)?,
        track_no: r.get(9)?,
        track_total: r.get(10)?,
        disc_no: r.get(11)?,
        disc_total: r.get(12)?,
        bpm: r.get(13)?,
        comment: r.get(14)?,
        duration_ms: r.get(15)?,
        bitrate: r.get(16)?,
        sample_rate: r.get(17)?,
        channels: r.get(18)?,
        codec: r.get(19)?,
        art_hash: r.get(20)?,
        compilation: r.get::<_, Option<i64>>(21)?.unwrap_or(0) != 0,
        rating: r.get::<_, Option<i64>>(22)?.unwrap_or(0),
        play_count: r.get::<_, Option<i64>>(23)?.unwrap_or(0),
        last_played: r.get(24)?,
        date_added: r.get(25)?,
        missing: r.get::<_, Option<i64>>(26)?.unwrap_or(0) != 0,
        playable: r.get::<_, Option<i64>>(27)?.unwrap_or(1) != 0,
        size: r.get(28)?,
        music: r.get(29)?,
        enabled: r.get::<_, Option<i64>>(30)?.unwrap_or(1) != 0,
    })
}

/// The FROM clause, base WHERE fragments and natural ordering of a source.
struct Base {
    from: String,
    wheres: Vec<String>,
    params: Vec<Value>,
    natural: String,
}

const TWO_WEEKS: i64 = 14 * 24 * 3600;

fn ids_base(ids: Vec<i64>) -> Base {
    let json = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into());
    Base {
        from: "json_each(?) AS je JOIN tracks t ON t.id = je.value".into(),
        wheres: vec![],
        params: vec![Value::Text(json)],
        natural: "je.key".into(),
    }
}

fn resolve_base(conn: &Connection, source: &str) -> rusqlite::Result<Base> {
    let plain = |w: Vec<String>, natural: &str| Base {
        from: "tracks t".into(),
        wheres: w,
        params: vec![],
        natural: natural.into(),
    };
    let now = crate::db::now_secs();
    Ok(match source {
        // Episodes of one podcast (pod:<id>) or every podcast (podcasts),
        // newest first. Podcast tracks never appear in the music sources below.
        "podcasts" => plain(vec!["t.podcast_id IS NOT NULL".into()], "t.date_added DESC, t.sort_title"),
        s if s.starts_with("pod:") => {
            let id: i64 = s[4..].parse().unwrap_or(-1);
            Base {
                from: "tracks t".into(),
                wheres: vec!["t.podcast_id = ?".into()],
                params: vec![Value::Integer(id)],
                natural: "t.date_added DESC, t.sort_title".into(),
            }
        }
        "recent_added" => plain(
            vec!["t.podcast_id IS NULL".into(), format!("t.date_added >= {}", now - TWO_WEEKS)],
            "t.date_added DESC, t.sort_artist, t.sort_album, t.disc_no, t.track_no",
        ),
        "recent_played" => plain(
            vec!["t.podcast_id IS NULL".into(), format!("t.last_played >= {}", now - TWO_WEEKS)],
            "t.last_played DESC",
        ),
        "top25" => {
            let mut st = conn.prepare_cached(
                "SELECT id FROM tracks WHERE play_count > 0 AND podcast_id IS NULL ORDER BY play_count DESC, last_played DESC LIMIT 25",
            )?;
            let ids = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
            ids_base(ids)
        }
        s if s.starts_with("pl:") => {
            let id: i64 = s[3..].parse().unwrap_or(-1);
            let kind: Option<(String, Option<String>, i64)> = conn
                .query_row("SELECT kind, smart_rules, live_update FROM playlists WHERE id=?", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<i64>>(2)?.unwrap_or(1)))
                })
                .optional()?;
            match kind {
                Some((k, Some(rules), live)) if k == "smart" && live != 0 => {
                    let ids = smart::evaluate(conn, &rules).unwrap_or_default();
                    ids_base(ids)
                }
                Some((k, _, _)) if k == "folder" => {
                    // A folder shows the union of everything inside it.
                    let ids = folder_track_ids(conn, id)?;
                    ids_base(ids)
                }
                _ => Base {
                    from: "playlist_tracks pt JOIN tracks t ON t.id = pt.track_id".into(),
                    wheres: vec!["pt.playlist_id = ?".into()],
                    params: vec![Value::Integer(id)],
                    natural: "pt.position".into(),
                },
            }
        }
        // The main library and anything else: music only, never podcasts.
        _ => plain(vec!["t.podcast_id IS NULL".into()], "t.sort_artist, t.sort_album, t.disc_no, t.track_no, t.sort_title"),
    })
}

fn folder_track_ids(conn: &Connection, folder: i64) -> rusqlite::Result<Vec<i64>> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![folder];
    while let Some(f) = stack.pop() {
        let children: Vec<(i64, String)> = {
            let mut st = conn.prepare_cached("SELECT id, kind FROM playlists WHERE parent_id=? ORDER BY position")?;
            let v = st.query_map([f], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        for (cid, kind) in children {
            if kind == "folder" {
                stack.push(cid);
                continue;
            }
            let base = resolve_base(conn, &format!("pl:{cid}"))?;
            let sql =
                format!("SELECT t.id FROM {} {} ORDER BY {}", base.from, where_clause(&base.wheres), base.natural);
            let mut st = conn.prepare(&sql)?;
            for id in st.query_map(params_from_iter(base.params.iter()), |r| r.get::<_, i64>(0))? {
                let id = id?;
                if seen.insert(id) {
                    out.push(id);
                }
            }
        }
    }
    Ok(out)
}

fn where_clause(w: &[String]) -> String {
    if w.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", w.join(" AND "))
    }
}

/// Turns free text into an FTS5 prefix query: every word must match.
pub fn fts_query(q: &str) -> Option<String> {
    // Bounded so a pasted novel can't make every keystroke expensive.
    let q: String = q.chars().take(512).collect();
    let terms: Vec<String> = q
        .split_whitespace()
        .take(32)
        .map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"*", w.replace('"', "")))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

fn sort_clause(sort: Option<&str>, desc: bool, natural: &str) -> String {
    let d = if desc { " DESC" } else { "" };
    let album_tail = "t.sort_album, t.disc_no, t.track_no";
    match sort.unwrap_or("") {
        "name" => format!("t.sort_title{d}, t.sort_artist"),
        "time" => format!("t.duration_ms{d}"),
        "artist" => format!("t.sort_artist{d}, {album_tail}"),
        "albumArtist" => format!("lower({GROUP_ARTIST}){d}, {album_tail}"),
        "album" => format!("t.sort_album{d}, t.disc_no, t.track_no"),
        "genre" => format!("lower(t.genre){d}, t.sort_artist, {album_tail}"),
        "composer" => format!("lower(t.composer){d}, t.sort_title"),
        "rating" => format!("t.rating{d}, t.sort_artist, {album_tail}"),
        "playCount" => format!("t.play_count{d}, t.sort_artist, {album_tail}"),
        "lastPlayed" => format!("t.last_played{d}"),
        "year" => format!("t.year{d}, t.sort_artist, {album_tail}"),
        "trackNo" => format!("t.track_no{d}, t.sort_album"),
        "discNo" => format!("t.disc_no{d}, t.track_no"),
        "dateAdded" => format!("t.date_added{d}, t.sort_artist, {album_tail}"),
        "bitrate" => format!("t.bitrate{d}"),
        "sampleRate" => format!("t.sample_rate{d}"),
        "kind" => format!("t.codec{d}, t.sort_artist"),
        "size" => format!("t.size{d}"),
        "bpm" => format!("t.bpm{d}"),
        "comment" => format!("t.comment{d}"),
        // Album List view: must match the grouping order of `albums(.., "album")`.
        "albumGroup" => format!("lower({ALBUM_EXPR}), lower({GROUP_ARTIST}), t.disc_no, t.track_no, t.sort_title"),
        _ => {
            if desc {
                // Reverse the natural order by flipping its first key.
                let mut parts: Vec<String> = natural.split(',').map(|s| s.trim().to_string()).collect();
                if let Some(first) = parts.first_mut() {
                    *first =
                        if let Some(x) = first.strip_suffix(" DESC") { x.to_string() } else { format!("{first} DESC") };
                }
                parts.join(", ")
            } else {
                natural.to_string()
            }
        }
    }
}

/// Builds the filtered FROM + WHERE for a view. `skip` omits browser levels so
/// facets can be computed for each pane.
fn filtered(conn: &Connection, p: &ViewParams, levels: u8) -> rusqlite::Result<Base> {
    let mut b = resolve_base(conn, &p.source)?;
    if let Some(q) = p.search.as_deref().and_then(fts_query) {
        b.wheres.push("t.id IN (SELECT rowid FROM tracks_fts WHERE tracks_fts MATCH ?)".into());
        b.params.push(Value::Text(q));
    }
    if levels >= 1 {
        if let Some(g) = &p.genre {
            b.wheres.push(format!("{GENRE_EXPR} = ?"));
            b.params.push(Value::Text(g.clone()));
        }
    }
    if levels >= 2 {
        if let Some(a) = &p.artist {
            b.wheres.push(format!("{GROUP_ARTIST} = ?"));
            b.params.push(Value::Text(a.clone()));
        }
    }
    if levels >= 3 {
        if let Some(a) = &p.album {
            b.wheres.push(format!("{ALBUM_EXPR} = ?"));
            b.params.push(Value::Text(a.clone()));
        }
    }
    Ok(b)
}

pub struct ViewResult {
    pub ids: Vec<i64>,
    pub total_ms: f64,
    pub total_bytes: f64,
}

pub fn query_view(conn: &Connection, p: &ViewParams) -> rusqlite::Result<ViewResult> {
    let b = filtered(conn, p, 3)?;
    let sql = format!(
        "SELECT t.id, t.duration_ms, t.size FROM {} {} ORDER BY {}",
        b.from,
        where_clause(&b.wheres),
        sort_clause(p.sort.as_deref(), p.desc, &b.natural)
    );
    let mut st = conn.prepare(&sql)?;
    let mut rows = st.query(params_from_iter(b.params.iter()))?;
    let mut res = ViewResult { ids: Vec::new(), total_ms: 0.0, total_bytes: 0.0 };
    while let Some(r) = rows.next()? {
        res.ids.push(r.get(0)?);
        res.total_ms += r.get::<_, Option<i64>>(1)?.unwrap_or(0) as f64;
        res.total_bytes += r.get::<_, Option<i64>>(2)?.unwrap_or(0) as f64;
    }
    Ok(res)
}

/// Ordered ids for a view, used to build play queues.
pub fn view_ids(conn: &Connection, p: &ViewParams) -> rusqlite::Result<Vec<i64>> {
    Ok(query_view(conn, p)?.ids)
}

/// Row index a type-ahead `prefix` should jump to: the number of rows whose
/// primary sort key sorts before it. Only meaningful for text sorts.
pub fn type_ahead_index(conn: &Connection, p: &ViewParams, prefix: &str) -> rusqlite::Result<usize> {
    let key = match p.sort.as_deref().unwrap_or("") {
        "artist" => "t.sort_artist".to_string(),
        "album" => "t.sort_album".to_string(),
        "genre" => "lower(t.genre)".to_string(),
        "composer" => "lower(t.composer)".to_string(),
        "albumArtist" => format!("lower({GROUP_ARTIST})"),
        _ => "t.sort_title".to_string(),
    };
    let mut b = filtered(conn, p, 3)?;
    let cmp = if p.desc { ">" } else { "<" };
    b.wheres.push(format!("COALESCE({key},'') {cmp} ?"));
    b.params.push(Value::Text(crate::db::sort_key(prefix)));
    let sql = format!("SELECT count(*) FROM {} {}", b.from, where_clause(&b.wheres));
    let n: i64 = conn.query_row(&sql, params_from_iter(b.params.iter()), |r| r.get(0))?;
    Ok(n as usize)
}

pub fn get_rows(conn: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<TrackRow>> {
    let json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
    let sql = format!("SELECT {ROW_COLS} FROM tracks t WHERE t.id IN (SELECT value FROM json_each(?))");
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map([json], row_from)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn get_row(conn: &Connection, id: i64) -> rusqlite::Result<Option<TrackRow>> {
    let sql = format!("SELECT {ROW_COLS} FROM tracks t WHERE t.id = ?");
    conn.query_row(&sql, [id], row_from).optional()
}

#[derive(Serialize)]
pub struct Facets {
    pub genres: Vec<String>,
    pub artists: Vec<String>,
    pub albums: Vec<String>,
}

fn distinct(conn: &Connection, b: &Base, expr: &str) -> rusqlite::Result<Vec<String>> {
    let sql = format!("SELECT DISTINCT {expr} AS v FROM {} {} ORDER BY lower(v)", b.from, where_clause(&b.wheres));
    let mut st = conn.prepare(&sql)?;
    let v =
        st.query_map(params_from_iter(b.params.iter()), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(v)
}

pub fn facets(conn: &Connection, p: &ViewParams) -> rusqlite::Result<Facets> {
    Ok(Facets {
        genres: distinct(conn, &filtered(conn, p, 0)?, GENRE_EXPR)?,
        artists: distinct(conn, &filtered(conn, p, 1)?, GROUP_ARTIST)?,
        albums: distinct(conn, &filtered(conn, p, 2)?, ALBUM_EXPR)?,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRow {
    pub album: String,
    pub artist: String,
    pub display_artist: String,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub art_hash: Option<String>,
    pub count: i64,
    pub duration_ms: i64,
}

/// Albums in a view, used by the Grid and Album Art Carousel.
pub fn albums(conn: &Connection, p: &ViewParams, sort: &str) -> rusqlite::Result<Vec<AlbumRow>> {
    let b = filtered(conn, p, 3)?;
    let order = match sort {
        "artist" => "lower(ga), lower(al)",
        "genre" => "lower(g), lower(ga), lower(al)",
        "year" => "y DESC, lower(ga), lower(al)",
        "composer" => "lower(c), lower(al)",
        _ => "lower(al), lower(ga)",
    };
    let sql = format!(
        "SELECT max({ALBUM_EXPR}) AS al, max({GROUP_ARTIST}) AS ga, \
         CASE WHEN max(t.compilation)=1 THEN 'Various Artists' ELSE max(COALESCE(NULLIF(t.album_artist,''), t.artist, 'Unknown Artist')) END, \
         max(t.genre) AS g, max(t.year) AS y, max(t.art_hash), count(*), sum(COALESCE(t.duration_ms,0)), max(t.composer) AS c \
         FROM {} {} GROUP BY lower({ALBUM_EXPR}), lower({GROUP_ARTIST}) ORDER BY {order}",
        b.from,
        where_clause(&b.wheres)
    );
    let mut st = conn.prepare(&sql)?;
    let v = st
        .query_map(params_from_iter(b.params.iter()), |r| {
            Ok(AlbumRow {
                album: r.get(0)?,
                artist: r.get(1)?,
                display_artist: r.get(2)?,
                genre: r.get(3)?,
                year: r.get(4)?,
                art_hash: r.get(5)?,
                count: r.get(6)?,
                duration_ms: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryStats {
    pub tracks: i64,
    pub missing: i64,
}

pub fn stats(conn: &Connection) -> rusqlite::Result<LibraryStats> {
    conn.query_row("SELECT count(*), COALESCE(sum(missing),0) FROM tracks WHERE podcast_id IS NULL", [], |r| {
        Ok(LibraryStats { tracks: r.get(0)?, missing: r.get(1)? })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_query_builds_prefix_terms() {
        assert_eq!(fts_query("  beat  abb ").unwrap(), "\"beat\"* \"abb\"*");
        assert!(fts_query("  - ").is_none());
    }

    #[test]
    fn natural_desc_flips_first_key() {
        assert_eq!(sort_clause(None, true, "pt.position"), "pt.position DESC");
        assert_eq!(sort_clause(None, true, "t.date_added DESC, t.x"), "t.date_added, t.x");
    }
}
