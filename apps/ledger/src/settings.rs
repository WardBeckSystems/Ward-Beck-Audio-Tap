// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the scrubber and of the notes: settings.json in the folder of the ledger.

use crate::{folder, refused};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;
use wbs_asset_ledger::{Error, Result};

/// What a person can set. The interval and the speed are defaults that the owner has not confirmed
/// (WardBeckSystems/WBSps.ca-Site-building-tools#154).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// False: the scrubber runs only when it is asked.
    pub scrub: bool,
    /// How many days the audio of a file is not read again.
    pub interval_days: u32,
    /// The most that is read in one second. 0: no limit.
    pub megabytes_per_second: u32,
    /// Where the recordings are. None: the folders of SPROCKETS.
    pub folders: Option<Vec<PathBuf>>,
    /// Where the latest hash is noted after each pass. It belongs on another disk or computer. None: nowhere.
    pub notes_folder: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { scrub: true, interval_days: 30, megabytes_per_second: 20, folders: None, notes_folder: None }
    }
}

impl Settings {
    pub fn scrubber(&self) -> wbs_asset_ledger::Settings {
        wbs_asset_ledger::Settings { interval: Duration::from_secs(u64::from(self.interval_days) * 86_400), bytes_per_second: u64::from(self.megabytes_per_second) * 1_000_000 }
    }

    /// Gives the folders that are searched.
    pub fn searched(&self) -> Vec<PathBuf> {
        self.folders.clone().unwrap_or_else(recording_folders)
    }

    fn check(&self) -> Result<()> {
        if self.interval_days == 0 {
            return Err(refused("interval_days is 1 or more. To read every file now: {\"action\": \"scrub\", \"all\": true}"));
        }
        let folders = self.folders.iter().flatten().chain(&self.notes_folder);
        match folders.into_iter().find(|folder| !folder.is_absolute()) {
            Some(folder) => Err(refused(format!("{:?} is not a whole path", folder.display().to_string()))),
            None => Ok(()),
        }
    }
}

fn file() -> PathBuf {
    folder().join("settings.json")
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Storage(format!("{}: {error}", file().display()))
}

/// Reads the settings. No file: the defaults. A damaged one is told and not replaced.
pub fn read() -> Result<Settings> {
    match std::fs::read_to_string(file()) {
        Ok(text) => serde_json::from_str(&text).map_err(failed),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(failed(error)),
    }
}

/// Puts `fields` over the settings and keeps them. Gives the new ones.
pub fn change(fields: Map<String, Value>) -> Result<Settings> {
    let mut all = json!(read()?);
    if let Some(settings) = all.as_object_mut() {
        settings.extend(fields);
    }
    let new: Settings = serde_json::from_value(all).map_err(|error| refused(error.to_string()))?;
    new.check()?;
    std::fs::create_dir_all(folder()).map_err(failed)?;
    let beside = file().with_extension("json.new");
    std::fs::write(&beside, serde_json::to_string_pretty(&new).map_err(failed)?).and_then(|()| std::fs::rename(&beside, file())).map_err(failed)?;
    Ok(new)
}

/// Gives the folders of SPROCKETS: the one of its settings (sprockets.json beside the log), the recent ones, and the default.
///
/// Why its file: a plugin does not depend on another one. When the catalogue has the list of the recordings
/// (WardBeckSystems/WBSps.ca-Site-building-tools#140), this goes.
fn recording_folders() -> Vec<PathBuf> {
    let saved: Value = std::fs::read_to_string(wbs_log::log_path().with_file_name("sprockets.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let recent = saved["recent"].as_array().into_iter().flatten();
    let named = std::iter::once(&saved["folder"]).chain(recent).filter_map(Value::as_str).filter(|text| !text.is_empty()).map(PathBuf::from);
    // The tests never look at the recordings of the user.
    let home = ["HOME", "USERPROFILE"].into_iter().find_map(std::env::var_os).filter(|_| !cfg!(test));
    let mut folders = Vec::new();
    for folder in named.chain(home.map(|home| PathBuf::from(home).join("Recordings").join("WBS Sprockets"))) {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}
