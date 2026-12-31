// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of an imported file. Until there is a catalogue (WBSps.ca-Site-building-tools#140) it stands beside the file,
//! as `<name>.json`.
//!
//! `asset.uuid` and `asset.audio_sha256` have the names and places that they have in the sidecar of a SPROCKETS take.

use crate::headers::{FindingKind, Headers};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The kind and version of the record.
pub const SCHEMA: &str = "wbs-ingest/1";
/// The iXML element in which SPROCKETS puts the checksum of the audio, and the letters of a checksum.
pub(crate) const CHECKSUM_ELEMENT: &str = "AUDIO_SHA256";
pub(crate) const CHECKSUM_LENGTH: usize = 64;

/// Where the file went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Imported,
    Quarantined,
}

/// Where the UUID (Universally Unique Identifier) comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierFrom {
    /// The file had it.
    File,
    /// It was given at the import. It is in this record only: the file stays as it is.
    Import,
}

/// How the file came.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// From a folder of this computer: a card, a drive, a network folder.
    Folder,
    /// Sent by a page or a program.
    Upload,
}

/// The identity of the asset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub uuid: Uuid,
    pub uuid_from: IdentifierFrom,
    /// The UUID in the file, when another asset with other audio has it already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid_refused: Option<Uuid>,
    /// SHA-256 (Secure Hash Algorithm, 256 bits) of the audio only. Absent: no audio was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_sha256: Option<String>,
    /// SHA-256 of the whole file. Source and copy both have it.
    pub file_sha256: String,
}

/// The file that was copied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub way: Way,
    /// The name it had. In the store it can have another one.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_unix_seconds: Option<u64>,
}

/// A person took a file out of the quarantine. Until there is a ledger (WBSps.ca-Site-building-tools#154) this is the audit
/// entry: it is only added, never changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Override {
    pub unix_seconds: u64,
    /// The person, as the request says it. The Tap has no users, so nobody has checked it.
    pub by: String,
    pub why: String,
    /// The reasons that it was in the quarantine for.
    pub reasons: Vec<String>,
}

/// All that is known of the file after the import.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub schema: String,
    pub state: State,
    /// Why it is in the quarantine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// What the gate checks found and did not reject: the file is in the store, and a person should know this of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// How it came out of the quarantine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
    /// The name in the store.
    pub file: String,
    pub asset: Asset,
    pub source: Origin,
    pub imported_unix_seconds: u64,
    /// Why the file is not read-only. Absent: it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_read_only: Option<String>,
    pub headers: Headers,
}

/// Gives the UUID in the iXML chunk. None: there is none, or the text is no UUID (some makers write one of their own form).
pub(crate) fn embedded_identifier(headers: &Headers) -> Option<Uuid> {
    let text = headers.ixml.as_ref()?.file_identifier.as_ref()?;
    Uuid::parse_str(text).ok().filter(|identifier| !identifier.is_nil())
}

/// Compares the audio with the checksum that its recorder put in the file. A difference is a severe finding.
pub(crate) fn check_seal(headers: &mut Headers, audio_checksum: Option<&str>) {
    let sealed = headers.ixml.as_ref().and_then(|ixml| ixml.audio_sha256.as_ref()).filter(|sealed| sealed.len() == CHECKSUM_LENGTH);
    if sealed.zip(audio_checksum).is_some_and(|(sealed, now)| !sealed.eq_ignore_ascii_case(now)) {
        headers.find(FindingKind::SealBroken, "the audio is not the audio that the recorder closed: it changed since");
    }
}

/// Gives the path of the record of the file at `path`.
pub(crate) fn record_path(path: &Path) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(".json");
    text.into()
}
