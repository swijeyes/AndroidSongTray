// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Tag and technical-info reading and tag writing via lofty.

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::FileType;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{Tag, TagType};
use serde::Deserialize;
use std::path::Path;

/// File extensions the scanner picks up.
pub const SCAN_EXTS: &[&str] = &[
    "mp3", "mp2", "m4a", "m4b", "m4p", "aac", "flac", "ogg", "oga", "opus", "wav", "aif", "aiff", "aifc", "caf", "wma",
    "ape", "wv",
];

/// Extensions the audio engine can decode.
const PLAYABLE_EXTS: &[&str] =
    &["mp3", "mp2", "m4a", "m4b", "aac", "flac", "ogg", "oga", "wav", "aif", "aiff", "aifc", "caf"];

/// Opus is decoded by Android's player (ExoPlayer) but not by the desktop engine.
const OPUS_PLAYABLE: bool = cfg!(target_os = "android");

pub fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub fn is_scannable(path: &Path) -> bool {
    SCAN_EXTS.contains(&ext_of(path).as_str())
}

#[derive(Debug, Default, Clone)]
pub struct TrackMeta {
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
    pub compilation: bool,
    pub duration_ms: i64,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub codec: String,
    pub playable: bool,
    pub sort_title: String,
    pub sort_artist: String,
    pub sort_album: String,
    pub picture: Option<Vec<u8>>,
    pub rg_track_gain: Option<f64>,
    pub rg_track_peak: Option<f64>,
    pub rg_album_gain: Option<f64>,
    pub rg_album_peak: Option<f64>,
}

fn clean(s: Option<&str>) -> Option<String> {
    s.map(|v| v.trim().trim_end_matches('\0').to_string()).filter(|v| !v.is_empty())
}

fn kind_name(ft: Option<FileType>, ext: &str, lossless_mp4: bool) -> String {
    match ft {
        Some(FileType::Mpeg) => "MPEG audio file",
        Some(FileType::Mp4) if ext == "m4p" => "Protected AAC audio file",
        Some(FileType::Mp4) if lossless_mp4 => "Apple Lossless audio file",
        Some(FileType::Mp4) | Some(FileType::Aac) => "AAC audio file",
        Some(FileType::Flac) => "FLAC audio file",
        Some(FileType::Vorbis) => "Ogg Vorbis file",
        Some(FileType::Opus) => "Opus audio file",
        Some(FileType::Speex) => "Speex audio file",
        Some(FileType::Wav) => "WAV audio file",
        Some(FileType::Aiff) => "AIFF audio file",
        Some(FileType::Ape) => "Monkey's Audio file",
        Some(FileType::WavPack) => "WavPack audio file",
        Some(FileType::Mpc) => "Musepack audio file",
        _ => match ext {
            "wma" => "Windows Media audio file",
            "caf" => "Core Audio file",
            _ => "Audio file",
        },
    }
    .to_string()
}

/// Reads tags, duration and technical info. Never fails: unreadable files
/// get a title from their file name and are marked unplayable when the
/// format is unknown.
pub fn read(path: &Path) -> TrackMeta {
    let ext = ext_of(path);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_string();
    let playable = PLAYABLE_EXTS.contains(&ext.as_str()) || (OPUS_PLAYABLE && ext == "opus");
    let mut m = TrackMeta { playable, ..Default::default() };

    let tagged = Probe::open(path)
        .ok()
        .and_then(|p| p.options(ParseOptions::new().read_cover_art(true)).guess_file_type().ok())
        .and_then(|p| p.read().ok());

    match tagged {
        Some(tf) => {
            let props = tf.properties();
            m.duration_ms = props.duration().as_millis() as i64;
            m.bitrate = props.audio_bitrate().or(props.overall_bitrate()).map(|b| b as i64);
            m.sample_rate = props.sample_rate().map(|v| v as i64);
            m.channels = props.channels().map(|v| v as i64);
            let ft = tf.file_type();
            let lossless = ft == FileType::Mp4 && props.bit_depth().is_some();
            m.codec = kind_name(Some(ft), &ext, lossless);
            if matches!(ft, FileType::Speex | FileType::Ape | FileType::WavPack | FileType::Mpc)
                || (ft == FileType::Opus && !OPUS_PLAYABLE)
                || ext == "m4p"
            {
                m.playable = false;
            }
            if let Some(tag) = tf.primary_tag().or_else(|| tf.first_tag()) {
                fill_from_tag(&mut m, tag);
                // Fall back to any other tag for missing basics (e.g. ID3v1).
                for other in tf.tags() {
                    if m.title.is_none() {
                        m.title = clean(other.title().as_deref());
                    }
                    if m.artist.is_none() {
                        m.artist = clean(other.artist().as_deref());
                    }
                    if m.album.is_none() {
                        m.album = clean(other.album().as_deref());
                    }
                    if m.picture.is_none() {
                        m.picture = best_picture(other);
                    }
                }
            }
        }
        None => {
            m.codec = kind_name(None, &ext, false);
        }
    }

    if m.duration_ms == 0 && m.playable {
        probe_technical(path, &mut m);
    }
    if m.title.is_none() {
        m.title = Some(stem);
    }
    if m.sort_title.is_empty() {
        m.sort_title = crate::db::sort_key(m.title.as_deref().unwrap_or(""));
    }
    if m.sort_artist.is_empty() {
        m.sort_artist = crate::db::sort_key(m.album_artist.as_deref().or(m.artist.as_deref()).unwrap_or("\u{10ffff}"));
    }
    if m.sort_album.is_empty() {
        m.sort_album = crate::db::sort_key(m.album.as_deref().unwrap_or("\u{10ffff}"));
    }
    m
}

