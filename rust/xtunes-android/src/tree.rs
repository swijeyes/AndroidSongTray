// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! The browse tree shown by Android Auto (and other media browsers).
//!
//! Every list is kept to at most `cap` rows: artist and album lists are cut
//! into letter ranges, and any other long list (a big playlist, an album
//! with many tracks) into numbered sections. Nothing ever needs scrolling
//! past the head unit's in-motion list limit.
//!
//! Node ids are fields joined by U+001F:
//!
//! | id | node |
//! | --- | --- |
//! | `root`, `home`, `artists`, `albums`, `playlists` | fixed folders |
//! | `ab␟lo␟hi`, `lb␟lo␟hi` | artist / album range (first and last sort keys) |
//! | `ar␟artist` | an artist's albums |
//! | `al␟artist␟album` | an album's tracks |
//! | `pl␟id` | a playlist or playlist folder |
//! | `recentalb`, `toppl`, `recentadd` | Home shelves |
//! | `sec␟lo␟hi␟node` | rows `lo..hi` of another node's list |
//! | `t␟id␟context` | a track, played within `context`'s list |
//! | `play␟…` | an action: `shuffle`, `party`, `resume`, or `play␟<node>` |

use crate::{Core, CoreError, R};
use std::collections::HashMap;
use xtunes_core::db::browse::{self, Bucket, NameKind};

const SEP: char = '\u{1f}';
const RECENT: usize = 10;
const HOME_RECENT_ALBUMS: usize = 6;
const HOME_TOP_PLAYLISTS: usize = 6;
const RECENT_ADDED: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ItemKind {
    Folder,
    Artist,
    Album,
    Playlist,
    Track,
    Action,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct BrowseItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub art_hash: Option<String>,
    pub kind: ItemKind,
    pub playable: bool,
    pub browsable: bool,
    pub grid_children: bool,
    pub group: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PlayRequest {
    pub ids: Vec<i64>,
    pub start: u32,
    pub position_ms: i64,
    pub title: String,
    /// What the queue comes from (`music`, `pl:<id>`, a node id…).
    pub source: String,
    pub shuffle: bool,
    /// Start Party Mix (from `source`) instead of a fixed list.
    pub party: bool,
}

/// Joins id fields. The last field may itself be a node id (nesting);
/// names from the library go through [`field`] first.
fn id(parts: &[&str]) -> String {
    parts.join(&SEP.to_string())
}

/// A library name made safe to use as one id field.
fn field(s: &str) -> String {
    s.replace(SEP, " ")
}

fn folder(id: String, title: &str, subtitle: Option<String>) -> BrowseItem {
    BrowseItem {
        id,
        title: title.into(),
        subtitle,
        art_hash: None,
        kind: ItemKind::Folder,
        playable: false,
        browsable: true,
        grid_children: false,
        group: None,
    }
}

fn grid_folder(id: String, title: &str, subtitle: Option<String>) -> BrowseItem {
    BrowseItem { grid_children: true, ..folder(id, title, subtitle) }
}

fn action(id: String, title: &str, subtitle: Option<String>) -> BrowseItem {
    BrowseItem {
        id,
        title: title.into(),
        subtitle,
        art_hash: None,
        kind: ItemKind::Action,
        playable: true,
        browsable: false,
        grid_children: false,
        group: None,
    }
}

fn songs(n: i64) -> String {
    if n == 1 {
        "1 song".into()
    } else {
        format!("{n} songs")
    }
}

/// Splits `lo..hi` into at most `cap` contiguous parts of near-equal size.
fn split(lo: usize, hi: usize, cap: usize) -> Vec<(usize, usize)> {
    let n = hi - lo;
    if n <= cap {
        return vec![(lo, hi)];
    }
    let parts = n.div_ceil(cap).min(cap);
    let size = n.div_ceil(parts);
    (0..parts).map(|k| (lo + k * size, (lo + (k + 1) * size).min(hi))).filter(|(s, e)| s < e).collect()
}

fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        format!("{}…", t.trim_end())
    } else {
        t
    }
}

/// Fits `items` into `cap` rows: as they are, or as section folders.
fn paginate(node: &str, items: Vec<BrowseItem>, offset: usize, cap: usize) -> Vec<BrowseItem> {
    if items.len() <= cap {
        return items;
    }
    split(0, items.len(), cap)
        .into_iter()
        .map(|(s, e)| {
            let label = if items[s].kind == ItemKind::Track {
                format!("Songs {}–{}", offset + s + 1, offset + e)
            } else {
                format!("{} – {}", short(&items[s].title, 14), short(&items[e - 1].title, 14))
            };
            folder(id(&["sec", &(offset + s).to_string(), &(offset + e).to_string(), node]), &label, None)
        })
        .collect()
}

