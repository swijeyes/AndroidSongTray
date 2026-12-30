<p align="center">
  <img src="assets/songtray-icon.png" alt="SongTray icon" width="128" />
</p>

# SongTray for Android

A fast music player for Android phones that scans your music folder, keeps the library up to date by itself and supports playback in Android Auto.

<p align="center">
  <img src="assets/songtray-android-collage.png" alt="SongTray for Android screenshots: Songs, Now Playing, Albums, Playlists, Settings and Equalizer" width="840" />
</p>

## What it does

- **Playback** (Media3 ExoPlayer):
  - gapless playback;
  - ReplayGain (track, album or automatic, with pre-amp and peak limiting), switched exactly at track boundaries;
  - the desktop's 10-band EQ and its 22 presets;
  - Party Mix, smart playlists, play counts and resume.
- **Library:** scans `/storage/emulated/0/Music` (and any other folders added in Settings). It reads tags and artwork with the same Rust scanner as the desktop app.
- **Stays current:**
  - a quick scan at start that re-lists only folders whose modification time changed;
  - MediaStore change notifications, which re-read changed files and pick up additions and deletions;
  - a daily quick scan and a weekly full scan while charging.
- **Fast:**
  - SQLite with FTS5 search;
  - the phone UI fetches one id list, then only the rows on screen;
  - the car's browse tree is answered from the database without touching files.
- **Playlists from VLC:**
  - imports VLC's playlist files (.xspf, .m3u, .m3u8, .pls), from Settings → Import Files… or Add Playlist Folder…;
  - playlist files found in the music folders are imported on every scan (you can turn this off);
  - songs are matched by path, or by their folder and file names, so playlists saved by VLC on a Mac or PC work;
  - imported playlists go in an "Imported" folder and follow later edits to their files;
  - a playlist you delete isn't brought back;
  - VLC for Android keeps its own playlists private and can't export them, so they can't be imported.
- **Supports Android Auto:**
  - Home, Artists, Albums and Playlists tabs, with no list longer than 20 rows: long lists are split into ranges ("A", "Ra–Rd") so they stay within the in-car list limit;
  - "Pin to car" for albums, artists or playlists;
  - search;
  - voice ("Play Kind of Blue on SongTray"), with forgiving matching;
  - shuffle, repeat, rating and Party Mix buttons.

## Layout

```
app/                    Android app (Kotlin, Compose, Media3)
  playback/             PlaybackService, Android Auto callback, ReplayGain + EQ
  ui/                   phone screens
rust/xtunes-android/    UniFFI bridge to the core + Android Auto browse tree (tree.rs)
rust/xtunes-core/       shared library core (db, scanner, playlists)
scripts/install-phone.sh         build + install on the phone
```

## Build

Requirements:
- JDK 21 (`brew install openjdk@21`);
- the Android SDK (platform 37, build-tools 36, NDK 29.0.14206865) at the path given in `local.properties`;
- Rust with the `aarch64-linux-android` target;
- `cargo-ndk`.

```sh
export JAVA_HOME=/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home
./gradlew :app:assembleDebug      # also builds the Rust core and generates the Kotlin bindings
./gradlew :app:assembleRelease    # minified, ~10 MB
```

## Release APK

`release/SongTray-1.4.0.apk` (with a `.sha256` file) is the signed release build. To install it without the script, run `adb install -r release/SongTray-1.4.0.apk`, or copy it to the phone and open it.

To sign your own release builds, create a `keystore.properties` file in the project root (or `~/.android/xtunes-keystore.properties`) with `storeFile`, `storePassword`, `keyAlias` and `keyPassword`. Without it, `assembleRelease` falls back to the debug signing key.

## Security

- Only this app and apps that are part of the system can connect to the media service or read album art. These include Android Auto, System UI, the Assistant and Bluetooth. Other installed apps are refused, so they can't read the library, control playback or change ratings (`Callers.kt`).
- The app has no internet permission and blocks backup and device-to-device transfer.
- Input from controllers is bounded: page sizes, queue length (1000) and search or voice text (200 characters). A fuzz test feeds hostile browse ids to every entry point.
- Playlist files are capped at 8 MB and 50,000 entries. The XSPF reader never expands entities, and streams (`http://…`) are skipped.
- `cargo audit` reports no known vulnerabilities.

## Install on the phone

1. On the Pixel, go to **Settings → About phone** and tap **Build number** 7 times.
2. Go to **Settings → System → Developer options** and turn on **USB debugging**.
3. Plug the phone into the Mac and accept the "Allow USB debugging?" prompt.
4. Run `scripts/install-phone.sh`.

You can use **Wireless debugging** instead of a cable: run `adb pair <ip:port>` and then `adb connect <ip:port>`.

To copy music by cable, set the phone's USB mode to **File transfer** and use **OpenMTP** (installed in /Applications). Or run `adb push <folder> /sdcard/Music/`.

### Android Auto

Android Auto only lists sideloaded media apps when **Unknown sources** is on:
1. In Android Auto's settings, tap the version number 10 times.
2. Open the ⋮ menu, choose **Developer settings** and turn on **Unknown sources**.

To test without a car, run the Desktop Head Unit at `$ANDROID_HOME/extras/google/auto/desktop-head-unit`.

## Tests

```sh
(cd rust/xtunes-core && cargo test)               # core: scanner, quick scan, buckets, name matching
(cd rust/xtunes-android && cargo test --release)   # browse tree, voice requests, cap on every list
./gradlew :app:testDebugUnitTest                   # ReplayGain and EQ ports
./gradlew :app:connectedDebugAndroidTest           # on a device: browse the service like Android Auto
```

## License

SongTray for Android is licensed under the **GNU Affero General Public License v3.0** (`AGPL-3.0-only`). See [LICENSE](LICENSE) for the full license text.

Copyright © 2026 Sanjeeva Wijeyesakere.