/// Fills duration and format details with symphonia for containers lofty
/// can't read (e.g. CAF).
fn probe_technical(path: &Path, m: &mut TrackMeta) {
    use symphonia::core::{formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint};
    let Ok(file) = std::fs::File::open(path) else { return };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(&ext_of(path));
    let Ok(probed) =
        symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
    else {
        m.playable = false;
        return;
    };
    if let Some(t) = probed.format.default_track() {
        let p = &t.codec_params;
        if let (Some(frames), Some(rate)) = (p.n_frames, p.sample_rate) {
            m.duration_ms = (frames * 1000 / rate.max(1) as u64) as i64;
        }
        m.sample_rate = m.sample_rate.or(p.sample_rate.map(|v| v as i64));
        m.channels = m.channels.or(p.channels.map(|c| c.count() as i64));
        if let (Some(bits), Some(rate), Some(ch)) = (p.bits_per_sample, p.sample_rate, p.channels) {
            m.bitrate = m.bitrate.or(Some((bits as i64 * rate as i64 * ch.count() as i64) / 1000));
        }
    }
}

/// Embedded pictures larger than this are ignored (they are almost always
/// mistakes, and decoding them costs a lot of memory).
const MAX_PICTURE_BYTES: usize = 24 * 1024 * 1024;

fn best_picture(tag: &Tag) -> Option<Vec<u8>> {
    let pics = tag.pictures();
    pics.iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pics.first())
        .filter(|p| p.data().len() > 32 && p.data().len() <= MAX_PICTURE_BYTES)
        .map(|p| p.data().to_vec())
}

fn parse_num(s: Option<&str>) -> Option<i64> {
    let s = s?.trim();
    let head: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    head.parse().ok()
}

fn fill_from_tag(m: &mut TrackMeta, tag: &Tag) {
    m.title = clean(tag.title().as_deref());
    m.artist = clean(tag.artist().as_deref());
    m.album = clean(tag.album().as_deref());
    m.genre = clean(tag.genre().as_deref());
    m.comment = clean(tag.comment().as_deref());
    m.album_artist = clean(tag.get_string(&ItemKey::AlbumArtist));
    m.composer = clean(tag.get_string(&ItemKey::Composer));
    m.year = tag
        .year()
        .map(|y| y as i64)
        .or_else(|| parse_num(tag.get_string(&ItemKey::RecordingDate)))
        .or_else(|| parse_num(tag.get_string(&ItemKey::Year)))
        .filter(|y| *y > 0);
    m.track_no = tag.track().map(|v| v as i64);
    m.track_total = tag.track_total().map(|v| v as i64);
    m.disc_no = tag.disk().map(|v| v as i64);
    m.disc_total = tag.disk_total().map(|v| v as i64);
    m.bpm = parse_num(tag.get_string(&ItemKey::IntegerBpm)).or_else(|| parse_num(tag.get_string(&ItemKey::Bpm)));
    m.compilation =
        matches!(tag.get_string(&ItemKey::FlagCompilation).map(str::trim), Some("1") | Some("true") | Some("True"));
    if let Some(s) = clean(tag.get_string(&ItemKey::TrackTitleSortOrder)) {
        m.sort_title = s.to_lowercase();
    }
    if let Some(s) = clean(tag.get_string(&ItemKey::AlbumArtistSortOrder))
        .or_else(|| clean(tag.get_string(&ItemKey::TrackArtistSortOrder)))
    {
        m.sort_artist = s.to_lowercase();
    }
    if let Some(s) = clean(tag.get_string(&ItemKey::AlbumTitleSortOrder)) {
        m.sort_album = s.to_lowercase();
    }
    m.picture = best_picture(tag);
    m.rg_track_gain = parse_gain(tag.get_string(&ItemKey::ReplayGainTrackGain));
    m.rg_track_peak = parse_gain(tag.get_string(&ItemKey::ReplayGainTrackPeak)).filter(|p| *p > 0.0);
    m.rg_album_gain = parse_gain(tag.get_string(&ItemKey::ReplayGainAlbumGain));
    m.rg_album_peak = parse_gain(tag.get_string(&ItemKey::ReplayGainAlbumPeak)).filter(|p| *p > 0.0);
}

