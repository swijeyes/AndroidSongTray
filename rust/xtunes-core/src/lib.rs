// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! SongTray library core, shared by the desktop app and the Android app:
//! the SQLite library, the scanner and artwork cache, and playlists.

pub mod db;
pub mod playlists;
pub mod podcasts;
pub mod scanner;
pub mod settings;
