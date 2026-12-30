// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! M3U / M3U8 / PLS import and export.

use std::path::{Path, PathBuf};

pub struct Entry {
    pub path: String,
    pub title: Option<String>,
    pub duration_secs: i64,
}

/// Playlist files larger than this are rejected.
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Entries past this many are ignored.
pub const MAX_ENTRIES: usize = 50_000;

/// Playlist file extensions that can be imported (VLC saves XSPF by default).
pub const EXTS: [&str; 4] = ["m3u", "m3u8", "pls", "xspf"];

pub fn is_playlist(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x))).unwrap_or(false)
}

/// A parsed playlist: its own title (XSPF only) and its entries in order.
pub struct Parsed {
    pub title: Option<String>,
    pub paths: Vec<PathBuf>,
}

/// Reads a playlist file and returns absolute paths in order.
pub fn read(file: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(read_parsed(file)?.paths)
}

pub fn read_parsed(file: &Path) -> Result<Parsed, String> {
    let len = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
    if len > MAX_BYTES {
        return Err("The playlist file is too large.".into());
    }
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    parse(&bytes, name, file.parent())
}

/// Parses playlist text. `name` (the file name) picks the format when the
/// contents don't; relative entries are resolved against `base`, or kept
/// relative when there is none.
pub fn parse(bytes: &[u8], name: &str, base: Option<&Path>) -> Result<Parsed, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The playlist file is too large.".into());
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let head = text.trim_start();
    let base = base.map(Path::to_path_buf).unwrap_or_default();
    if ext == "xspf" || head.starts_with("<?xml") || head.starts_with("<playlist") {
        let (title, locations) = xspf(text);
        let paths = locations.iter().take(MAX_ENTRIES).filter_map(|l| resolve_uri(&base, l)).collect();
        return Ok(Parsed { title, paths });
    }
    let is_pls = ext == "pls" || head.starts_with("[playlist]");
    let raw: Vec<String> = if is_pls {
        let mut items: Vec<(u32, String)> = text
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                let rest = l.strip_prefix("File")?;
                let (n, v) = rest.split_once('=')?;
                Some((n.trim().parse().ok()?, v.trim().to_string()))
            })
            .collect();
        items.sort_by_key(|(n, _)| *n);
        items.into_iter().map(|(_, v)| v).collect()
    } else {
        text.lines()
            .map(|l| l.trim().trim_start_matches('\u{feff}'))
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect()
    };
    let paths = raw.iter().take(MAX_ENTRIES).filter_map(|p| resolve_uri(&base, p)).collect();
    Ok(Parsed { title: None, paths })
}

/// Turns an entry (a path, or a `file://` URI) into a path. Streams
/// (`http://` and other schemes) are skipped.
fn resolve_uri(base: &Path, entry: &str) -> Option<PathBuf> {
    let entry = entry.trim();
    if entry.is_empty() || entry.contains('\0') {
        return None;
    }
    let decoded = if let Some(rest) = strip_prefix_ci(entry, "file://") {
        // file:///abs, file://localhost/abs or file:///C:/abs.
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        percent_decode(rest)
    } else if has_scheme(entry) {
        return None;
    } else {
        entry.to_string()
    };
    let mut s = decoded.replace('\\', "/");
    // A Windows drive path ("/C:/Music/…" or "C:/Music/…"): keep it as given;
    // only its trailing components are useful, for matching by suffix.
    if s.len() > 2 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':' {
        s.remove(0);
    }
    let p = PathBuf::from(&s);
    let windows = s.len() > 1 && s.as_bytes()[1] == b':';
    Some(if p.is_absolute() || windows || base.as_os_str().is_empty() { p } else { base.join(p) })
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &s[prefix.len()..])
}

/// True for "scheme:…" URIs, but not for Windows drive letters ("C:\…").
fn has_scheme(s: &str) -> bool {
    match s.find(':') {
        Some(i) if i > 1 => s[..i].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')),
        _ => false,
    }
}

/// Reads an XSPF playlist (VLC's own format): the playlist title and each
/// track's first `<location>`. A small scanner rather than a full XML parser;
/// DTDs and entity declarations are ignored, so nothing expands.
fn xspf(text: &str) -> (Option<String>, Vec<String>) {
    let mut title = None;
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase();
    // The playlist title is the first <title> before the track list.
    let tracks_at = lower.find("<tracklist").unwrap_or(lower.len());
    if let Some(t) = element(text, &lower, "title", 0).filter(|(at, _)| *at < tracks_at) {
        let t = xml_unescape(t.1.trim());
        if !t.is_empty() {
            title = Some(one_line(&t).chars().take(200).collect());
        }
    }
    let mut i = tracks_at;
    while let Some(start) = lower[i..].find("<track").map(|p| p + i) {
        // "<tracklist" also starts with "<track".
        let after = lower.as_bytes().get(start + 6).copied();
        if !matches!(after, Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')) {
            i = start + 6;
            continue;
        }
        let end = lower[start..].find("</track>").map(|p| p + start).unwrap_or(lower.len());
        if let Some((_, loc)) = element(&text[..end], &lower[..end], "location", start) {
            out.push(xml_unescape(loc.trim()));
            if out.len() >= MAX_ENTRIES {
                break;
            }
        }
        i = end;
    }
    (title, out)
}