fn track_items(core: &Core, ids: &[i64], context: &str) -> R<Vec<BrowseItem>> {
    let rows = core.tracks(ids.to_vec())?;
    Ok(rows
        .into_iter()
        .map(|t| BrowseItem {
            id: id(&["t", &t.id.to_string(), context]),
            subtitle: Some(match (&t.artist, &t.album) {
                (Some(a), Some(b)) => format!("{a} — {b}"),
                (Some(a), None) => a.clone(),
                (None, Some(b)) => b.clone(),
                _ => String::new(),
            }),
            title: t.title,
            art_hash: t.art_hash,
            kind: ItemKind::Track,
            playable: t.playable && !t.missing,
            browsable: false,
            grid_children: false,
            group: None,
        })
        .collect())
}

fn album_item(artist: &str, album: &str, art: Option<String>, subtitle: Option<String>) -> BrowseItem {
    BrowseItem {
        id: id(&["al", &field(artist), &field(album)]),
        title: album.into(),
        subtitle,
        art_hash: art,
        kind: ItemKind::Album,
        playable: true,
        browsable: false,
        grid_children: false,
        group: None,
    }
}

fn artist_item(name: &str, art: Option<String>, count: i64) -> BrowseItem {
    BrowseItem {
        id: id(&["ar", &field(name)]),
        title: name.into(),
        subtitle: Some(songs(count)),
        art_hash: art,
        kind: ItemKind::Artist,
        playable: false,
        browsable: true,
        grid_children: true,
        group: None,
    }
}

fn playlist_item(core: &Core, pid: i64) -> R<Option<BrowseItem>> {
    let p = core.playlists()?.into_iter().find(|p| p.id == pid);
    Ok(p.map(|p| {
        let is_folder = p.kind == "folder";
        let kind = if is_folder { ItemKind::Folder } else { ItemKind::Playlist };
        BrowseItem {
            id: id(&["pl", &pid.to_string()]),
            title: p.name,
            subtitle: (p.kind == "smart").then(|| "Smart playlist".to_string()),
            art_hash: None,
            kind,
            playable: !is_folder,
            browsable: is_folder,
            grid_children: false,
            group: None,
        }
    }))
}

/// The songs a node stands for, in play order.
pub(crate) fn track_ids(core: &Core, node: &str) -> R<Vec<i64>> {
    let f: Vec<&str> = node.split(SEP).collect();
    Ok(match f.as_slice() {
        ["al", artist, album] => core.album_track_ids(artist.to_string(), album.to_string())?,
        ["ar", artist] => core.artist_track_ids(artist.to_string())?,
        ["pl", pid] => core.playlist_track_ids(pid.parse().unwrap_or(-1))?,
        ["recentadd"] => core.recently_added_ids(RECENT_ADDED)?,
        ["search", q] => core.search_ids(q.to_string())?.into_iter().take(200).collect(),
        ["music"] => core.library_song_ids()?,
        _ => Vec::new(),
    })
}

/// A node's full list (before fitting it to the cap) and the action rows
/// that go above it.
fn full(core: &Core, node: &str) -> R<(Vec<BrowseItem>, Vec<BrowseItem>)> {
    let f: Vec<&str> = node.split(SEP).collect();
    let play_all = |title: &str| action(id(&["play", node]), title, None);
    Ok(match f.as_slice() {
        ["ar", artist] => {
            let albums = core.albums_by_artist(artist.to_string())?;
            let items = albums
                .into_iter()
                .map(|a| album_item(artist, &a.name, a.art_hash, a.year.map(|y| y.to_string())))
                .collect();
            (items, vec![play_all("Shuffle all")])
        }
        ["al", ..] | ["recentadd"] => (track_items(core, &track_ids(core, node)?, node)?, vec![play_all("Play all")]),
        ["pl", pid] => {
            let pid: i64 = pid.parse().unwrap_or(-1);
            let all = core.playlists()?;
            match all.iter().find(|p| p.id == pid) {
                Some(p) if p.kind == "folder" => {
                    let items = all
                        .iter()
                        .filter(|c| c.parent_id == Some(pid))
                        .filter_map(|c| playlist_item(core, c.id).ok().flatten())
                        .collect();
                    (items, vec![play_all("Play all")])
                }
                Some(_) => (
                    track_items(core, &track_ids(core, node)?, node)?,
                    vec![play_all("Play all"), action(id(&["play", "shuffle", node]), "Shuffle", None)],
                ),
                None => (Vec::new(), Vec::new()),
            }
        }
        ["playlists"] => {
            let all = core.playlists()?;
            let mut top: Vec<_> = all.iter().filter(|p| p.parent_id.is_none()).collect();
            // If everything lives inside one top-level folder (e.g. "Imported"),
            // unwrap it so playlists are one tap closer in the car.
            while top.len() == 1 && top[0].kind == "folder" {
                let fid = top[0].id;
                top = all.iter().filter(|p| p.parent_id == Some(fid)).collect();
            }
            let items = top
                .into_iter()
                .filter_map(|p| playlist_item(core, p.id).ok().flatten())
                .collect();
            (items, Vec::new())
        }
        ["recentalb"] => {
            let v = core.db.with(|c| browse::recent_albums(c, RECENT))?;
            let items = v
                .into_iter()
                .map(|a| {
                    let artist = a.artist.unwrap_or_default();
                    album_item(&artist, &a.name, a.art_hash, Some(artist.clone()))
                })
                .collect();
            (items, Vec::new())
        }
        ["toppl"] => {
            let v = core.db.with(|c| browse::top_playlists(c, RECENT))?;
            let items = v.into_iter().filter_map(|p| playlist_item(core, p.id).ok().flatten()).collect();
            (items, Vec::new())
        }
        _ => (Vec::new(), Vec::new()),
    })
}

