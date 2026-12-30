// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Browse helpers for small screens and car head units: artist and album
//! name lists, range buckets that keep every list short, "recent" shelves,
//! pinned items and forgiving name matching for voice requests.

use super::queries::{ALBUM_EXPR, GROUP_ARTIST};
use crate::db::sort_key;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// One artist or album in a browse list. `key` is its sort key.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseName {
    pub name: String,
    /// The album's artist group (albums only).
    pub artist: Option<String>,
    pub key: String,
    pub count: i64,
    pub art_hash: Option<String>,
    pub year: Option<i64>,
}

/// Every artist group, sorted by sort key.
pub fn artists(conn: &Connection) -> rusqlite::Result<Vec<BrowseName>> {
    let sql = format!(
        "SELECT max({GROUP_ARTIST}) AS ga, count(*), max(t.art_hash) FROM tracks t
         WHERE t.missing=0 GROUP BY lower({GROUP_ARTIST})"
    );
    let mut st = conn.prepare(&sql)?;
    let mut v = st
        .query_map([], |r| {
            let name: String = r.get(0)?;
            Ok(BrowseName { key: sort_key(&name), name, artist: None, count: r.get(1)?, art_hash: r.get(2)?, year: None })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    v.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(v)
}

fn album_rows(conn: &Connection, filter: &str, order: &str, limit: Option<usize>, p: &[&dyn rusqlite::ToSql]) -> rusqlite::Result<Vec<BrowseName>> {
    let sql = format!(
        "SELECT max({ALBUM_EXPR}) AS al, max({GROUP_ARTIST}) AS ga, count(*), max(t.art_hash), max(t.year) FROM tracks t
         WHERE t.missing=0 {filter} GROUP BY lower({ALBUM_EXPR}), lower({GROUP_ARTIST}) {order} {}",
        limit.map(|n| format!("LIMIT {n}")).unwrap_or_default()
    );
    let mut st = conn.prepare(&sql)?;
    let v = st
        .query_map(p, |r| {
            let name: String = r.get(0)?;
            Ok(BrowseName {
                key: sort_key(&name),
                name,
                artist: r.get(1)?,
                count: r.get(2)?,
                art_hash: r.get(3)?,
                year: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

/// Every album, sorted by sort key then artist.
pub fn albums(conn: &Connection) -> rusqlite::Result<Vec<BrowseName>> {
    let mut v = album_rows(conn, "", "", None, &[])?;
    v.sort_by(|a, b| a.key.cmp(&b.key).then_with(|| a.artist.cmp(&b.artist)));
    Ok(v)
}

/// An artist group's albums, oldest first.
pub fn albums_by_artist(conn: &Connection, artist: &str) -> rusqlite::Result<Vec<BrowseName>> {
    album_rows(
        conn,
        &format!("AND {GROUP_ARTIST} = ?1"),
        "ORDER BY COALESCE(max(t.year), 9999), lower(al)",
        None,
        &[&artist],
    )
}

/// Albums with the most recently played tracks.
pub fn recent_albums(conn: &Connection, n: usize) -> rusqlite::Result<Vec<BrowseName>> {
    album_rows(conn, "AND t.last_played IS NOT NULL", "ORDER BY max(t.last_played) DESC", Some(n), &[])
}

/// Track ids of one album, in disc and track order.
pub fn album_track_ids(conn: &Connection, artist: &str, album: &str) -> rusqlite::Result<Vec<i64>> {
    let sql = format!(
        "SELECT t.id FROM tracks t WHERE t.missing=0 AND {GROUP_ARTIST} = ?1 AND {ALBUM_EXPR} = ?2
         ORDER BY COALESCE(t.disc_no,1), COALESCE(t.track_no,0), t.sort_title"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let v = st.query_map(params![artist, album], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(v)
}

/// Track ids of an artist group, by album year then track order.
pub fn artist_track_ids(conn: &Connection, artist: &str) -> rusqlite::Result<Vec<i64>> {
    let sql = format!(
        "SELECT t.id FROM tracks t WHERE t.missing=0 AND {GROUP_ARTIST} = ?1
         ORDER BY COALESCE(t.year, 9999), t.sort_album, COALESCE(t.disc_no,1), COALESCE(t.track_no,0)"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let v = st.query_map([artist], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(v)
}

/// Most recently added tracks.
pub fn recently_added(conn: &Connection, n: usize) -> rusqlite::Result<Vec<i64>> {
    let mut st = conn.prepare_cached(
        "SELECT id FROM tracks WHERE missing=0 ORDER BY date_added DESC, sort_artist, sort_album, disc_no, track_no LIMIT ?",
    )?;
    let v = st.query_map([n as i64], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(v)
}

/// Most recently played tracks.
pub fn recently_played(conn: &Connection, n: usize) -> rusqlite::Result<Vec<i64>> {
    let mut st = conn.prepare_cached(
        "SELECT id FROM tracks WHERE missing=0 AND last_played IS NOT NULL ORDER BY last_played DESC LIMIT ?",
    )?;
    let v = st.query_map([n as i64], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(v)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistPlays {
    pub id: i64,
    pub name: String,
    pub plays: i64,
}

/// Static playlists whose tracks have been played the most.
pub fn top_playlists(conn: &Connection, n: usize) -> rusqlite::Result<Vec<PlaylistPlays>> {
    let mut st = conn.prepare_cached(
        "SELECT p.id, p.name, sum(t.play_count) AS plays FROM playlists p
         JOIN playlist_tracks pt ON pt.playlist_id = p.id JOIN tracks t ON t.id = pt.track_id
         WHERE p.kind = 'static' GROUP BY p.id HAVING plays > 0 ORDER BY plays DESC LIMIT ?",
    )?;
    let v = st
        .query_map([n as i64], |r| Ok(PlaylistPlays { id: r.get(0)?, name: r.get(1)?, plays: r.get(2)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

// ------------------------------------------------------------------ buckets

/// A contiguous run of a sorted name list, `lo..hi` (indices).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub lo: usize,
    pub hi: usize,
    pub label: String,
}

fn initial(key: &str) -> char {
    match key.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase(),
        _ => '#',
    }
}

fn short(name: &str, n: usize) -> String {
    let t: String = name.chars().take(n).collect();
    if name.chars().count() > n {
        format!("{}…", t.trim_end())
    } else {
        t
    }
}

/// Splits `keys[lo..hi]` (sorted) into at most `cap` buckets so that a list
/// never needs to scroll past `cap` rows. Returns no buckets when the range
/// already fits (its items are listed directly).
///
/// At the top level (`by_letter`) buckets follow first letters, with
/// neighbouring letters merged until at most `cap` remain ("D–E"). Deeper
/// down, a range is cut into equal parts labelled by their first and last
/// names.
pub fn buckets(keys: &[String], names: &[String], lo: usize, hi: usize, cap: usize, by_letter: bool) -> Vec<Bucket> {
    let cap = cap.max(2);
    let n = hi - lo;
    if n <= cap {
        return Vec::new();
    }
    if by_letter {
        let mut groups: Vec<(char, char, usize, usize)> = Vec::new();
        for i in lo..hi {
            let c = initial(&keys[i]);
            match groups.last_mut() {
                Some(g) if g.1 == c => g.3 = i + 1,
                _ => groups.push((c, c, i, i + 1)),
            }
        }
        while groups.len() > cap {
            // Merge the neighbouring pair with the fewest items.
            let j = (0..groups.len() - 1)
                .min_by_key(|&j| (groups[j].3 - groups[j].2) + (groups[j + 1].3 - groups[j + 1].2))
                .unwrap();
            let next = groups.remove(j + 1);
            groups[j].1 = next.1;
            groups[j].3 = next.3;
        }
        if groups.len() > 1 {
            return groups
                .into_iter()
                .map(|(a, b, s, e)| Bucket { lo: s, hi: e, label: if a == b { a.to_string() } else { format!("{a}–{b}") } })
                .collect();
        }
    }
    let parts = n.div_ceil(cap).min(cap);
    let size = n.div_ceil(parts);
    (0..parts)
        .map(|k| (lo + k * size, (lo + (k + 1) * size).min(hi)))
        .filter(|(s, e)| s < e)
        .map(|(s, e)| Bucket { lo: s, hi: e, label: format!("{} – {}", short(&names[s], 14), short(&names[e - 1], 14)) })
        .collect()
}

/// The index range of keys between `first` and `last` inclusive (a bucket
/// remembered by its boundary keys, which survive library changes better
/// than indices).
pub fn key_range(keys: &[String], first: &str, last: &str) -> (usize, usize) {
    let lo = keys.partition_point(|k| k.as_str() < first);
    let hi = keys.partition_point(|k| k.as_str() <= last);
    (lo, hi.max(lo))
}

// ---------------------------------------------------------------- pinned

const PINNED_KEY: &str = "auto_pinned";

/// Items pinned to the top of the car's Home tab, as browse ids
/// (e.g. `pl:12`, `album:<artist>\u{1f}<album>`).
pub fn pinned(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let v: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key=?", [PINNED_KEY], |r| r.get(0)).optional()?;
    Ok(v.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

pub const PINNED_MAX: usize = 6;

/// Pins or unpins an item; at most [`PINNED_MAX`] are kept, newest first.
pub fn set_pinned(conn: &Connection, id: &str, on: bool) -> rusqlite::Result<Vec<String>> {
    let mut v = pinned(conn)?;
    v.retain(|x| x != id);
    if on {
        v.insert(0, id.to_string());
        v.truncate(PINNED_MAX);
    }
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![PINNED_KEY, serde_json::to_string(&v).unwrap_or_default()],
    )?;
    Ok(v)
}

// ---------------------------------------------------------- name matching

/// Lower case, accents removed, punctuation dropped, "&" read as "and",
/// spaces collapsed and a leading article removed.
pub fn normalize(s: &str) -> String {
    let folded: String = s
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .flat_map(|c| c.to_lowercase())
        .map(|c| if c == '&' { '+' } else { c })
        .collect();
    let mut words: Vec<&str> = Vec::new();
    let spaced: String = folded.chars().map(|c| if c.is_alphanumeric() || c == '+' { c } else { ' ' }).collect();
    for w in spaced.split_whitespace() {
        words.push(if w == "+" { "and" } else { w });
    }
    if words.len() > 1 && matches!(words[0], "the" | "a" | "an") {
        words.remove(0);
    }
    words.join(" ")
}

fn trigrams(s: &str) -> Vec<[char; 3]> {
    let c: Vec<char> = format!("  {s} ").chars().collect();
    let mut v: Vec<[char; 3]> = c.windows(3).map(|w| [w[0], w[1], w[2]]).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Trigram (Jaccard) similarity of two normalized strings, 0–1.
pub fn similarity(a: &str, b: &str) -> f64 {
    let (x, y) = (trigrams(a), trigrams(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut common) = (0, 0, 0);
    while i < x.len() && j < y.len() {
        match x[i].cmp(&y[j]) {
            std::cmp::Ordering::Equal => {
                common += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    common as f64 / (x.len() + y.len() - common) as f64
}

/// How well `candidate` answers `query` (both normalized): 1.0 exact,
/// 0.9 prefix, 0.8 every query word starts a candidate word, otherwise
/// trigram similarity scaled below those.
pub fn match_score(query: &str, candidate: &str) -> f64 {
    if query.is_empty() || candidate.is_empty() {
        return 0.0;
    }
    if query == candidate {
        return 1.0;
    }
    if candidate.starts_with(query) {
        return 0.9;
    }
    let cw: Vec<&str> = candidate.split(' ').collect();
    if query.split(' ').all(|q| cw.iter().any(|w| w.starts_with(q))) {
        return 0.8;
    }
    similarity(query, candidate) * 0.75
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NameKind {
    Album,
    Artist,
    Playlist,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameMatch {
    pub kind: NameKind,
    pub name: String,
    /// The album's artist group, or the playlist id as text.
    pub extra: Option<String>,
    pub score: f64,
}

/// Albums, artists and playlists whose names match `q`, best first. Only
/// matches scoring at least `min_score` are returned (0.35 tolerates small
/// mishearings without matching unrelated names).
pub fn match_names(conn: &Connection, q: &str, min_score: f64, limit: usize) -> rusqlite::Result<Vec<NameMatch>> {
    let nq = normalize(q);
    if nq.is_empty() {
        return Ok(Vec::new());
    }
    let mut out: Vec<NameMatch> = Vec::new();
    let mut push = |kind: NameKind, name: String, extra: Option<String>| {
        let score = match_score(&nq, &normalize(&name));
        if score >= min_score {
            out.push(NameMatch { kind, name, extra, score });
        }
    };
    for a in album_rows(conn, "", "", None, &[])? {
        push(NameKind::Album, a.name, a.artist);
    }
    for a in artists(conn)? {
        push(NameKind::Artist, a.name, None);
    }
    {
        let mut st = conn.prepare("SELECT id, name FROM playlists WHERE kind IN ('static','smart')")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for r in rows {
            let (id, name) = r?;
            push(NameKind::Playlist, name, Some(id.to_string()));
        }
    }
    // Best score first; on ties prefer albums, then artists, then playlists.
    let rank = |k: &NameKind| match k {
        NameKind::Album => 0,
        NameKind::Artist => 1,
        NameKind::Playlist => 2,
    };
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| rank(&a.kind).cmp(&rank(&b.kind))));
    out.truncate(limit);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn names(v: &[&str]) -> (Vec<String>, Vec<String>) {
        let mut n: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        n.sort_by_key(|s| sort_key(s));
        (n.iter().map(|s| sort_key(s)).collect(), n)
    }

    #[test]
    fn short_lists_need_no_buckets() {
        let (k, n) = names(&["Abba", "Blur", "Cream"]);
        assert!(buckets(&k, &n, 0, k.len(), 20, true).is_empty());
    }

    #[test]
    fn letters_merge_to_fit_and_ranges_split() {
        // 26 letters × 15 names, cap 20: letters must merge into ≤ 20 buckets.
        let all: Vec<String> =
            (b'a'..=b'z').flat_map(|c| (0..15).map(move |i| format!("{}{i:02}", c as char))).collect();
        let refs: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
        let (k, n) = names(&refs);
        let top = buckets(&k, &n, 0, k.len(), 20, true);
        assert!(top.len() <= 20 && top.len() > 1);
        assert_eq!(top.first().unwrap().lo, 0);
        assert_eq!(top.last().unwrap().hi, k.len());
        for w in top.windows(2) {
            assert_eq!(w[0].hi, w[1].lo);
        }
        assert!(top.iter().any(|b| b.label.contains('–')));
        // Within a bucket of > cap items, equal parts of ≤ cap each.
        let big = top.iter().find(|b| b.hi - b.lo > 20).unwrap();
        let sub = buckets(&k, &n, big.lo, big.hi, 20, false);
        assert!(sub.iter().all(|b| b.hi - b.lo <= 20));
        assert_eq!(sub.iter().map(|b| b.hi - b.lo).sum::<usize>(), big.hi - big.lo);
    }

    #[test]
    fn every_level_fits_the_cap() {
        // 10,000 names under a cap of 20: walk the whole tree.
        let all: Vec<String> = (0..10_000).map(|i| format!("r{i:05}")).collect();
        let refs: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
        let (k, n) = names(&refs);
        let mut stack = vec![(0, k.len(), true)];
        let mut leaves = 0;
        while let Some((lo, hi, top)) = stack.pop() {
            let b = buckets(&k, &n, lo, hi, 20, top);
            if b.is_empty() {
                assert!(hi - lo <= 20);
                leaves += hi - lo;
            } else {
                assert!(b.len() <= 20);
                stack.extend(b.iter().map(|x| (x.lo, x.hi, false)));
            }
        }
        assert_eq!(leaves, 10_000);
    }

    #[test]
    fn key_range_finds_bucket() {
        let (k, _) = names(&["Abba", "Blur", "Cream", "Doors", "Eagles"]);
        assert_eq!(key_range(&k, "blur", "doors"), (1, 4));
    }

    #[test]
    fn forgiving_names() {
        assert_eq!(normalize("The Beatles"), "beatles");
        assert_eq!(normalize("Björk"), "bjork");
        assert_eq!(normalize("Simon & Garfunkel"), "simon and garfunkel");
        assert_eq!(normalize("AC/DC"), "ac dc");
        assert_eq!(match_score("kind of blue", "kind of blue"), 1.0);
        assert_eq!(match_score("kind of", "kind of blue"), 0.9);
        assert_eq!(match_score("dark moon", "dark side of the moon"), 0.8);
        assert!(match_score("radio head", "radiohead") > 0.35);
        assert!(match_score("metallica", "radiohead") < 0.35);
    }

    #[test]
    fn browse_queries() {
        let dir = std::env::temp_dir().join(format!("xt-browse-{}-{}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        db.with(|c| {
            let rows = [
                ("Miles Davis", "Kind of Blue", 1959, 1, Some(100)),
                ("Miles Davis", "Kind of Blue", 1959, 2, None),
                ("Miles Davis", "Bitches Brew", 1970, 1, Some(300)),
                ("The Beatles", "Abbey Road", 1969, 1, Some(200)),
            ];
            for (i, (ar, al, y, n, played)) in rows.iter().enumerate() {
                c.execute(
                    "INSERT INTO tracks(path, folder_id, mtime, size, title, artist, album, year, track_no, last_played,
                     date_added, sort_artist, sort_album, play_count) VALUES (?,1,0,1,?,?,?,?,?,?,?,?,?,1)",
                    params![format!("/m/{i}"), format!("t{i}"), ar, al, y, n, played, i as i64, sort_key(ar), sort_key(al)],
                )?;
            }
            let a = artists(c)?;
            assert_eq!(a.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["The Beatles", "Miles Davis"]);
            let al = albums_by_artist(c, "Miles Davis")?;
            assert_eq!(al.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Kind of Blue", "Bitches Brew"]);
            assert_eq!(album_track_ids(c, "Miles Davis", "Kind of Blue")?, vec![1, 2]);
            assert_eq!(recent_albums(c, 10)?[0].name, "Bitches Brew");
            assert_eq!(recently_added(c, 1)?, vec![4]);
            let m = match_names(c, "kind of blew", 0.35, 5)?;
            assert_eq!(m[0].name, "Kind of Blue");
            assert_eq!(m[0].kind, NameKind::Album);
            let m = match_names(c, "beatles", 0.35, 5)?;
            assert_eq!((m[0].kind.clone(), m[0].name.as_str()), (NameKind::Artist, "The Beatles"));
            set_pinned(c, "pl:1", true)?;
            set_pinned(c, "pl:2", true)?;
            assert_eq!(set_pinned(c, "pl:1", false)?, vec!["pl:2".to_string()]);
            Ok(())
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
