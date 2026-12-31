// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the as-run log: settings.json in its folder.

use crate::{folder, refused};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use wbs_as_run_log::{Outlet, TOLERANCE_SECONDS};
use wbs_asset_ledger::{Error, Result};
use wbs_broadcast_log::ClockTime;

/// What a person can set. The owner has not confirmed the defaults (WardBeckSystems/WBSps.ca-Site-building-tools#169).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// The local time at which the broadcast day starts, such as `05:00:00`. None: at midnight.
    pub day_start: Option<ClockTime>,
    /// An item belongs to a planned line when it started at most this long before or after its time.
    pub tolerance_seconds: u32,
    /// Which service each output is: `{"wbs-carts-pl400-1": {"service": "…", "channel": "…"}}`. An output that is not here is
    /// no publication.
    pub outputs: BTreeMap<String, Outlet>,
    /// Where the latest hash is noted. It belongs on another disk or computer. None: nowhere.
    pub notes_folder: Option<PathBuf>,
    /// The label of the scheme of the house numbers in the asset catalogue, such as `house number`. A line of a day log
    /// then finds its recording only by an identifier of that scheme. None: by an identifier of any scheme.
    pub house_number_scheme: Option<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { day_start: None, tolerance_seconds: TOLERANCE_SECONDS, outputs: BTreeMap::new(), notes_folder: None, house_number_scheme: None }
    }
}

impl Settings {
    fn check(&self) -> Result<()> {
        if self.day_start.is_some_and(|start| start.seconds() >= 86_400) {
            return Err(refused("day_start is before 24:00:00"));
        }
        if self.tolerance_seconds > 86_400 {
            return Err(refused("tolerance_seconds is at most one day"));
        }
        if self.outputs.iter().any(|(output, outlet)| output.trim().is_empty() || outlet.service.trim().is_empty() || outlet.channel.as_ref().is_some_and(|channel| channel.trim().is_empty())) {
            return Err(refused("each output has a name and a service, and a channel is not empty"));
        }
        if self.house_number_scheme.as_ref().is_some_and(|scheme| scheme.trim().is_empty()) {
            return Err(refused("house_number_scheme is a label, or null"));
        }
        match self.notes_folder.as_ref().filter(|folder| !folder.is_absolute()) {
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
    let new: Settings = serde_json::from_value(all).map_err(refused)?;
    new.check()?;
    std::fs::create_dir_all(folder()).map_err(failed)?;
    let beside = file().with_extension("json.new");
    std::fs::write(&beside, serde_json::to_string_pretty(&new).map_err(failed)?).and_then(|()| std::fs::rename(&beside, file())).map_err(failed)?;
    Ok(new)
}
