// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The media folder of the player and what is saved between runs (avplayer.json beside the Tap log).
//!
//! Why a separate file: the disk is one job. Only a file that the folder's scan found can be added to the playlist, so
//! no request can name a file elsewhere on the computer.
//!
//! A file is saved with its path from the folder, with `/` on every system, and its address beside it (`assets`,
//! WardBeckSystems/WBSps.ca-Site-building-tools#149). So it is found again after a move, and the same list opens on another
//! computer. An older Tap reads the paths and does not see the addresses.
//!
//! Used by: player.rs.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use wbs_asset_address::{replace_file, References};

/// The file extensions that the folder lists.
const EXTENSIONS: [&str; 15] = ["mp4", "m4v", "mov", "mkv", "webm", "avi", "mpg", "mpeg", "ts", "mxf", "wav", "flac", "mp3", "m4a", "ogg"];
/// The most files that are listed.
const MOST_FILES: usize = 1000;
/// The folders under the media folder that are looked into.
const DEPTH: usize = 2;
/// The name of the saved settings.
const SETTINGS_FILE: &str = "avplayer.json";

/// What is saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub playlist: Vec<String>,
    /// The next file follows the one on air.
    pub auto: bool,
    /// The file on air starts again at its end.
    #[serde(rename = "loop")]
    pub loop_file: bool,
    /// The playlist starts again after its last file.
    pub repeat: bool,
    #[serde(rename = "match")]
    pub match_loudness: bool,
    pub format: String,
    /// The file of the loop player.
    pub loop_player_file: String,
    /// The addresses of the files of the playlist, then of the file of the loop player. Only in the saved file.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub assets: Value,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { playlist: Vec::new(), auto: true, loop_file: false, repeat: false, match_loudness: true, format: crate::timeline::FORMATS[0].name.into(), loop_player_file: String::new(), assets: Value::Null }
    }
}

/// The media folder: WBS_AVPLAYER_DIR, else Videos/Playout in the user's home.
pub fn folder() -> PathBuf {
    match std::env::var("WBS_AVPLAYER_DIR") {
        Ok(chosen) if !chosen.trim().is_empty() => PathBuf::from(chosen),
        _ => PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default()).join("Videos").join("Playout"),
    }
}

/// The media files of `root`, their paths from it, in order of name.
pub fn scan(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![(root.to_path_buf(), 0)];
    while let Some((current, depth)) = folders.pop() {
        for entry in std::fs::read_dir(&current).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < DEPTH {
                    folders.push((path, depth + 1));
                }
            } else if path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())) {
                files.extend(path.strip_prefix(root).ok().and_then(track_of));
            }
        }
    }
    files.sort_by_key(|name| name.to_lowercase());
    files.truncate(MOST_FILES);
    files
}

/// Gives a path from the media folder as the lists have it: with `/` between the folders. None: it is not Unicode text.
fn track_of(relative: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = relative.components().map(|part| part.as_os_str().to_str()).collect();
    parts.map(|parts| parts.join("/"))
}

fn settings_path() -> PathBuf {
    wbs_log::log_path().with_file_name(SETTINGS_FILE)
}

/// Reads the saved settings; a missing or bad file gives the defaults. The addresses of a list that has none are saved at once.
pub fn load(root: &Path, library: &[String]) -> (Settings, References) {
    let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
    let (settings, references, has_new_addresses) = read(&text, root, library);
    if has_new_addresses {
        save(&settings, &references);
    }
    (settings, references)
}

/// Reads the settings in `text`: the files of the lists become tracks (`wbs_asset_address`). True: the list had no addresses.
fn read(text: &str, root: &Path, library: &[String]) -> (Settings, References, bool) {
    let mut settings: Settings = serde_json::from_str(text).unwrap_or_default();
    let mut paths = std::mem::take(&mut settings.playlist);
    paths.push(std::mem::take(&mut settings.loop_player_file));
    for path in &mut paths {
        // A list that an older Tap saved on Windows.
        let other = path.replace('\\', "/");
        if !library.contains(path) && library.contains(&other) {
            *path = other;
        }
    }
    let mut references = References::default();
    let mut tracks = references.load(root, &paths, &settings.assets, library.iter().map(String::as_str));
    let has_new_addresses = settings.assets.is_null() && !references.saved(&tracks).1.is_null();
    settings.assets = Value::Null;
    settings.loop_player_file = tracks.pop().unwrap_or_default();
    settings.playlist = tracks;
    (settings, references, has_new_addresses)
}