fn home(core: &Core, cap: usize) -> R<Vec<BrowseItem>> {
    let mut v = Vec::new();
    let qp = Some("Quick Play".to_string());
    if let Some(q) = core.load_queue()? {
        let now = q.ids.get(q.index as usize).copied();
        let title = now.and_then(|i| core.track(i).ok().flatten()).map(|t| t.title);
        let mut it = action(id(&["play", "resume"]), "Resume", title);
        it.group = qp.clone();
        v.push(it);
    }
    let mut shuf = action(id(&["play", "shuffle"]), "Shuffle All", None);
    shuf.group = qp.clone();
    v.push(shuf);
    let mut party = action(id(&["play", "party"]), "Party Mix", None);
    party.group = qp;
    v.push(party);

    for p in core.pinned()? {
        if let Some(mut it) = item(core, &p)? {
            // Every pin on Home plays in a single tap.
            if it.kind != ItemKind::Folder {
                it.playable = true;
                it.browsable = false;
            }
            it.group = Some("Pinned".into());
            v.push(it);
        }
    }

    let recent: Vec<BrowseItem> = core
        .db
        .with(|c| browse::recent_albums(c, HOME_RECENT_ALBUMS))?
        .into_iter()
        .map(|a| {
            let artist = a.artist.unwrap_or_default();
            let mut it = album_item(&artist, &a.name, a.art_hash, Some(artist.clone()));
            it.group = Some("Recently Played Albums".into());
            it
        })
        .collect();

    let top: Vec<BrowseItem> = core
        .db
        .with(|c| browse::top_playlists(c, HOME_TOP_PLAYLISTS))?
        .into_iter()
        .filter_map(|p| playlist_item(core, p.id).ok().flatten())
        .map(|mut it| {
            it.group = Some("Most Played Playlists".into());
            it
        })
        .collect();

    // Reserve one slot for Recently Added, then split remaining room between
    // recent albums and top playlists so neither starves the other.
    let avail = cap.saturating_sub(v.len() + 1);
    let r_take = recent.len().min((avail / 2).max(avail.saturating_sub(top.len())));
    let t_take = top.len().min(avail.saturating_sub(r_take));
    v.extend(recent.into_iter().take(r_take));
    v.extend(top.into_iter().take(t_take));

    let mut ra = folder("recentadd".into(), "Recently Added", None);
    ra.group = Some("Library".into());
    v.push(ra);
    v.truncate(cap);
    Ok(v)
}

fn name_buckets(core: &Core, artists: bool, lo: usize, hi: usize, top: bool, cap: usize) -> R<Vec<BrowseItem>> {
    let n = core.names()?;
    let (keys, names, list) = if artists {
        (&n.artist_keys, &n.artist_names, &n.artists)
    } else {
        (&n.album_keys, &n.album_names, &n.albums)
    };
    let b: Vec<Bucket> = browse::buckets(keys, names, lo, hi, cap, top);
    if b.is_empty() {
        return Ok(list[lo..hi]
            .iter()
            .map(|a| {
                if artists {
                    artist_item(&a.name, a.art_hash.clone(), a.count)
                } else {
                    let artist = a.artist.clone().unwrap_or_default();
                    album_item(&artist, &a.name, a.art_hash.clone(), Some(artist.clone()))
                }
            })
            .collect());
    }
    let tag = if artists { "ab" } else { "lb" };
    Ok(b.into_iter()
        .map(|x| grid_folder(id(&[tag, &keys[x.lo], &keys[x.hi - 1]]), &x.label, Some(format!("{}", x.hi - x.lo))))
        .collect())
}

