// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The files that belong to a recording and go where it goes.
//!
//! - `<name>.wav` itself, with its headers inside.
//! - Every file beside it whose name is that of the recording and more: `<name>.wav.json` (the sidecar of SPROCKETS or the record of an
//!   import), `<name>.wav.av.json`, `<name>.wav.ebucore.xml` (the sidecar of the asset catalogue) and what other programs add in this way.
//! - `<name>.edl.jsonl`, the command journal of the take (host/src/journal.rs). A take can have more than one recording and has one
//!   journal, beside the first of them: it is copied, and stays at the old place while it names another recording.
//!
//! A journal that names only other recordings is not of this one: a FLAC (Free Lossless Audio Codec) copy has the name of its source.

use crate::in_use;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wbs_asset_catalogue::{Error, RecordingFacts, Result};

const JOURNAL_ENDING: &str = "edl.jsonl";
/// The endings of files that a program is just writing, beside a sidecar.
const UNFINISHED_ENDINGS: [&str; 3] = [".new", ".partial", ".tmp"];
/// The most of a line of a journal that is read at once: a keyframe can have megabytes.
const LONGEST_LINE: u64 = 16 << 20;
/// The lines `audio` and `end`, which count here, are shorter than this.
const LONGEST_SHORT_LINE: usize = 8 << 10;
/// How long a journal without an end can still be written to: longer than from one keyframe to the next.
const STILL_WRITTEN: Duration = Duration::from_secs(900);

/// One file of the old copy.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Belonging {
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
    /// The size, the time of the last change and the number of the file on its disk.
    pub stamp: String,
    pub is_read_only: bool,
    pub changed: Option<SystemTime>,
    /// False: another recording needs it too.
    pub goes: bool,
}

/// What one look at an old copy gave. The recording is the first of the files.
#[derive(Debug)]
pub(crate) struct Belongings {
    pub facts: RecordingFacts,
    pub files: Vec<Belonging>,
}

impl Belongings {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

pub(crate) fn unreadable(path: &Path, error: impl std::fmt::Display) -> Error {
    Error::Storage(format!("{}: {error}", path.display()))
}

/// Gives what tells this state of a file from a later one.
pub(crate) fn stamp_of(metadata: &std::fs::Metadata) -> String {
    let changed = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
    #[cfg(unix)]
    let number = std::os::unix::fs::MetadataExt::ino(metadata);
    #[cfg(not(unix))]
    let number = 0;
    format!("{}-{}.{:09}-{number}", metadata.len(), changed.as_secs(), changed.subsec_nanos())
}

impl Belonging {
    fn look(path: PathBuf, goes: bool) -> Result<Belonging> {
        let metadata = path.symlink_metadata().map_err(|error| unreadable(&path, error))?;
        if !metadata.is_file() {
            return Err(Error::Refused(format!("{}: a link, or not a file", path.display())));
        }
        let name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| Error::Refused(format!("{}: the name is not Unicode text", path.display())))?.to_string();
        Ok(Belonging { name, bytes: metadata.len(), stamp: stamp_of(&metadata), is_read_only: metadata.permissions().readonly(), changed: metadata.modified().ok(), path, goes })
    }

    /// Tells whether the file is still as it was at the look.
    pub fn is_unchanged(&self) -> bool {
        self.path.symlink_metadata().is_ok_and(|metadata| stamp_of(&metadata) == self.stamp)
    }
}

/// What a journal says of its take.
#[derive(Debug, Default, PartialEq)]
struct Journal {
    /// The recordings that it names, by their UUID (Universally Unique Identifier).
    recordings: Vec<String>,
    has_end: bool,
}

fn read_journal(path: &Path) -> std::io::Result<Journal> {
    let (mut reader, mut journal, mut line) = (BufReader::new(File::open(path)?), Journal::default(), Vec::new());
    loop {
        line.clear();
        if reader.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(journal);
        }
        if line.len() > LONGEST_SHORT_LINE {
            continue;
        }
        let content: Value = serde_json::from_slice(&line).unwrap_or_default();
        match content["type"].as_str() {
            Some("end") => journal.has_end = true,
            Some("audio") => journal.recordings.extend(content["uuid"].as_str().map(str::to_ascii_lowercase)),
            _ => {}
        }
    }
}

/// Gives the journal of the take, when it is of this recording.
fn journal_of(recording: &Path, asset: &str) -> Result<Option<Belonging>> {
    let path = recording.with_extension(JOURNAL_ENDING);
    let metadata = match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return Ok(None),
    };
    let journal = read_journal(&path).map_err(|error| unreadable(&path, error))?;
    if !journal.recordings.is_empty() && !journal.recordings.iter().any(|named| named == asset) {
        return Ok(None);
    }
    let is_recent = metadata.modified().ok().and_then(|changed| changed.elapsed().ok()).is_none_or(|age| age < STILL_WRITTEN);
    if !journal.has_end && is_recent {
        return Err(Error::Storage(format!("{}: the take can still be running, as its journal has no end yet", path.display())));
    }
    let is_shared = journal.recordings.iter().any(|named| named != asset);
    Belonging::look(path, !is_shared).map(Some)
}

/// Looks at the recording of `asset` at `path` and at everything that belongs to it. It fails when the recording is not finished, is
/// another one, or is being written.
pub(crate) fn look(path: &Path, asset: &str) -> Result<Belongings> {
    let refused = |reason: &str| Err(Error::Refused(format!("{}: {reason}", path.display())));
    let recording = Belonging::look(path.to_path_buf(), true)?;
    let facts = RecordingFacts::read(path)?;
    if facts.uuid.as_deref() != Some(asset) {
        return refused("the file of another asset is there now");
    }
    if facts.audio_sha256.is_none() {
        return refused("the recording is not finished: it has no checksum of its audio");
    }
    if wbs_asset_address::identity_of(path).is_some_and(|identity| identity.is_quarantined) {
        return refused("it is in the quarantine of IMPORT");
    }
    let start = format!("{}.", recording.name);
    let folder = path.parent().unwrap_or(Path::new("/"));
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|error| unreadable(folder, error))? {
        let entry = entry.map_err(|error| unreadable(folder, error))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if is_file && name.starts_with(&start) && !UNFINISHED_ENDINGS.iter().any(|ending| name.ends_with(ending)) {
            files.push(Belonging::look(entry.path(), true)?);
        }
    }
    files.extend(journal_of(path, asset)?);
    files.sort_by(|one, other| one.name.cmp(&other.name));
    files.insert(0, recording);
    match files.iter().find(|file| in_use::is_written(&file.path)) {
        Some(file) => Err(Error::Storage(format!("{}: a program is writing it", file.path.display()))),
        None => Ok(Belongings { facts, files }),
    }
}