/// The text of the saved file.
fn text_of(settings: &Settings, references: &References) -> Result<String, String> {
    let mut tracks = settings.playlist.clone();
    tracks.push(settings.loop_player_file.clone());
    let (mut paths, assets) = references.saved(&tracks);
    let loop_player_file = paths.pop().unwrap_or_default();
    serde_json::to_string(&Settings { playlist: paths, loop_player_file, assets, ..settings.clone() }).map_err(|error| error.to_string())
}

/// Writes the settings; a write error is logged.
pub fn save(settings: &Settings, references: &References) {
    if let Err(error) = text_of(settings, references).and_then(|text| replace_file(&settings_path(), &text)) {
        wbs_log::warn("avplayer", &format!("settings not saved: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_files_are_listed_by_name() {
        let root = std::env::temp_dir().join(format!("wbs-player-library-{}", std::process::id()));
        std::fs::create_dir_all(root.join("b")).expect("folder");
        for name in ["z.MP4", "a.wav", "b/c.mov", "notes.txt"] {
            std::fs::write(root.join(name), b"").expect("file");
        }
        assert_eq!(scan(&root), ["a.wav", "b/c.mov", "z.MP4"]);
        std::fs::remove_dir_all(&root).expect("removed");
    }

    /// What an older Tap reads of the file: its settings had no addresses.
    #[derive(Deserialize)]
    struct OlderSettings {
        playlist: Vec<String>,
        loop_player_file: String,
    }

    fn wave(uuid: &str) -> Vec<u8> {
        let ixml = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID></BWFXML> ");
        [&b"RIFF\0\0\0\0WAVEiXML"[..], &(ixml.len() as u32 / 2 * 2).to_le_bytes(), ixml.as_bytes()].concat()
    }

    #[test]
    fn a_saved_list_follows_its_files_and_loads_in_an_older_tap() {
        const TAKE: &str = "019b7212-0000-7000-8000-000000000001";
        let root = std::env::temp_dir().join(format!("wbs-player-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Night")).expect("folder");
        std::fs::write(root.join("Night/take.wav"), wave(TAKE)).expect("file");
        std::fs::write(root.join("film.mp4"), b"").expect("file");
        // A list from before the addresses, saved on Windows.
        let old = r#"{"playlist": ["film.mp4", "Night\\take.wav", "gone.mov"], "auto": false, "loop_player_file": "Night\\take.wav"}"#;
        let (settings, references, has_new_addresses) = read(old, &root, &scan(&root));
        assert_eq!((settings.playlist.clone(), settings.auto, has_new_addresses), (["film.mp4", "Night/take.wav", "gone.mov"].map(String::from).to_vec(), false, true));
        let text = text_of(&settings, &references).expect("text");
        let older: OlderSettings = serde_json::from_str(&text).expect("an older Tap reads it");
        assert_eq!((older.playlist, older.loop_player_file.as_str()), (settings.playlist, "Night/take.wav"));
        // The file moves, in the same folder or on another computer.
        std::fs::rename(root.join("Night/take.wav"), root.join("new.wav")).expect("moved");
        let (settings, _, has_new_addresses) = read(&text, &root, &scan(&root));
        assert_eq!((settings.playlist[1].as_str(), settings.loop_player_file.as_str(), has_new_addresses), ("new.wav", "new.wav", false));
        // It is away, and another file has its place: the list keeps what it means.
        std::fs::remove_file(root.join("new.wav")).expect("removed");
        std::fs::write(root.join("Night/take.wav"), b"another one").expect("file");
        let (settings, references, _) = read(&text, &root, &scan(&root));
        assert!(references.problem(&settings.playlist[1]).expect("not found").contains("another one: pick it again"));
        assert_eq!(text_of(&settings, &references).expect("text"), text);
        assert_eq!(read("{ damaged", &root, &[]).0, Settings::default());
        std::fs::remove_dir_all(&root).expect("removed");
    }
}
