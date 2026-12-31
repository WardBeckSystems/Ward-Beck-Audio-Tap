// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The entries of the asset ledger: what happened to an asset, and what did it.
//!
//! No field takes free text, so no name of a person can come into the ledger: not in a note, not in a path (the home folder
//! has the name of its owner). A person is told as `person`. A place is told as a hash of its path (`place_of`).

use crate::chain::{Chain, Found, Head};
use crate::error::{Error, Result};
use crate::line::{hash_of, is_hash};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use uuid::Uuid;

/// The longest name of a program, and the longest code.
const LONGEST_WORD: usize = 64;
/// The characters of a place.
const PLACE_LENGTH: usize = 16;

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Made,
    /// A file came from outside into a store of the Tap; `code` says how it went: `imported` or `quarantined`.
    Ingested,
    /// The file was closed and has its checksum.
    Sealed,
    Copied,
    Exported,
    /// The audio or the whole metadata of the asset was given to somebody; `code` says as what.
    Accessed,
    /// The audio was read again; `outcome` says what was found.
    Checked,
    /// Something of the asset was changed on purpose.
    Changed,
    Moved,
    Deleted,
    /// A check said no, and it was done all the same; `code` names the check.
    Override,
}

/// Who or what did it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// The program did it by itself.
    Program,
    /// A person asked for it, through the program. Who it was is not known here: the Tap has no users.
    Person,
}

/// Who or what did it, and the program that did or passed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    pub kind: ActorKind,
    /// Small letters, digits and hyphens: `sprockets`, `asset-scrubber`.
    pub program: String,
}

/// What a check of the audio found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The audio has the checksum on record.
    Unchanged,
    /// The audio has none of the checksums on record.
    Changed,
    /// The audio has one of the checksums on record, and another record says another one.
    RecordsDiffer,
    /// Another asset is at this place.
    Replaced,
    Missing,
    /// The disk or the permissions refuse the file, or it is not a WAVE file any more.
    Unreadable,
    /// There is no checksum on record: the file is still being written, or was never closed.
    NotSealed,
    /// The file has no UUID (Universally Unique Identifier). It never comes into the ledger.
    WithoutIdentity,
}

/// The code of a `moved` entry whose place is the old one, which is gone on purpose: a storage tier has the recording
/// (WardBeckSystems/WBSps.ca-Site-building-tools#148).
pub const TAKEN_AWAY: &str = "storage-tier-old-copy-gone";

/// One entry. What is not known is left out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub event: Event,
    /// The UUID of the asset.
    pub asset: Uuid,
    pub actor: Actor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The checksum of the audio on record: SHA-256 (Secure Hash Algorithm, 256 bits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_sha256: Option<String>,
    /// The checksum that was found, when it is not the one on record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_sha256: Option<String>,
    /// Which copy: `place_of` its path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// The other asset: what a copy or an export was made from or into, or what is in the place of this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related: Option<Uuid>,
    /// A code of the program: the check that was overridden, the kind of change. In the form of a program name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl Entry {
    /// Gives an entry with nothing more than what, which and by whom.
    pub fn new(event: Event, asset: Uuid, kind: ActorKind, program: &str) -> Entry {
        Entry { event, asset, actor: Actor { kind, program: program.into() }, outcome: None, audio_sha256: None, found_sha256: None, place: None, related: None, code: None }
    }

    /// Checks the forms. The reason names the field, not its text.
    pub fn check(&self) -> Result<()> {
        let word = |text: &str| !text.is_empty() && text.len() <= LONGEST_WORD && text.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'));
        let place = |text: &str| text.len() == PLACE_LENGTH && text.bytes().all(|byte| byte.is_ascii_hexdigit());
        let good = [
            ("actor.program is small letters, digits and hyphens", word(&self.actor.program)),
            ("code is small letters, digits and hyphens", self.code.as_deref().is_none_or(word)),
            ("audio_sha256 is 64 small hexadecimal characters", self.audio_sha256.as_deref().is_none_or(is_hash)),
            ("found_sha256 is 64 small hexadecimal characters", self.found_sha256.as_deref().is_none_or(is_hash)),
            ("place comes from place_of", self.place.as_deref().is_none_or(place)),
            ("a checked entry has an outcome, and no other has one", (self.event == Event::Checked) == self.outcome.is_some()),
            ("an override has the code of what was overridden", self.event != Event::Override || self.code.is_some()),
        ];
        good.iter().find(|(_, good)| !good).map_or(Ok(()), |(reason, _)| Err(Error::Refused((*reason).into())))
    }
}

/// Gives the short hash that stands for a path in the ledger. The report of the scrubber has the path and the hash together.
pub fn place_of(path: &Path) -> String {
    hash_of(path.as_os_str().as_encoded_bytes())[..PLACE_LENGTH].into()
}

/// The ledger of the assets: a chain whose entries are checked.
pub struct Ledger {
    pub chain: Chain,
}

/// Gives the folder of the ledger of the Tap: `asset-ledger` beside the log.
pub fn folder_of_the_tap() -> PathBuf {
    wbs_log::log_path().with_file_name("asset-ledger")
}

/// Gives the one ledger of this program, in the folder of the Tap. Every part of the Tap that records an entry uses this one.
///
/// Why one: it counts the entries that the disk refused, and tells them in the next one.
pub fn shared() -> &'static Ledger {
    static LEDGER: OnceLock<Ledger> = OnceLock::new();
    LEDGER.get_or_init(|| Ledger::new(&folder_of_the_tap()))
}

impl Ledger {
    /// Gives the ledger in `folder`. Nothing is made before the first entry.
    pub fn new(folder: &Path) -> Ledger {
        Ledger { chain: Chain::new(folder) }
    }

    /// Records an entry. Ok: it is on the disk. The caller must tell an error to somebody.
    pub fn record(&self, entry: &Entry) -> Result<Head> {
        entry.check()?;
        self.chain.append(&serde_json::to_value(entry).map_err(|error| Error::Refused(error.to_string()))?)
    }

    /// Gives what happened to `asset`, the newest first.
    pub fn history(&self, asset: Uuid, before: Option<u64>, limit: usize) -> Result<Found> {
        let asset = asset.to_string();
        self.chain.read(before, limit, |line| line.entry["asset"] == asset.as_str())
    }

    /// Tells whether the Tap took the copy at `path` away on purpose, after it had made and checked another one (`TAKEN_AWAY`).
    pub fn is_taken_away(&self, asset: Uuid, path: &Path) -> Result<bool> {
        let (asset, place) = (asset.to_string(), place_of(path));
        let found = self.chain.read(None, 1, |line| line.entry["asset"] == asset.as_str() && line.entry["event"] == "moved" && line.entry["code"] == TAKEN_AWAY && line.entry["place"] == place.as_str())?;
        Ok(!found.lines.is_empty())
    }

    /// Tells whether the last thing that happened to `asset`, checks and reads left out, is that it was deleted.
    pub fn is_deleted(&self, asset: Uuid) -> Result<bool> {
        let asset = asset.to_string();
        let found = self.chain.read(None, 1, |line| line.entry["asset"] == asset.as_str() && line.entry["event"] != "checked" && line.entry["event"] != "accessed")?;
        Ok(found.lines.first().is_some_and(|line| line.entry["event"] == "deleted"))
    }
}
