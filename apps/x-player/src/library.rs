// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The media folder of the player and what is saved between runs (avplayer.json beside the Tap log).
//!
//! Why a separate file: the disk is one job. Only a file that the folder's scan found can be added to the playlist, so
//! no request can name a file elsewhere on the computer.
//!
//! Used by: player.rs.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
}

impl Default for Settings {
    fn default() -> Self {
        Settings { playlist: Vec::new(), auto: true, loop_file: false, repeat: false, match_loudness: true, format: crate::timeline::FORMATS[0].name.into(), loop_player_file: String::new() }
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
                files.extend(path.strip_prefix(root).ok().and_then(|relative| relative.to_str()).map(String::from));
            }
        }
    }
    files.sort_by_key(|name| name.to_lowercase());
    files.truncate(MOST_FILES);
    files
}

fn settings_path() -> PathBuf {
    wbs_log::log_path().with_file_name(SETTINGS_FILE)
}

/// Reads the saved settings; a missing or bad file gives the defaults.
pub fn load() -> Settings {
    std::fs::read_to_string(settings_path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Writes the settings; a write error is logged.
pub fn save(settings: &Settings) {
    let Ok(text) = serde_json::to_string(settings) else { return };
    if let Err(error) = std::fs::write(settings_path(), text) {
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
}