pub fn children(core: &Core, node: &str, cap: usize) -> R<Vec<BrowseItem>> {
    let f: Vec<&str> = node.split(SEP).collect();
    match f.as_slice() {
        ["root"] => Ok(vec![
            folder("home".into(), "Home", None),
            grid_folder("artists".into(), "Artists", None),
            grid_folder("albums".into(), "Albums", None),
            folder("playlists".into(), "Playlists", None),
        ]),
        ["home"] => home(core, cap),
        ["artists"] => {
            let n = core.names()?.artists.len();
            name_buckets(core, true, 0, n, true, cap)
        }
        ["albums"] => {
            let n = core.names()?.albums.len();
            name_buckets(core, false, 0, n, true, cap)
        }
        [tag @ ("ab" | "lb"), lo, hi] => {
            let artists = *tag == "ab";
            let n = core.names()?;
            let keys = if artists { &n.artist_keys } else { &n.album_keys };
            let (a, b) = browse::key_range(keys, lo, hi);
            name_buckets(core, artists, a, b, false, cap)
        }
        ["sec", lo, hi, inner @ ..] => {
            let inner = inner.join(&SEP.to_string());
            let (lo, hi): (usize, usize) = (lo.parse().unwrap_or(0), hi.parse().unwrap_or(0));
            let (items, _) = full(core, &inner)?;
            let hi = hi.min(items.len());
            let lo = lo.min(hi);
            Ok(paginate(&inner, items[lo..hi].to_vec(), lo, cap))
        }
        _ => {
            let (items, actions) = full(core, node)?;
            let room = cap.saturating_sub(actions.len()).max(2);
            let mut v = actions;
            v.extend(paginate(node, items, 0, room));
            Ok(v)
        }
    }
}

pub fn item(core: &Core, node: &str) -> R<Option<BrowseItem>> {
    let f: Vec<&str> = node.split(SEP).collect();
    Ok(match f.as_slice() {
        ["al", artist, album] => {
            let a = core.albums_by_artist(artist.to_string())?.into_iter().find(|a| a.name == *album);
            a.map(|a| album_item(artist, album, a.art_hash, Some(artist.to_string())))
        }
        ["ar", artist] => {
            let n = core.names()?;
            n.artists.iter().find(|a| a.name == *artist).map(|a| artist_item(&a.name, a.art_hash.clone(), a.count))
        }
        ["pl", pid] => playlist_item(core, pid.parse().unwrap_or(-1))?,
        ["t", tid, ctx @ ..] => {
            let ctx = ctx.join(&SEP.to_string());
            let tid: i64 = tid.parse().unwrap_or(-1);
            track_items(core, &[tid], &ctx)?.into_iter().next()
        }
        _ => None,
    })
}

fn request(ids: Vec<i64>, start: usize, title: String, source: String, shuffle: bool) -> Option<PlayRequest> {
    if ids.is_empty() {
        return None;
    }
    Some(PlayRequest { start: start.min(ids.len() - 1) as u32, ids, position_ms: 0, title, source, shuffle, party: false })
}

fn source_of(node: &str) -> String {
    match node.split(SEP).collect::<Vec<_>>().as_slice() {
        ["pl", pid] => format!("pl:{pid}"),
        _ => node.to_string(),
    }
}