/// Parses ReplayGain values such as "-6.54 dB" or "0.988525".
pub fn parse_gain(s: Option<&str>) -> Option<f64> {
    let s = s?.trim();
    let num: String = s.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')).collect();
    num.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() < 100.0)
}

/// Fields edited in Get Info. `None` leaves a field untouched; an empty
/// string or zero clears it.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagEdit {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub composer: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub track_total: Option<i64>,
    pub disc_no: Option<i64>,
    pub disc_total: Option<i64>,
    pub bpm: Option<i64>,
    pub compilation: Option<bool>,
    /// Path to an image to embed as front cover, or "" to remove artwork.
    pub artwork_path: Option<String>,
}

/// Longest text accepted for one tag field (comments may be longer).
const MAX_FIELD_CHARS: usize = 1024;
const MAX_COMMENT_CHARS: usize = 16 * 1024;

impl TagEdit {
    /// Rejects edits the UI should never send: oversized text, numbers
    /// outside what tags can hold.
    pub fn validate(&self) -> Result<(), String> {
        let fields = [&self.title, &self.artist, &self.album_artist, &self.album, &self.composer, &self.genre];
        if fields.iter().any(|f| f.as_ref().is_some_and(|s| s.chars().count() > MAX_FIELD_CHARS)) {
            return Err(format!("Text fields are limited to {MAX_FIELD_CHARS} characters."));
        }
        if self.comment.as_ref().is_some_and(|s| s.chars().count() > MAX_COMMENT_CHARS) {
            return Err(format!("Comments are limited to {MAX_COMMENT_CHARS} characters."));
        }
        let in_range = |v: Option<i64>, max: i64| v.is_none_or(|v| (0..=max).contains(&v));
        if !in_range(self.year, 9999)
            || !in_range(self.track_no, 9999)
            || !in_range(self.track_total, 9999)
            || !in_range(self.disc_no, 999)
            || !in_range(self.disc_total, 999)
            || !in_range(self.bpm, 9999)
        {
            return Err("A number is out of range.".into());
        }
        Ok(())
    }
}

fn set_text(tag: &mut Tag, key: ItemKey, v: &Option<String>) {
    if let Some(v) = v {
        tag.remove_key(&key);
        if !v.trim().is_empty() {
            tag.insert_text(key, v.trim().to_string());
        }
    }
}

/// Checks that a file is a reasonable JPEG/PNG to embed as artwork.
pub fn validate_artwork(path: &Path) -> Result<(), String> {
    load_artwork(path).map(|_| ())
}

/// Reads an artwork file (at most 24 MB) and checks that it is a sane
/// JPEG/PNG. The checked bytes are what gets embedded, so the file can't
/// be swapped between the check and the write.
pub fn load_artwork(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let too_big = || "The image must be a JPEG or PNG file smaller than 24 MB.".to_string();
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !md.is_file() || md.len() > MAX_PICTURE_BYTES as u64 {
        return Err(too_big());
    }
    let mut data = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PICTURE_BYTES as u64 + 1).read_to_end(&mut data))
        .map_err(|e| e.to_string())?;
    if data.len() > MAX_PICTURE_BYTES {
        return Err(too_big());
    }
    let png = data.starts_with(&[0x89, b'P', b'N', b'G']);
    let jpeg = data.starts_with(&[0xFF, 0xD8, 0xFF]);
    if !png && !jpeg {
        return Err("The image must be a JPEG or PNG file.".into());
    }
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&data))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .ok_or_else(|| "That image couldn't be read.".to_string())?;
    if w == 0 || h == 0 || w > 8000 || h > 8000 {
        return Err("The image is too large (maximum 8000 × 8000 pixels).".into());
    }
    Ok(data)
}

