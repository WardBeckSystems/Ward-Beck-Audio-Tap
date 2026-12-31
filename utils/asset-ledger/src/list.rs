// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which recordings there are. The scrubber takes any `FileList`, so the catalogue
//! (WardBeckSystems/WBSps.ca-Site-building-tools#140) can give the list later. For now `SidecarList` reads the sidecars that
//! SPROCKETS writes beside its recordings (WardBeckSystems/WBSps.ca-Site-building-tools#139).

use crate::line::is_hash;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The most folders inside each other that are looked into, as in SPROCKETS.
const MOST_DEPTH: usize = 8;
/// The largest sidecar that is read. Why: a damaged one must not fill the memory.
const MOST_SIDECAR: u64 = 16 << 20;

/// A file that should be there.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownFile {
    pub path: PathBuf,
    /// The UUID (Universally Unique Identifier) that the list has for it. None: only the file itself can tell.
    pub asset: Option<Uuid>,
    /// The checksum of its audio that the list has. None: not closed yet, or only the file itself can tell.
    pub audio_sha256: Option<String>,
}

/// Something that the list could not read, so that files under it may be left out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Unread {
    pub path: PathBuf,
    pub reason: String,
}

/// All that a list knows.
#[derive(Debug, Default, PartialEq)]
pub struct Listing {
    pub files: Vec<KnownFile>,
    pub unread: Vec<Unread>,
    /// Where it looked. It says nothing of a file in another place.
    pub folders: Vec<PathBuf>,
}

/// Gives the files that the scrubber reads. It must only read, and it must tell what it could not read.
pub trait FileList {
    fn list(&self) -> Listing;
}

/// The recordings in some folders: each sidecar, and each WAVE file that has none.
pub struct SidecarList {
    pub folders: Vec<PathBuf>,
}

/// What a walk through the folders found.
#[derive(Default)]
struct Walked {
    files: BTreeMap<PathBuf, KnownFile>,
    unread: Vec<Unread>,
}

/// Gives the audio file of a sidecar (`<name>.wav.json`). None: it is another file.
fn audio_of(path: &Path) -> Option<PathBuf> {
    let audio = path.extension().filter(|extension| *extension == OsStr::new("json")).map(|_| path.with_extension(""))?;
    is_wave(&audio).then_some(audio)
}

fn is_wave(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
}

/// Reads a sidecar.
fn read_sidecar(sidecar: &Path, audio: PathBuf) -> Result<KnownFile, String> {
    let mut text = String::new();
    std::fs::File::open(sidecar).and_then(|file| file.take(MOST_SIDECAR + 1).read_to_string(&mut text)).map_err(|error| error.to_string())?;
    if text.len() as u64 > MOST_SIDECAR {
        return Err("a damaged sidecar: it is too large".into());
    }
    let content: Value = serde_json::from_str(&text).map_err(|error| format!("a damaged sidecar: {error}"))?;
    let text = |key: &str| content["asset"][key].as_str();
    let asset = text("uuid").map(|text| Uuid::parse_str(text).map_err(|_| "a damaged sidecar: uuid".to_string())).transpose()?;
    let audio_sha256 = text("audio_sha256").map(|text| if is_hash(text) { Ok(text.to_string()) } else { Err("a damaged sidecar: audio_sha256".to_string()) }).transpose()?;
    Ok(KnownFile { path: audio, asset, audio_sha256 })
}

impl Walked {
    fn unread(&mut self, path: &Path, reason: impl std::fmt::Display) {
        self.unread.push(Unread { path: path.into(), reason: reason.to_string() });
    }

    /// Looks into `folder`. It does not follow links, so it cannot go in circles.
    fn folder(&mut self, folder: &Path, depth: usize) {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) => return self.unread(folder, error),
        };
        for entry in entries {
            match entry.and_then(|entry| Ok((entry.path(), entry.file_type()?))) {
                Ok((path, kind)) if kind.is_dir() && depth == 0 => self.unread(&path, format!("more than {MOST_DEPTH} folders deep")),
                Ok((path, kind)) if kind.is_dir() => self.folder(&path, depth - 1),
                Ok((path, kind)) if kind.is_file() => self.file(path),
                Ok(_) => {}
                Err(error) => self.unread(folder, error),
            }
        }
    }

    fn file(&mut self, path: PathBuf) {
        let audio = audio_of(&path);
        if !is_wave(audio.as_ref().unwrap_or(&path)) {
            return;
        }
        // The state and the reports are text, and a path that is not cannot come back out of them.
        if path.to_str().is_none() {
            return self.unread(&path, "the name is not UTF-8 text");
        }
        let nothing_known = |path: PathBuf| KnownFile { path, asset: None, audio_sha256: None };
        match audio {
            None => {
                self.files.entry(path.clone()).or_insert_with(|| nothing_known(path));
            }
            Some(audio) => {
                let known = read_sidecar(&path, audio.clone()).unwrap_or_else(|reason| {
                    self.unread(&path, reason);
                    nothing_known(audio)
                });
                self.files.insert(known.path.clone(), known);
            }
        }
    }
}

impl FileList for SidecarList {
    fn list(&self) -> Listing {
        let mut walked = Walked::default();
        for folder in &self.folders {
            walked.folder(folder, MOST_DEPTH);
        }
        Listing { files: walked.files.into_values().collect(), unread: walked.unread, folders: self.folders.clone() }
    }
}