pub fn resolve(core: &Core, node: &str) -> R<Option<PlayRequest>> {
    let f: Vec<&str> = node.split(SEP).collect();
    match f.as_slice() {
        ["t", tid, ctx @ ..] => {
            let ctx = ctx.join(&SEP.to_string());
            let tid: i64 = tid.parse().map_err(|_| CoreError::Failed { reason: "bad id".into() })?;
            let ids = track_ids(core, &ctx)?;
            let title = core.track(tid)?.map(|t| t.title).unwrap_or_default();
            match ids.iter().position(|i| *i == tid) {
                Some(i) => Ok(request(ids, i, title, source_of(&ctx), false)),
                None => Ok(request(vec![tid], 0, title, String::new(), false)),
            }
        }
        ["play", "resume"] => Ok(core.load_queue()?.map(|q| PlayRequest {
            start: q.index,
            position_ms: q.position_ms,
            title: "Resume".into(),
            party: q.source.starts_with("party:"),
            source: q.source.strip_prefix("party:").unwrap_or(&q.source).to_string(),
            ids: q.ids,
            shuffle: false,
        })),
        ["play", "shuffle"] => Ok(request(core.song_ids(String::new(), false)?, 0, "Shuffle All".into(), "music".into(), true)),
        ["play", "party"] => Ok(Some(PlayRequest {
            ids: Vec::new(),
            start: 0,
            position_ms: 0,
            title: "Party Mix".into(),
            source: "music".into(),
            shuffle: false,
            party: true,
        })),
        ["play", "shuffle", inner @ ..] => {
            let inner = inner.join(&SEP.to_string());
            Ok(request(track_ids(core, &inner)?, 0, title_of(core, &inner)?, source_of(&inner), true))
        }
        ["play", inner @ ..] => {
            let inner = inner.join(&SEP.to_string());
            let shuffle = inner.starts_with(&format!("ar{SEP}"));
            Ok(request(track_ids(core, &inner)?, 0, title_of(core, &inner)?, source_of(&inner), shuffle))
        }
        // A pinned album or playlist tapped on Home plays as a whole.
        ["al", ..] | ["pl", _] | ["ar", _] => resolve(core, &id(&["play", node])),
        _ => Ok(None),
    }
}

fn title_of(core: &Core, node: &str) -> R<String> {
    Ok(item(core, node)?.map(|i| i.title).unwrap_or_else(|| match node {
        "recentadd" => "Recently Added".into(),
        _ => String::new(),
    }))
}

/// Longest search or voice text considered; anything past it is dropped so
/// a controller can't make name matching do unbounded work.
const MAX_QUERY_CHARS: usize = 200;

fn clean(q: &str) -> String {
    let q: String = q.chars().take(MAX_QUERY_CHARS).map(|c| if c == SEP || c.is_control() { ' ' } else { c }).collect();
    q.trim().to_string()
}

pub fn search(core: &Core, query: &str, limit: usize) -> R<Vec<BrowseItem>> {
    let q = clean(query);
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let mut v = Vec::new();
    let names = core.db.with(|c| browse::match_names(c, &q, 0.5, 6))?;
    let n = core.names()?;
    let art: HashMap<&str, Option<String>> = n.artists.iter().map(|a| (a.name.as_str(), a.art_hash.clone())).collect();
    for m in names {
        match m.kind {
            NameKind::Album => {
                let artist = m.extra.unwrap_or_default();
                let a = n.albums.iter().find(|a| a.name == m.name && a.artist.as_deref() == Some(artist.as_str()));
                v.push(album_item(&artist, &m.name, a.and_then(|a| a.art_hash.clone()), Some(artist.clone())));
            }
            NameKind::Artist => {
                let count = n.artists.iter().find(|a| a.name == m.name).map(|a| a.count).unwrap_or(0);
                v.push(artist_item(&m.name, art.get(m.name.as_str()).cloned().flatten(), count));
            }
            NameKind::Playlist => {
                if let Some(it) = playlist_item(core, m.extra.and_then(|s| s.parse().ok()).unwrap_or(-1))? {
                    v.push(it);
                }
            }
        }
    }
    let ctx = id(&["search", &q]);
    let ids: Vec<i64> = core.search_ids(q.clone())?.into_iter().take(limit.saturating_sub(v.len())).collect();
    v.extend(track_items(core, &ids, &ctx)?);
    v.truncate(limit);
    Ok(v)
}

fn play_name(core: &Core, kind: &NameKind, name: &str, extra: Option<&str>) -> R<Option<PlayRequest>> {
    match kind {
        NameKind::Album => resolve(core, &id(&["play", "al", &field(extra.unwrap_or("")), &field(name)])),
        NameKind::Artist => resolve(core, &id(&["play", "ar", &field(name)])),
        NameKind::Playlist => resolve(core, &id(&["play", "pl", extra.unwrap_or("")])),
    }
}

