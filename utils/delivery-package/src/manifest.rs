// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The manifest of a package, its list of checksums, and the check of a package against them.
//!
//! The manifest goes to the receiver. So it has no path, no name of a source file and no name of a clip.

use crate::header::checksum_of_bytes;
use crate::profile::DeliveryProfile;
use crate::render::whole_checksum;
use crate::request::FileKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use uuid::Uuid;
use wbs_audio_profile::{Judgement, Reading, Tool};

pub const SCHEMA: &str = "wbs-delivery-package/1";
pub const MANIFEST_NAME: &str = "manifest.json";
/// The checksums of every file and of the manifest, in the form that `sha256sum --check` reads.
pub const CHECKSUMS_NAME: &str = "checksums.sha256";
/// The document of the metadata.
pub(crate) const METADATA_NAME: &str = "metadata.ebucore.xml";
/// The longest manifest that is read. Why: a damaged file must not fill the memory.
const LONGEST_MANIFEST: u64 = 16 << 20;

/// A recording that a file was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveredSource {
    pub uuid: Uuid,
    /// The checksum of its audio, calculated when the package was made: SHA-256 (Secure Hash Algorithm, 256 bits).
    pub audio_sha256: Option<String>,
    /// The clip was made with this same audio. False: the clip does not say what the audio was.
    pub clip_had_this_checksum: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveredFile {
    pub name: String,
    pub uuid: Uuid,
    pub role: String,
    pub kind: FileKind,
    pub bytes: u64,
    pub file_sha256: String,
    /// Of the audio alone. It stays the same when a header changes.
    pub audio_sha256: String,
    pub sample_rate: u32,
    pub bit_depth: u16,
    pub sample_count: u64,
    pub layout: String,
    /// What each channel is, in their order.
    pub channels: Vec<String>,
    /// The timecode of the first sample, in samples since midnight. None: nobody declared it.
    pub timecode_samples: Option<u64>,
    pub has_audio_model: bool,
    pub sources: Vec<DeliveredSource>,
    pub measured_by: Tool,
    pub measures: BTreeMap<String, Reading>,
    /// None: a stem. Its loudness is told and not judged.
    pub judgement: Option<Judgement>,
}

/// A file that goes along with the audio.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveredDocument {
    pub name: String,
    /// The asset that it describes.
    pub asset: Uuid,
    pub bytes: u64,
    pub file_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: String,
    pub uuid: Uuid,
    pub title: String,
    /// UTC (Coordinated Universal Time).
    pub made_at: String,
    pub made_by: String,
    /// The whole profile, with the document of each value.
    pub profile: DeliveryProfile,
    /// A loudness in the tolerance, outside the target, was taken because a person asked for it.
    pub accepted_warnings: bool,
    pub files: Vec<DeliveredFile>,
    pub metadata: Option<DeliveredDocument>,
}

/// What came of the check of a package.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verification {
    pub is_whole: bool,
    /// What is missing, changed or not in the manifest.
    pub problems: Vec<String>,
}

impl Manifest {
    /// Gives each file of the package but the manifest and the list: name, length and checksum.
    fn contents(&self) -> Vec<(&str, u64, &str)> {
        let metadata = self.metadata.iter().map(|document| (document.name.as_str(), document.bytes, document.file_sha256.as_str()));
        self.files.iter().map(|file| (file.name.as_str(), file.bytes, file.file_sha256.as_str())).chain(metadata).collect()
    }

    /// Gives the written manifest and the list of checksums.
    pub(crate) fn write(&self) -> Result<(String, String), String> {
        let mut text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        text.push('\n');
        let own = checksum_of_bytes(text.as_bytes());
        let list = self.contents().into_iter().map(|(name, _, checksum)| (checksum, name)).chain([(own.as_str(), MANIFEST_NAME)]).map(|(checksum, name)| format!("{checksum}  {name}\n")).collect();
        Ok((text, list))
    }

    /// Reads the manifest in `folder`.
    pub fn read(folder: &Path) -> Result<Manifest, String> {
        let path = folder.join(MANIFEST_NAME);
        let length = path.symlink_metadata().map_err(|_| "no manifest: this is not a finished package".to_string())?;
        if !length.is_file() || length.len() > LONGEST_MANIFEST {
            return Err("the manifest is no file, or too long".into());
        }
        let text = std::fs::read_to_string(&path).map_err(|error| format!("{MANIFEST_NAME}: {error}"))?;
        let manifest: Manifest = serde_json::from_str(&text).map_err(|error| format!("{MANIFEST_NAME}: {error}"))?;
        if manifest.schema == SCHEMA { Ok(manifest) } else { Err(format!("{MANIFEST_NAME}: its schema is {}, and this program knows {SCHEMA}", manifest.schema)) }
    }
}

/// Tells whether `name` is one plain file name. Why: a changed manifest must not make this read another folder.
fn is_plain(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\'])
}

fn problem_of(folder: &Path, name: &str, bytes: u64, checksum: &str) -> Option<String> {
    let path = folder.join(name);
    if !is_plain(name) || !path.symlink_metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Some(format!("{name}: missing, or not a file"));
    }
    match whole_checksum(&path) {
        Err(error) => Some(format!("{name}: {error}")),
        Ok((length, found)) if length != bytes || found != checksum => Some(format!("{name}: changed since the package was made")),
        Ok(_) => None,
    }
}

/// Reads all the files of the package in `folder` again, and compares them with the manifest. An error: this is no package.
pub fn verify(folder: &Path) -> Result<Verification, String> {
    let manifest = Manifest::read(folder)?;
    let mut problems: Vec<String> = manifest.contents().into_iter().filter_map(|(name, bytes, checksum)| problem_of(folder, name, bytes, checksum)).collect();
    // The list has the checksum of the manifest, which cannot have its own.
    let list = std::fs::read_to_string(folder.join(CHECKSUMS_NAME)).unwrap_or_default();
    let (_, own) = whole_checksum(&folder.join(MANIFEST_NAME)).map_err(|error| error.to_string())?;
    if !list.lines().any(|line| line == format!("{own}  {MANIFEST_NAME}")) {
        problems.push(format!("{MANIFEST_NAME}: {CHECKSUMS_NAME} is missing or does not have its checksum"));
    }
    let known: BTreeSet<&str> = manifest.contents().iter().map(|(name, _, _)| *name).chain([MANIFEST_NAME, CHECKSUMS_NAME]).collect();
    for entry in std::fs::read_dir(folder).map_err(|error| error.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !known.contains(name.as_str()) {
            problems.push(format!("{name}: not in the manifest"));
        }
    }
    Ok(Verification { is_whole: problems.is_empty(), problems })
}
