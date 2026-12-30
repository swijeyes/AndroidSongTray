// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Album-art disk cache.
//!
//! Art is keyed by a hash of the original image bytes. A 600 px master is
//! written when art is first seen; smaller thumbnails (64/128/256 px) are
//! generated lazily on request and cached beside it.

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::DynamicImage;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const MASTER: u32 = 600;
const SIZES: &[u32] = &[64, 128, 256, MASTER];

pub struct ArtCache {
    pub dir: PathBuf,
    known: Mutex<HashSet<String>>,
    folder_art: Mutex<HashMap<PathBuf, Option<String>>>,
}

/// Decodes an image with limits, so a malicious or broken picture can't
/// exhaust memory (decompression bombs, absurd dimensions).
fn decode_limited(data: &[u8]) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

/// Folder images larger than this are skipped.
const MAX_FOLDER_ART_BYTES: u64 = 24 * 1024 * 1024;

pub fn hash_bytes(data: &[u8]) -> String {
    blake3::hash(data).to_hex()[..24].to_string()
}

fn save_jpeg(img: &DynamicImage, path: &Path) -> Option<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    // Unique temp name: several scanner threads may store the same art at once.
    let tmp = path.with_extension(format!("{}.tmp", rand::random::<u64>()));
    let file = std::fs::File::create(&tmp).ok()?;
    let mut w = std::io::BufWriter::new(file);
    JpegEncoder::new_with_quality(&mut w, 88).encode_image(&img.to_rgb8()).ok()?;
    drop(w);
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return path.exists().then_some(());
    }
    Some(())
}

impl ArtCache {
    pub fn new(dir: PathBuf) -> ArtCache {
        let _ = std::fs::create_dir_all(dir.join(MASTER.to_string()));
        ArtCache { dir, known: Mutex::new(HashSet::new()), folder_art: Mutex::new(HashMap::new()) }
    }

    fn path(&self, hash: &str, size: u32) -> PathBuf {
        self.dir.join(size.to_string()).join(format!("{hash}.jpg"))
    }

    /// Stores image bytes and returns their hash, or None if undecodable.
    pub fn store(&self, data: &[u8]) -> Option<String> {
        let hash = hash_bytes(data);
        if self.known.lock().contains(&hash) {
            return Some(hash);
        }
        let master = self.path(&hash, MASTER);
        if !master.exists() {
            let img = decode_limited(data)?;
            let img = if img.width() > MASTER || img.height() > MASTER {
                img.resize(MASTER, MASTER, FilterType::CatmullRom)
            } else {
                img
            };
            save_jpeg(&img, &master)?;
        }
        self.known.lock().insert(hash.clone());
        Some(hash)
    }

    /// Looks for cover.jpg / folder.jpg / front.* next to a track (cached per folder).
    pub fn folder_art(&self, track: &Path) -> Option<String> {
        let dir = track.parent()?.to_path_buf();
        if let Some(v) = self.folder_art.lock().get(&dir) {
            return v.clone();
        }
        let found = std::fs::read_dir(&dir).ok().and_then(|rd| {
            let mut best: Option<(u8, PathBuf)> = None;
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
                let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
                if !matches!(ext, "jpg" | "jpeg" | "png") {
                    continue;
                }
                let rank = match stem {
                    "cover" => 0,
                    "folder" => 1,
                    "front" => 2,
                    "albumart" | "album" => 3,
                    s if s.starts_with("albumart") => 4,
                    _ => continue,
                };
                if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
                    best = Some((rank, p));
                }
            }
            best
        });
        let hash = found
            .filter(|(_, p)| std::fs::metadata(p).map(|m| m.len() <= MAX_FOLDER_ART_BYTES).unwrap_or(false))
            .and_then(|(_, p)| std::fs::read(p).ok())
            .and_then(|d| self.store(&d));
        self.folder_art.lock().insert(dir, hash.clone());
        hash
    }

    pub fn reset_folder_cache(&self) {
        self.folder_art.lock().clear();
    }

    /// JPEG bytes for `hash` at roughly `size` px, generating the thumbnail if needed.
    pub fn thumb(&self, hash: &str, size: u32) -> Option<Vec<u8>> {
        if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let size = SIZES.iter().copied().find(|s| *s >= size).unwrap_or(MASTER);
        let p = self.path(hash, size);
        if let Ok(b) = std::fs::read(&p) {
            return Some(b);
        }
        let master = std::fs::read(self.path(hash, MASTER)).ok()?;
        if size == MASTER {
            return Some(master);
        }
        let img = decode_limited(&master)?.resize(size, size, FilterType::Triangle);
        save_jpeg(&img, &p)?;
        std::fs::read(&p).ok()
    }

    /// The cached JPEG file for `hash` at roughly `size` px, generating it if needed.
    pub fn thumb_path(&self, hash: &str, size: u32) -> Option<PathBuf> {
        if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let size = SIZES.iter().copied().find(|s| *s >= size).unwrap_or(MASTER);
        let p = self.path(hash, size);
        if p.exists() {
            return Some(p);
        }
        self.thumb(hash, size)?;
        p.exists().then_some(p)
    }

    /// Deletes generated thumbnails so they are rebuilt from masters.
    pub fn clear_thumbs(&self) {
        for s in SIZES.iter().filter(|s| **s != MASTER) {
            let _ = std::fs::remove_dir_all(self.dir.join(s.to_string()));
        }
    }
}
