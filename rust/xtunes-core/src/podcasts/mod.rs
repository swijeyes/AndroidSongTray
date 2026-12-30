// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Podcast subscriptions.
//!
//! A subscription is a row in the `podcasts` table. Its episodes are stored as
//! ordinary `tracks` rows tagged with `podcast_id`, so they play through the
//! same engine, queue and Now Playing as music. An episode's `source_url` is
//! the feed enclosure URL; its `path` starts as that URL and becomes the
//! downloaded file once it is played. Podcast tracks are excluded from the
//! music library, the scanner and Party Mix (see `db::queries`, `scanner` and
//! `playlists`).
//!
//! Only feed parsing and the database live here; fetching feeds and
//! downloading episodes is done by the desktop app (which owns the network and
//! the download directory).

use crate::db::sort_key;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Podcast {
    pub id: i64,
    pub title: String,
    pub author: Option<String>,
    pub feed_url: String,
    pub image_url: Option<String>,
    pub description: Option<String>,
    pub art_hash: Option<String>,
    pub last_refresh: Option<i64>,
    pub episode_count: i64,
}

/// A parsed podcast feed: channel metadata and its episodes.
#[derive(Debug, Default, Clone)]
pub struct Feed {
    pub title: Option<String>,
    pub author: Option<String>,
    pub image_url: Option<String>,
    pub description: Option<String>,
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Default, Clone)]
pub struct Episode {
    pub title: Option<String>,
    pub description: Option<String>,
    pub enclosure_url: Option<String>,
    pub enclosure_type: Option<String>,
    pub pub_date: Option<i64>,
    pub duration_ms: Option<i64>,
}

