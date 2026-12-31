// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Profiles on the disk, one file for each audio checksum. Why by the checksum: a recording that was renamed or moved
//! keeps its profile, and a copy does not need a new one.

use crate::report::Profile;
use std::path::{Path, PathBuf};

/// The characters of a checksum.
const CHECKSUM_LENGTH: usize = 64;

/// Gives the folder of the stored profiles of the Tap whose log is at `log`: WBS_AUDIO_PROFILE_DIR, else `audio-profiles`
/// beside the log. Why here: the program that measures and the players that read must mean the same folder.
pub fn profile_folder(log: &Path) -> PathBuf {
    std::env::var_os("WBS_AUDIO_PROFILE_DIR").filter(|folder| !folder.is_empty()).map_or_else(|| log.with_file_name("audio-profiles"), PathBuf::from)
}

/// Gives the file of the profile for `audio_sha256` in `folder`.
fn file_of(folder: &Path, audio_sha256: &str) -> Result<PathBuf, String> {
    if audio_sha256.len() == CHECKSUM_LENGTH && audio_sha256.bytes().all(|letter| letter.is_ascii_hexdigit()) {
        Ok(folder.join(format!("{}.json", audio_sha256.to_ascii_lowercase())))
    } else {
        Err("not an audio checksum".into())
    }
}

/// Writes `profile` in `folder` in place of an older one for the same audio, and gives its path. It
/// makes the folder when it is not there.
pub fn store_profile(folder: &Path, profile: &Profile) -> Result<PathBuf, String> {
    let path = file_of(folder, &profile.audio_sha256)?;
    let fail = |error: std::io::Error| format!("{}: {error}", path.display());
    let text = serde_json::to_string_pretty(profile).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(folder).map_err(fail)?;
    // Written beside it and renamed, so that a reader never sees half a profile.
    let unfinished = path.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&unfinished, text).and_then(|()| std::fs::rename(&unfinished, &path)).map_err(fail)?;
    Ok(path)
}

/// Reads the profile for `audio_sha256` in `folder`. None: there is none. `Profile::is_current` tells if it is from
/// this version of the engine.
pub fn read_profile(folder: &Path, audio_sha256: &str) -> Result<Option<Profile>, String> {
    let path = file_of(folder, audio_sha256)?;
    match std::fs::read_to_string(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|error| format!("{}: {error}", path.display())),
    }
}
