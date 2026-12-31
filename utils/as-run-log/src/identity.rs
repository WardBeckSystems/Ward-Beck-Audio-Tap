// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which recording a file of a player is: the UUID (Universally Unique Identifier) in it, and else its checksum.
//!
//! A file that changed since the player loaded it is not identified: its UUID or checksum could be that of another
//! sound than the one that was on air. A file is opened for reading only.
//!
//! A player that follows its files (`wbs_asset_address`) can name one in two more ways. A file that was found outside the
//! library has its whole path; it counts only when it has a UUID, and the log keeps its name without the folders. A file that
//! is not found has its address, which is the UUID.

use crate::entry::Identity;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use uuid::Uuid;
use wbs_as_run::{Note, Stamp};
use wbs_asset_address::{identity_of, Address};
use wbs_asset_ledger::Wave;

const CHANGED: &str = "the file changed after the player loaded it";
const NOT_IN_THE_LIBRARY: &str = "the name is not that of a file in the library";
/// The name of a file outside the library whose path is longer than a note holds: the end, with the name, is cut off.
const NAME_IS_CUT: &str = "a file outside the library";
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

/// Gives the name of the file of `note` as the log keeps it: never a whole path.
pub(crate) fn name_of(note: &Note) -> &str {
    let item = note.item.as_str();
    if !Path::new(item).is_absolute() {
        return item;
    }
    Path::new(item).file_name().and_then(|name| name.to_str()).filter(|_| !note.item.is_cut()).unwrap_or(NAME_IS_CUT)
}

fn uuid_of(address: &Address) -> Option<Uuid> {
    address.uuid().parse().ok()
}

fn known(asset: Uuid) -> Look {
    Look::Known(Identity { asset: Some(asset), ..Identity::default() })
}

/// Looks at the file of `note` in the library `folder`.
pub(crate) fn look(note: &Note, folder: Option<PathBuf>) -> Look {
    if let Some(asset) = Address::parse(note.item.as_str()).as_ref().and_then(uuid_of) {
        return known(asset);
    }
    let item = Path::new(note.item.as_str());
    let is_outside = item.is_absolute();
    let is_inside = item.components().count() > 0 && item.components().all(|part| matches!(part, Component::Normal(_)));
    let Some(path) = folder.filter(|_| (is_inside || is_outside) && !note.item.is_cut()).map(|folder| folder.join(item)) else {
        return Look::Known(Identity::unknown(NOT_IN_THE_LIBRARY));
    };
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
    // By the same rule as the players, so that a file has one identity before and after it moved.
    let asset = identity_of(&path).as_ref().and_then(|identity| uuid_of(&identity.address)).or_else(|| Wave::open(&path).ok()?.asset);
    match asset.filter(|asset| !asset.is_nil()) {
        Some(asset) => known(asset),
        None if is_outside => Look::Known(Identity::unknown(NOT_IN_THE_LIBRARY)),
        None => Look::NeedsChecksum(KnownFile { path, stamp }),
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