/// The text of the first `<tag>…</tag>` at or after `from`, with its offset.
fn element<'a>(text: &'a str, lower: &str, tag: &str, from: usize) -> Option<(usize, &'a str)> {
    let open = format!("<{tag}");
    let mut i = from;
    loop {
        let s = lower[i..].find(&open)? + i;
        let rest = &lower[s + open.len()..];
        let gt = rest.find('>')?;
        // "<titlex>" is a different element; "<title/>" is empty.
        if !rest[..gt].is_empty() && !rest.starts_with([' ', '\t', '\n', '\r', '/']) {
            i = s + open.len();
            continue;
        }
        if rest[..gt].ends_with('/') {
            return Some((s, ""));
        }
        let body = s + open.len() + gt + 1;
        let close = lower[body..].find(&format!("</{tag}"))? + body;
        let inner = &text[body..close];
        let inner = inner.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(inner);
        return Some((s, inner));
    }
}

fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(semi) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..semi];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) if c != '\0' => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn hex_digit(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// Decodes %XX escapes. Works on bytes, so malformed input such as "%aé"
/// can't split a multi-byte character.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(hi), Some(lo)) = (hex_digit(b[i + 1]), hex_digit(b[i + 2])) {
                out.push(hi << 4 | lo);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Titles go on one line: line breaks in tags must not add playlist entries.
fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

pub fn write(file: &Path, entries: &[Entry]) -> Result<(), String> {
    let is_pls = file.extension().map(|e| e.eq_ignore_ascii_case("pls")).unwrap_or(false);
    // A file name containing a line break can't be written safely; leave it out.
    let entries: Vec<&Entry> = entries.iter().filter(|e| !e.path.contains(['\n', '\r'])).collect();
    let mut out = String::new();
    if is_pls {
        out.push_str("[playlist]\n");
        for (i, e) in entries.iter().enumerate() {
            let n = i + 1;
            out.push_str(&format!("File{n}={}\n", e.path));
            if let Some(t) = &e.title {
                out.push_str(&format!("Title{n}={}\n", one_line(t)));
            }
            out.push_str(&format!("Length{n}={}\n", e.duration_secs));
        }
        out.push_str(&format!("NumberOfEntries={}\nVersion=2\n", entries.len()));
    } else {
        out.push_str("#EXTM3U\n");
        for e in entries {
            out.push_str(&format!("#EXTINF:{},{}\n{}\n", e.duration_secs, one_line(e.title.as_deref().unwrap_or("")), e.path));
        }
    }
    std::fs::write(file, out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_m3u_and_pls() {
        let dir = std::env::temp_dir().join(format!("xt-m3u-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entries = vec![
            Entry { path: "/music/a.mp3".into(), title: Some("A - One".into()), duration_secs: 10 },
            Entry { path: "/music/b c.flac".into(), title: None, duration_secs: 20 },
        ];
        for name in ["x.m3u8", "x.pls"] {
            let f = dir.join(name);
            write(&f, &entries).unwrap();
            let back = read(&f).unwrap();
            assert_eq!(back, vec![PathBuf::from("/music/a.mp3"), PathBuf::from("/music/b c.flac")]);
        }
        std::fs::write(dir.join("rel.m3u"), "#EXTM3U\nsub/song.mp3\nfile:///abs/x%20y.mp3\n").unwrap();
        let back = read(&dir.join("rel.m3u")).unwrap();
        assert_eq!(back[0], dir.join("sub/song.mp3"));
        assert_eq!(back[1], PathBuf::from("/abs/x y.mp3"));
        // Malformed escapes and multi-byte text don't panic.
        assert_eq!(percent_decode("%aé%zz%4"), "%aé%zz%4");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
        // Line breaks in titles or paths can't inject entries.
        let tricky = vec![
            Entry { path: "/music/ok.mp3".into(), title: Some("A\n/etc/passwd".into()), duration_secs: 1 },
            Entry { path: "/music/bad\n/etc/hosts".into(), title: None, duration_secs: 1 },
        ];
        write(&dir.join("t.m3u8"), &tricky).unwrap();
        assert_eq!(read(&dir.join("t.m3u8")).unwrap(), vec![PathBuf::from("/music/ok.mp3")]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