// ----------------------------------------------------------------- queries

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Podcast>> {
    let mut st = conn.prepare(
        "SELECT p.id, p.title, p.author, p.feed_url, p.image_url, p.description, p.art_hash, p.last_refresh,
           (SELECT count(*) FROM tracks t WHERE t.podcast_id = p.id)
         FROM podcasts p ORDER BY lower(COALESCE(p.title, p.feed_url))",
    )?;
    let v = st
        .query_map([], |r| {
            Ok(Podcast {
                id: r.get(0)?,
                title: r.get::<_, Option<String>>(1)?.unwrap_or_else(|| "Podcast".into()),
                author: r.get(2)?,
                feed_url: r.get(3)?,
                image_url: r.get(4)?,
                description: r.get(5)?,
                art_hash: r.get(6)?,
                last_refresh: r.get(7)?,
                episode_count: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

pub fn get(conn: &Connection, id: i64) -> rusqlite::Result<Option<Podcast>> {
    Ok(list(conn)?.into_iter().find(|p| p.id == id))
}

/// Finds a subscription by feed URL, if any.
pub fn find_by_url(conn: &Connection, url: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT id FROM podcasts WHERE feed_url = ?", [url], |r| r.get(0)).optional()
}

/// Inserts or updates a subscription's channel metadata; returns its id.
pub fn upsert_podcast(conn: &Connection, feed_url: &str, feed: &Feed, art_hash: Option<&str>) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO podcasts(feed_url, title, author, image_url, description, art_hash)
         VALUES (?1,?2,?3,?4,?5,?6)
         ON CONFLICT(feed_url) DO UPDATE SET
           title=COALESCE(excluded.title, podcasts.title),
           author=COALESCE(excluded.author, podcasts.author),
           image_url=COALESCE(excluded.image_url, podcasts.image_url),
           description=COALESCE(excluded.description, podcasts.description),
           art_hash=COALESCE(excluded.art_hash, podcasts.art_hash)",
        params![feed_url, feed.title, feed.author, feed.image_url, feed.description, art_hash],
    )?;
    conn.query_row("SELECT id FROM podcasts WHERE feed_url = ?", [feed_url], |r| r.get(0))
}

/// Adds any episodes not already stored, as `tracks` rows. Returns how many
/// were added. Existing episodes (matched by their enclosure URL) are left
/// untouched so downloads and play counts survive a refresh.
pub fn sync_episodes(
    conn: &mut Connection,
    podcast_id: i64,
    feed: &Feed,
    now: i64,
) -> rusqlite::Result<usize> {
    let (podcast_title, author, art_hash): (Option<String>, Option<String>, Option<String>) = conn.query_row(
        "SELECT title, author, art_hash FROM podcasts WHERE id = ?",
        [podcast_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let album = podcast_title.clone().unwrap_or_else(|| "Podcast".into());
    let artist = author.or(podcast_title).unwrap_or_else(|| "Podcast".into());

    let tx = conn.transaction()?;
    let mut added = 0;
    for (i, ep) in feed.episodes.iter().enumerate() {
        let Some(url) = ep.enclosure_url.as_deref().filter(|u| !u.is_empty()) else { continue };
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM tracks WHERE podcast_id = ? AND source_url = ? LIMIT 1",
                params![podcast_id, url],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if exists {
            continue;
        }
        let title = ep.title.clone().unwrap_or_else(|| "Untitled Episode".into());
        // Keep the feed order (newest usually first) stable when pub dates are
        // missing by nudging date_added so later items sort below earlier ones.
        let date_added = ep.pub_date.unwrap_or(now - i as i64);
        let codec = ep
            .enclosure_type
            .as_deref()
            .and_then(ext_from_mime)
            .map(|e| e.to_uppercase())
            .unwrap_or_else(|| "Podcast".into());
        tx.execute(
            "INSERT OR IGNORE INTO tracks(
               path, folder_id, mtime, size, title, artist, album_artist, album, genre, comment,
               duration_ms, codec, art_hash, date_added, missing, playable, podcast_id, source_url,
               sort_title, sort_artist, sort_album)
             VALUES (?1,-1,0,0,?2,?3,?3,?4,'Podcast',?5,?6,?7,?8,?9,0,0,?10,?1,?11,?12,?13)",
            params![
                url,
                title,
                artist,
                album,
                ep.description,
                ep.duration_ms,
                codec,
                art_hash,
                date_added,
                podcast_id,
                sort_key(&title),
                sort_key(&artist),
                sort_key(&album),
            ],
        )?;
        added += 1;
    }
    tx.commit()?;
    Ok(added)
}

/// Removes a subscription and all of its episode tracks. Returns the local
/// file paths of episodes that had been downloaded, so the caller can delete
/// them from disk.
pub fn delete(conn: &mut Connection, id: i64) -> rusqlite::Result<Vec<String>> {
    let tx = conn.transaction()?;
    let files: Vec<String> = {
        let mut st =
            tx.prepare("SELECT path FROM tracks WHERE podcast_id = ? AND playable = 1 AND path NOT LIKE '%://%'")?;
        let v = st.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        v
    };
    tx.execute("DELETE FROM tracks WHERE podcast_id = ?", [id])?;
    tx.execute("DELETE FROM podcasts WHERE id = ?", [id])?;
    crate::playlists::prune_orphans(&tx)?;
    tx.commit()?;
    Ok(files)
}

pub fn set_refreshed(conn: &Connection, id: i64, when: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE podcasts SET last_refresh = ? WHERE id = ?", params![when, id])?;
    Ok(())
}

/// Marks an episode downloaded: its `path` becomes the local file and it
/// becomes playable. Keeps the feed metadata and `source_url` intact.
pub fn set_downloaded(conn: &Connection, track_id: i64, local_path: &str, size: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE tracks SET path = ?, size = ?, playable = 1, missing = 0 WHERE id = ? AND podcast_id IS NOT NULL",
        params![local_path, size, track_id],
    )?;
    Ok(())
}

/// The episode's source URL and current (possibly already local) path.
pub fn episode_source(conn: &Connection, track_id: i64) -> rusqlite::Result<Option<(Option<String>, String, bool)>> {
    conn.query_row(
        "SELECT source_url, path, COALESCE(playable,0) FROM tracks WHERE id = ? AND podcast_id IS NOT NULL",
        [track_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
    )
    .optional()
}

fn ext_from_mime(mime: &str) -> Option<&'static str> {
    match mime.split(';').next().unwrap_or("").trim() {
        "audio/mpeg" | "audio/mp3" => Some("mp3"),
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => Some("m4a"),
        "audio/ogg" | "application/ogg" => Some("ogg"),
        "audio/opus" => Some("opus"),
        "audio/flac" | "audio/x-flac" => Some("flac"),
        "audio/wav" | "audio/x-wav" => Some("wav"),
        "audio/aiff" | "audio/x-aiff" => Some("aiff"),
        _ => None,
    }
}

/// Picks a file extension for a download from the enclosure type, falling back
/// to the URL's own extension and then `mp3`.
pub fn download_ext(enclosure_type: Option<&str>, url: &str) -> String {
    if let Some(e) = enclosure_type.and_then(ext_from_mime) {
        return e.to_string();
    }
    let tail = url.split(['?', '#']).next().unwrap_or(url);
    if let Some(dot) = tail.rfind('.') {
        let ext: String = tail[dot + 1..].chars().take(5).filter(|c| c.is_ascii_alphanumeric()).collect();
        if (2..=5).contains(&ext.len()) {
            return ext.to_lowercase();
        }
    }
    "mp3".into()
}

// --------------------------------------------------------------- feed parsing

/// Parses an RSS (or basic Atom) podcast feed. Best-effort: unknown elements
/// are ignored and malformed fields are simply dropped.
pub fn parse_feed(xml: &str) -> Feed {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    let config = reader.config_mut();
    config.trim_text(true);
    config.check_end_names = false;

    let mut feed = Feed::default();
    let mut in_item = false;
    let mut in_channel_image = false;
    let mut cur = String::new();
    let mut text = String::new();
    let mut item = Episode::default();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local(e.name().as_ref());
                match name.as_str() {
                    "item" | "entry" => {
                        in_item = true;
                        item = Episode::default();
                    }
                    "image" if !in_item => in_channel_image = true,
                    "enclosure" => read_enclosure(&e, &mut item),
                    _ => {}
                }
                cur = name;
                text.clear();
            }
            Ok(Event::Empty(e)) => {
                let name = local(e.name().as_ref());
                match name.as_str() {
                    "enclosure" => read_enclosure(&e, &mut item),
                    // Atom <link href="..." rel="enclosure"/> or RSS <itunes:image href="..."/>.
                    "link" if in_item => read_atom_link(&e, &mut item),
                    "image" if !in_item && feed.image_url.is_none() => {
                        if let Some(h) = attr(&e, "href") {
                            feed.image_url = Some(h);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                let raw = t.into_inner();
                if let Ok(s) = quick_xml::escape::unescape(&raw) {
                    text.push_str(&s);
                }
            }
            Ok(Event::CData(t)) => {
                text.push_str(&t.into_inner());
            }
            Ok(Event::End(e)) => {
                let name = local(e.name().as_ref());
                let value = text.trim().to_string();
                if name == "item" || name == "entry" {
                    if item.enclosure_url.is_some() {
                        feed.episodes.push(std::mem::take(&mut item));
                    }
                    in_item = false;
                } else if name == "image" && !in_item {
                    in_channel_image = false;
                } else if name == cur && !value.is_empty() {
                    apply_field(&name, &value, &mut feed, &mut item, in_item, in_channel_image);
                }
                text.clear();
                cur.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
    feed
}

/// Lowercased local part of a (possibly namespaced) element name.
fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase()
}

fn apply_field(
    name: &str,
    value: &str,
    feed: &mut Feed,
    item: &mut Episode,
    in_item: bool,
    in_channel_image: bool,
) {
    match name {
        "title" => {
            if in_item {
                item.title.get_or_insert_with(|| value.to_string());
            } else if !in_channel_image {
                feed.title.get_or_insert_with(|| value.to_string());
            }
        }
        "author" | "creator" => {
            if !in_item {
                feed.author.get_or_insert_with(|| value.to_string());
            }
        }
        "description" | "summary" | "subtitle" => {
            if in_item {
                item.description.get_or_insert_with(|| truncate(value, 2000));
            } else {
                feed.description.get_or_insert_with(|| truncate(value, 2000));
            }
        }
        "url" if in_channel_image => {
            feed.image_url.get_or_insert_with(|| value.to_string());
        }
        "duration" if in_item => {
            item.duration_ms = parse_duration(value);
        }
        "pubdate" | "published" | "date" if in_item => {
            item.pub_date = parse_date(value);
        }
        _ => {}
    }
}

fn read_enclosure(e: &quick_xml::events::BytesStart, item: &mut Episode) {
    if let Some(u) = attr(e, "url") {
        item.enclosure_url = Some(u);
    }
    if let Some(t) = attr(e, "type") {
        item.enclosure_type = Some(t);
    }
}

fn read_atom_link(e: &quick_xml::events::BytesStart, item: &mut Episode) {
    if attr(e, "rel").as_deref() == Some("enclosure") {
        if let Some(u) = attr(e, "href") {
            item.enclosure_url = Some(u);
        }
        if let Some(t) = attr(e, "type") {
            item.enclosure_type = Some(t);
        }
    }
}

fn attr(e: &quick_xml::events::BytesStart, key: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if local(a.key.as_ref()) == key {
            #[allow(deprecated)] // unescape_value: fine for UTF-8 feeds; avoids the XmlVersion argument
            return a.unescape_value().ok().map(|v| v.trim().to_string()).filter(|s| !s.is_empty());
        }
    }
    None
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

/// Parses an iTunes duration ("HH:MM:SS", "MM:SS" or plain seconds) to ms.
pub fn parse_duration(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if s.contains(':') {
        let mut secs: i64 = 0;
        for part in s.split(':') {
            secs = secs * 60 + part.trim().parse::<i64>().ok()?;
        }
        Some(secs * 1000)
    } else if let Ok(secs) = s.parse::<f64>() {
        Some((secs * 1000.0) as i64)
    } else {
        None
    }
}

/// Parses an RFC 822 / RFC 2822 date ("Wed, 15 Jun 2022 19:00:00 GMT") to a
/// Unix timestamp in seconds. Time zone offsets of the form +HHMM are applied;
/// named zones other than GMT/UT/Z are treated as UTC.
pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    // Drop an optional leading weekday ("Wed, ").
    let s = s.split_once(", ").map(|(_, rest)| rest).unwrap_or(s).trim();
    let mut it = s.split_whitespace();
    let day: i64 = it.next()?.parse().ok()?;
    let month = month_num(it.next()?)?;
    let year_raw: i64 = it.next()?.parse().ok()?;
    let year = if year_raw < 100 { 1900 + year_raw } else { year_raw };
    let time = it.next()?;
    let mut tp = time.split(':');
    let hh: i64 = tp.next()?.parse().ok()?;
    let mm: i64 = tp.next().unwrap_or("0").parse().ok()?;
    let ss: i64 = tp.next().unwrap_or("0").parse().ok()?;
    let offset_secs = it.next().map(parse_tz).unwrap_or(0);
    let days = days_from_civil(year, month, day);
    Some(days * 86400 + hh * 3600 + mm * 60 + ss - offset_secs)
}

fn parse_tz(tz: &str) -> i64 {
    let tz = tz.trim();
    if let Some(rest) = tz.strip_prefix(['+', '-']) {
        if rest.len() == 4 {
            if let (Ok(h), Ok(m)) = (rest[0..2].parse::<i64>(), rest[2..4].parse::<i64>()) {
                let sign = if tz.starts_with('-') { -1 } else { 1 };
                return sign * (h * 3600 + m * 60);
            }
        }
    }
    0
}

fn month_num(m: &str) -> Option<i64> {
    let m = m.get(..3)?.to_ascii_lowercase();
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|&x| x == m)
        .map(|i| i as i64 + 1)
}

/// Days since the Unix epoch for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1:02:03"), Some(3_723_000));
        assert_eq!(parse_duration("03:30"), Some(210_000));
        assert_eq!(parse_duration("90"), Some(90_000));
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn dates() {
        // 2022-06-15 19:00:00 UTC = 1655319600
        assert_eq!(parse_date("Wed, 15 Jun 2022 19:00:00 GMT"), Some(1_655_319_600));
        assert_eq!(parse_date("15 Jun 2022 19:00:00 +0000"), Some(1_655_319_600));
        // +0100 means local is one hour ahead of UTC, so UTC is one hour earlier.
        assert_eq!(parse_date("Wed, 15 Jun 2022 20:00:00 +0100"), Some(1_655_319_600));
        assert_eq!(parse_date("not a date"), None);
    }

    #[test]
    fn parses_a_small_feed() {
        let xml = r#"<?xml version="1.0"?>
          <rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
            <channel>
              <title>My Show</title>
              <itunes:author>Jane Doe</itunes:author>
              <description>About stuff.</description>
              <image><url>https://ex.com/art.jpg</url></image>
              <item>
                <title>Episode One</title>
                <description><![CDATA[First <b>episode</b>.]]></description>
                <pubDate>Wed, 15 Jun 2022 19:00:00 GMT</pubDate>
                <itunes:duration>1:02:03</itunes:duration>
                <enclosure url="https://ex.com/1.mp3" type="audio/mpeg" length="123"/>
              </item>
              <item>
                <title>Episode Two</title>
                <enclosure url="https://ex.com/2.mp3" type="audio/mpeg"/>
              </item>
            </channel>
          </rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.title.as_deref(), Some("My Show"));
        assert_eq!(feed.author.as_deref(), Some("Jane Doe"));
        assert_eq!(feed.image_url.as_deref(), Some("https://ex.com/art.jpg"));
        assert_eq!(feed.episodes.len(), 2);
        assert_eq!(feed.episodes[0].title.as_deref(), Some("Episode One"));
        assert_eq!(feed.episodes[0].enclosure_url.as_deref(), Some("https://ex.com/1.mp3"));
        assert_eq!(feed.episodes[0].duration_ms, Some(3_723_000));
        assert_eq!(feed.episodes[0].pub_date, Some(1_655_319_600));
    }
}