pub fn write(path: &Path, e: &TagEdit) -> Result<(), String> {
    let art = match e.artwork_path.as_deref() {
        Some(p) if !p.is_empty() => Some(load_artwork(Path::new(p))?),
        _ => None,
    };
    write_with_art(path, e, art.as_deref())
}

/// Writes `e` to a file. When `e.artwork_path` is set, `art` holds the
/// already-validated image to embed (None with an empty path removes art).
pub fn write_with_art(path: &Path, e: &TagEdit, art: Option<&[u8]>) -> Result<(), String> {
    e.validate()?;
    let mut tf = Probe::open(path)
        .map_err(|e| e.to_string())?
        .guess_file_type()
        .map_err(|e| e.to_string())?
        .read()
        .map_err(|e| format!("Couldn't read tags: {e}"))?;
    let tag_type = tf.primary_tag_type();
    if tf.primary_tag().is_none() {
        tf.insert_tag(Tag::new(tag_type));
    }
    let tag = tf.primary_tag_mut().ok_or("This file type doesn't support tags")?;

    set_text(tag, ItemKey::TrackTitle, &e.title);
    set_text(tag, ItemKey::TrackArtist, &e.artist);
    set_text(tag, ItemKey::AlbumArtist, &e.album_artist);
    set_text(tag, ItemKey::AlbumTitle, &e.album);
    set_text(tag, ItemKey::Composer, &e.composer);
    set_text(tag, ItemKey::Genre, &e.genre);
    set_text(tag, ItemKey::Comment, &e.comment);
    if let Some(y) = e.year {
        tag.remove_year();
        tag.remove_key(&ItemKey::RecordingDate);
        if y > 0 {
            tag.set_year(y as u32);
        }
    }
    let num = |tag: &mut Tag, v: Option<i64>, set: fn(&mut Tag, u32), remove: fn(&mut Tag)| {
        if let Some(v) = v {
            remove(tag);
            if v > 0 {
                set(tag, v as u32);
            }
        }
    };
    num(tag, e.track_no, |t, v| t.set_track(v), |t| t.remove_track());
    num(tag, e.track_total, |t, v| t.set_track_total(v), |t| t.remove_track_total());
    num(tag, e.disc_no, |t, v| t.set_disk(v), |t| t.remove_disk());
    num(tag, e.disc_total, |t, v| t.set_disk_total(v), |t| t.remove_disk_total());
    if let Some(b) = e.bpm {
        tag.remove_key(&ItemKey::IntegerBpm);
        tag.remove_key(&ItemKey::Bpm);
        if b > 0 {
            tag.insert_text(ItemKey::IntegerBpm, b.to_string());
        }
    }
    if let Some(c) = e.compilation {
        tag.remove_key(&ItemKey::FlagCompilation);
        if c {
            tag.insert_text(ItemKey::FlagCompilation, "1".into());
        }
    }
    if e.artwork_path.is_some() {
        tag.remove_picture_type(PictureType::CoverFront);
        if let Some(data) = art {
            let mime = if data.starts_with(&[0x89, b'P', b'N', b'G']) { MimeType::Png } else { MimeType::Jpeg };
            tag.push_picture(Picture::new_unchecked(PictureType::CoverFront, Some(mime), None, data.to_vec()));
        }
    }
    tf.save_to_path(path, WriteOptions::default()).map_err(|e| format!("Couldn't save tags: {e}"))
}

/// The tag flavour a file would be written with, for display.
pub fn tag_kind(path: &Path) -> Option<String> {
    let tf = Probe::open(path).ok()?.guess_file_type().ok()?;
    let ft = tf.file_type()?;
    Some(
        match ft.primary_tag_type() {
            TagType::Id3v2 => "ID3v2",
            TagType::Mp4Ilst => "MP4",
            TagType::VorbisComments => "Vorbis comments",
            TagType::Ape => "APE",
            TagType::RiffInfo => "RIFF INFO",
            TagType::AiffText => "AIFF text",
            _ => "Other",
        }
        .to_string(),
    )
}
