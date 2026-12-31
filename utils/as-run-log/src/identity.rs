// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which recording a file of a player is: the UUID (Universally Unique Identifier) in it, and else its checksum.
//!
//! A file that changed since the player loaded it is not identified: its UUID or checksum could be that of another
//! sound than the one that was on air. A file is opened for reading only.

use crate::entry::Identity;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use wbs_as_run::{Note, Stamp};
use wbs_asset_ledger::Wave;

const CHANGED: &str = "the file changed after the player loaded it";
/// The size of one read of a file that is no WAVE file.
const READ_SIZE: usize = 1 << 20;

/// A file, as it was when the player had it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KnownFile {
    pub path: PathBuf,
    pub stamp: Stamp,
}

/// What is known at once, without reading the audio.
pub(crate) enum Look {
    Known(Identity),
    /// Only its checksum can tell.
    NeedsChecksum(KnownFile),
}

fn stamp_of(path: &Path) -> std::io::Result<Stamp> {
    let facts = std::fs::metadata(path)?;
    if !facts.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "not a file"));
    }
    Ok((facts.len(), facts.modified().ok()))
}

/// Gives the reason in words without a path: the entry is read by other computers.
fn reason_of(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "no such file in the library".into(),
        kind => format!("the file cannot be read: {kind}"),
    }
}

/// Looks at the file of `note` in the library `folder`.
pub(crate) fn look(note: &Note, folder: Option<PathBuf>) -> Look {
    let item = Path::new(note.item.as_str());
    let is_inside = !note.item.is_cut() && item.components().count() > 0 && item.components().all(|part| matches!(part, Component::Normal(_)));
    let Some(path) = folder.filter(|_| is_inside).map(|folder| folder.join(item)) else { return Look::Known(Identity::unknown("the name is not that of a file in the library")) };
    let stamp = match stamp_of(&path) {
        Ok(stamp) => stamp,
        Err(error) => return Look::Known(Identity::unknown(reason_of(&error))),
    };
    let is_changed = match note.stamp {
        Some(loaded) => loaded != stamp,
        // The player does not say what it loaded: at least it did not change since the start.
        None => stamp.1.is_some_and(|changed| changed > UNIX_EPOCH + Duration::from_nanos(note.started)),
    };
    if is_changed {
        return Look::Known(Identity::unknown(CHANGED));
    }
    match Wave::open(&path) {
        Ok(Wave { asset: Some(asset), .. }) if !asset.is_nil() => Look::Known(Identity { asset: Some(asset), ..Identity::default() }),
        _ => Look::NeedsChecksum(KnownFile { path, stamp }),
    }
}

/// Reads the whole file. None: `after_each` stopped it.
fn file_checksum(path: &Path, mut after_each: impl FnMut(u64) -> bool) -> std::io::Result<Option<String>> {
    let (mut file, mut hash, mut bytes) = (std::fs::File::open(path)?, Sha256::new(), vec![0u8; READ_SIZE]);
    loop {
        let count = match file.read(&mut bytes) {
            Ok(0) => return Ok(Some(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())),
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hash.update(&bytes[..count]);
        if !after_each(count as u64) {
            return Ok(None);
        }
    }
}

/// Reads the file and gives its checksum. `after_each` hears how many bytes each read gave, and gives false to stop. None: it
/// was stopped.
pub(crate) fn checksum(file: &KnownFile, after_each: impl FnMut(u64) -> bool) -> Option<Identity> {
    let read = match Wave::open(&file.path) {
        Ok(mut wave) => wave.checksum(after_each).map(|hash| hash.map(|hash| Identity { audio_sha256: Some(hash), ..Identity::default() })),
        Err(_) => file_checksum(&file.path, after_each).map(|hash| hash.map(|hash| Identity { file_sha256: Some(hash), ..Identity::default() })),
    };
    match read {
        Ok(None) => None,
        Ok(Some(_)) if stamp_of(&file.path).ok() != Some(file.stamp) => Some(Identity::unknown(CHANGED)),
        Ok(Some(identity)) => Some(identity),
        Err(error) => Some(Identity::unknown(reason_of(&error))),
    }
}