/// Resolves a spoken request. Order: the assistant's structured hints,
/// then strong name matches (album, artist, playlist), then songs, then
/// weaker (misheard) name matches.
pub fn voice(core: &Core, query: &str, artist: Option<&str>, album: Option<&str>, title: Option<&str>) -> R<Option<PlayRequest>> {
    let (artist, album, title) = (artist.map(clean), album.map(clean), title.map(clean));
    let (artist, album, title) = (artist.as_deref(), album.as_deref(), title.as_deref());
    let q = clean(query);
    let norm = browse::normalize(&q);
    let hinted = [artist, album, title].iter().any(|h| h.map(|s| !s.trim().is_empty()).unwrap_or(false));
    if (norm.is_empty() && !hinted) || matches!(norm.as_str(), "music" | "some music" | "my music" | "anything" | "shuffle") {
        return resolve(core, &id(&["play", "shuffle"]));
    }
    if matches!(norm.as_str(), "party mix" | "party shuffle" | "party") {
        return resolve(core, &id(&["play", "party"]));
    }

    let best = |q: &str, kind: Option<NameKind>, min: f64| -> R<Option<browse::NameMatch>> {
        let v = core.db.with(|c| browse::match_names(c, q, min, 50))?;
        Ok(v.into_iter().find(|m| kind.as_ref().map(|k| *k == m.kind).unwrap_or(true)))
    };

    if let Some(al) = album.filter(|s| !s.trim().is_empty()) {
        let v = core.db.with(|c| browse::match_names(c, al, 0.35, 50))?;
        let want_artist = artist.map(browse::normalize);
        let pick = v
            .iter()
            .filter(|m| m.kind == NameKind::Album)
            .find(|m| match (&want_artist, &m.extra) {
                (Some(w), Some(e)) => browse::match_score(w, &browse::normalize(e)) >= 0.35,
                _ => true,
            })
            .or_else(|| v.iter().find(|m| m.kind == NameKind::Album));
        if let Some(m) = pick {
            return play_name(core, &m.kind, &m.name, m.extra.as_deref());
        }
    }
    if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
        let q = match artist {
            Some(a) => format!("{t} {a}"),
            None => t.to_string(),
        };
        let ids = core.search_ids(q)?;
        if let Some(first) = ids.first() {
            let title = core.track(*first)?.map(|t| t.title).unwrap_or_default();
            return Ok(request(ids.into_iter().take(200).collect(), 0, title, String::new(), false));
        }
    }
    if let Some(a) = artist.filter(|s| !s.trim().is_empty()) {
        if let Some(m) = best(a, Some(NameKind::Artist), 0.35)? {
            return play_name(core, &m.kind, &m.name, m.extra.as_deref());
        }
    }

    if let Some(m) = best(&q, None, 0.8)? {
        return play_name(core, &m.kind, &m.name, m.extra.as_deref());
    }
    let ids = core.search_ids(q.clone())?;
    if let Some(first) = ids.first() {
        let title = core.track(*first)?.map(|t| t.title).unwrap_or_default();
        return Ok(request(ids.into_iter().take(200).collect(), 0, title, id(&["search", &q]), false));
    }
    if let Some(m) = best(&q, None, 0.35)? {
        return play_name(core, &m.kind, &m.name, m.extra.as_deref());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::sync::Arc;
    use xtunes_core::db::sort_key;

    fn core() -> (Arc<Core>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("xta-{}-{}", std::process::id(), rand_u32()));
        let core = Core::open(dir.to_str().unwrap().to_string()).unwrap();
        core.db
            .with(|c| {
                let tx = c.transaction()?;
                // 600 artists × 2 albums × 12 tracks, plus one known album.
                let mut n = 0;
                for a in 0..600 {
                    let artist = format!("{} Band {a:03}", ["Alpha", "Bravo", "Charlie", "Delta", "Echo", "The Foxtrot"][a % 6]);
                    for al in 0..2 {
                        let album = format!("Record {a:03}-{al}");
                        for t in 1..=12 {
                            n += 1;
                            tx.execute(
                                "INSERT INTO tracks(path, folder_id, mtime, size, title, artist, album, track_no, date_added,
                                 sort_title, sort_artist, sort_album) VALUES (?,1,0,1,?,?,?,?,?,?,?,?)",
                                params![format!("/m/{n}"), format!("Song {t}"), artist, album, t, n, format!("song {t}"), sort_key(&artist), sort_key(&album)],
                            )?;
                        }
                    }
                }
                for t in 1..=5 {
                    tx.execute(
                        "INSERT INTO tracks(path, folder_id, mtime, size, title, artist, album, track_no, date_added,
                         sort_title, sort_artist, sort_album) VALUES (?,1,0,1,?,'Miles Davis','Kind of Blue',?,0,?,'miles davis','kind of blue')",
                        params![format!("/kob/{t}"), ["So What", "Freddie Freeloader", "Blue in Green", "All Blues", "Flamenco Sketches"][t - 1], t as i64, format!("t{t}")],
                    )?;
                }
                tx.commit()
            })
            .unwrap();
        (core, dir)
    }

    fn rand_u32() -> u32 {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Walks the whole tree and checks no list exceeds the cap and every
    /// album resolves to its tracks in 1 tap.
    fn walk(core: &Core, node: &str, cap: usize, depth: usize, tracks: &mut usize, max_depth: &mut usize) {
        let kids = children(core, node, cap).unwrap();
        assert!(kids.len() <= cap, "{node:?} has {} rows", kids.len());
        *max_depth = (*max_depth).max(depth);
        for k in kids {
            if k.kind == ItemKind::Album {
                assert!(k.playable && !k.browsable, "album {:?} should be 1-tap playable", k.id);
                let r = resolve(core, &k.id).unwrap().unwrap();
                *tracks += r.ids.len();
            } else if k.kind == ItemKind::Track {
                *tracks += 1;
            }
            if k.browsable && !matches!(k.id.as_str(), "home" | "playlists") {
                walk(core, &k.id, cap, depth + 1, tracks, max_depth);
            }
        }
    }

    #[test]
    fn every_list_fits_the_cap() {
        let (core, dir) = core();
        let tabs = children(&core, "root", 4).unwrap();
        assert!(tabs.iter().find(|t| t.id == "artists").unwrap().grid_children);
        assert!(tabs.iter().find(|t| t.id == "albums").unwrap().grid_children);
        assert!(!tabs.iter().find(|t| t.id == "playlists").unwrap().grid_children);

        let (mut tracks, mut depth) = (0, 0);
        walk(&core, "artists", 20, 1, &mut tracks, &mut depth);
        assert_eq!(tracks, 600 * 2 * 12 + 5);
        assert!(depth <= 4, "artists tree is {depth} deep");
        let (mut tracks, mut depth) = (0, 0);
        walk(&core, "albums", 20, 1, &mut tracks, &mut depth);
        assert_eq!(tracks, 600 * 2 * 12 + 5);
        // All 1,200 fixture albums share one initial, the worst case.
        assert!(depth <= 4, "albums tree is {depth} deep");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn playlists_unwrap_single_folder_and_play_on_tap() {
        let (core, dir) = core();
        let f = core.create_folder("Imported".into(), None).unwrap();
        let p1 = core.create_playlist("Drive".into(), Some(f), vec![1, 2, 3]).unwrap();
        let p2 = core.create_playlist("Chill".into(), Some(f), vec![4, 5]).unwrap();
        let kids = children(&core, "playlists", 20).unwrap();
        assert_eq!(kids.len(), 2);
        assert!(kids.iter().all(|k| k.kind == ItemKind::Playlist && k.playable && !k.browsable));
        let r = resolve(&core, &id(&["pl", &p1.to_string()])).unwrap().unwrap();
        assert_eq!(r.ids, vec![1, 2, 3]);
        assert_eq!(r.source, format!("pl:{p1}"));

        // Adding a second top-level item keeps the folder visible.
        let _p3 = core.create_playlist("Top".into(), None, vec![6]).unwrap();
        let top = children(&core, "playlists", 20).unwrap();
        assert_eq!(top.len(), 2);
        let folder_node = top.iter().find(|k| k.title == "Imported").unwrap();
        assert!(folder_node.browsable && !folder_node.playable);
        let _ = p2;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn long_playlist_is_sectioned_and_plays_in_context() {
        let (core, dir) = core();
        let ids: Vec<i64> = (1..=500).collect();
        let pid = core.create_playlist("Big".into(), None, ids).unwrap();
        let node = id(&["pl", &pid.to_string()]);
        let kids = children(&core, &node, 20).unwrap();
        assert!(kids.len() <= 20);
        assert_eq!(kids[0].kind, ItemKind::Action);
        let sec = kids.iter().find(|k| k.id.starts_with("sec")).unwrap();
        let rows = children(&core, &sec.id, 20).unwrap();
        let first_track = {
            let mut node = rows;
            while node[0].kind != ItemKind::Track {
                node = children(&core, &node[0].id, 20).unwrap();
            }
            node[0].clone()
        };
        let r = resolve(&core, &first_track.id).unwrap().unwrap();
        assert_eq!(r.ids.len(), 500);
        assert_eq!(r.start, 0);
        assert_eq!(r.source, format!("pl:{pid}"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn home_and_pins() {
        let (core, dir) = core();
        let pin = id(&["al", "Miles Davis", "Kind of Blue"]);
        let ar_pin = id(&["ar", "Miles Davis"]);
        core.set_pinned(pin.clone(), true).unwrap();
        core.set_pinned(ar_pin.clone(), true).unwrap();
        let h = children(&core, "home", 20).unwrap();
        assert_eq!(h[0].title, "Shuffle All");
        let al = h.iter().find(|i| i.id == pin && i.title == "Kind of Blue").unwrap();
        assert!(al.playable && !al.browsable && al.group.as_deref() == Some("Pinned"));
        let ar = h.iter().find(|i| i.id == ar_pin && i.title == "Miles Davis").unwrap();
        assert!(ar.playable && !ar.browsable && ar.group.as_deref() == Some("Pinned"));
        let r = resolve(&core, &pin).unwrap().unwrap();
        assert_eq!(r.ids.len(), 5);
        assert!(resolve(&core, &id(&["play", "party"])).unwrap().unwrap().party);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn voice_requests() {
        let (core, dir) = core();
        let r = voice(&core, "kind of blue", None, None, None).unwrap().unwrap();
        assert_eq!((r.ids.len(), r.title.as_str(), r.shuffle), (5, "Kind of Blue", false));
        let r = voice(&core, "kinda blue", None, None, None).unwrap().unwrap();
        assert_eq!(r.title, "Kind of Blue");
        let r = voice(&core, "miles davis", None, None, None).unwrap().unwrap();
        assert_eq!((r.ids.len(), r.shuffle), (5, true));
        let r = voice(&core, "", None, Some("Kind of Blue"), None).unwrap().unwrap();
        assert_eq!(r.ids.len(), 5);
        let r = voice(&core, "blue in green", None, None, None).unwrap().unwrap();
        assert_eq!(r.title, "Blue in Green");
        let r = voice(&core, "foxtrot band 007", None, None, None).unwrap().unwrap();
        assert_eq!(r.ids.len(), 24);
        assert!(voice(&core, "", None, None, None).unwrap().unwrap().shuffle);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_puts_names_first() {
        let (core, dir) = core();
        let v = search(&core, "kind of blue", 10).unwrap();
        assert_eq!(v[0].kind, ItemKind::Album);
        assert!(v.iter().any(|i| i.kind == ItemKind::Track));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hostile_ids_never_panic() {
        let (core, dir) = core();
        let long = "x".repeat(100_000);
        let nasty = [
            "", "\u{1f}", "\u{1f}\u{1f}\u{1f}", "al", "al\u{1f}", "ar\u{1f}\u{1f}\u{1f}", "pl\u{1f}-1",
            "pl\u{1f}99999999999999999999", "sec\u{1f}pl\u{1f}1\u{1f}-5\u{1f}x", "sec\u{1f}al\u{1f}a\u{1f}b\u{1f}4294967295",
            "ab\u{1f}\u{1f}", "lb\u{1f}zz\u{1f}aa", "t\u{1f}abc\u{1f}", "t\u{1f}1\u{1f}sec\u{1f}x", "play\u{1f}",
            "play\u{1f}play\u{1f}play", "search\u{1f}%%%\u{1f}", "../../etc/passwd", "root\u{1f}home",
        ];
        for n in nasty.iter().map(|s| s.to_string()).chain([long.clone(), format!("al\u{1f}{long}\u{1f}{long}")]) {
            for cap in [0, 1, 4, 20, u32::MAX] {
                let _ = core.children(n.clone(), cap);
            }
            let _ = core.item(n.clone());
            let _ = core.resolve(n.clone());
            let _ = core.search_items(n.clone(), 50);
            let _ = core.voice(n.clone(), Some(n.clone()), Some(n.clone()), Some(n.clone()));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sorts_follow_settings() {
        let (core, dir) = core();
        // Songs: by name by default; newest first by date added, and playing
        // from the Songs list follows the chosen order.
        assert_eq!(core.song_sort().unwrap(), "name");
        core.set_song_sort("dateAdded".into()).unwrap();
        let ids = core.library_song_ids().unwrap();
        assert_eq!(core.track(ids[0]).unwrap().unwrap().path, "/m/14400");
        assert_eq!(track_ids(&core, "music").unwrap(), ids);
        assert!(core.set_song_sort("bogus".into()).is_err());

        // Albums: newest first by their latest song; Kind of Blue (added at 0) last.
        assert_eq!(core.sorted_albums().unwrap()[0].name, "Kind of Blue");
        core.set_album_sort("dateAdded".into()).unwrap();
        let albums = core.sorted_albums().unwrap();
        assert_eq!(albums[0].name, "Record 599-1");
        assert_eq!(albums.last().unwrap().name, "Kind of Blue");

        // Playlists: manual order is saved per folder.
        let a = core.create_playlist("A".into(), None, vec![]).unwrap();
        let b = core.create_playlist("B".into(), None, vec![]).unwrap();
        let f = core.create_folder("F".into(), None).unwrap();
        let c = core.create_playlist("C".into(), Some(f), vec![]).unwrap();
        core.reorder_playlists(None, vec![f, b, a, c]).unwrap();
        let order: Vec<i64> = core.playlists().unwrap().iter().map(|p| p.id).collect();
        assert_eq!(order, vec![f, b, a, c]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
