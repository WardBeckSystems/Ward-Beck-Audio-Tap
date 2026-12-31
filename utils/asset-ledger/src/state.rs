// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the scrubber remembers between its passes (`scrub.json`), and the report that is made from it.
//!
//! This file has the paths, which the ledger does not. It can be deleted: then every file is due again, and a file that was
//! removed since is not missed.

use crate::entry::{place_of, Outcome};
use crate::error::{Error, Result};
use crate::list::Unread;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The form of the file. Another one is of a newer version and is not read.
const SCHEMA: &str = "wbs-asset-scrub/1";

/// One pass over the files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub number: u64,
    /// True: every file, not only those whose interval is over.
    pub all: bool,
    pub started: String,
    /// None: it still runs, or it was stopped and goes on later.
    pub finished: Option<String>,
    /// How many times it went on after a stop.
    pub resumed: u64,
    /// The files that this pass looked at, and the bytes of audio that it read.
    pub looked_at: u64,
    pub bytes: u64,
    /// The files that are not in the list any more because they were deleted on purpose, as the ledger tells.
    pub deleted: u64,
    pub unread: Vec<Unread>,
}

/// What is known of one file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileState {
    pub asset: Option<Uuid>,
    /// The checksum on record.
    pub audio_sha256: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// When it was looked at, and in seconds since 1970 when its audio was read. 0: the audio was not read.
    pub looked_at: String,
    pub audio_read_at: u64,
    /// The pass that looked at it.
    pub run: u64,
    /// The number of its entry in the ledger. None: there is none.
    pub entry: Option<u64>,
    /// True: the list does not have it any more. It is in the report of this pass only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct State {
    pub schema: String,
    pub run: Option<Run>,
    pub files: BTreeMap<PathBuf, FileState>,
}

impl State {
    /// Reads the file. It is empty when there is none.
    pub fn read(path: &Path) -> Result<State> {
        let text = match std::fs::read_to_string(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(State::default()),
            text => text.map_err(|error| Error::storage(path, &error))?,
        };
        let state: State = serde_json::from_str(&text).map_err(|error| Error::Storage(format!("{} is damaged ({error}). Move it away to begin again", path.display())))?;
        if state.schema != SCHEMA {
            return Err(Error::Storage(format!("{} has the form {:?}, not {SCHEMA:?}", path.display(), state.schema)));
        }
        Ok(state)
    }

    /// Writes the file beside the old one, then over it: a crash leaves the old one or the new one.
    pub fn write(&mut self, path: &Path) -> Result<()> {
        self.schema = SCHEMA.into();
        let text = serde_json::to_string(self).map_err(|error| Error::Storage(error.to_string()))?;
        let new = path.with_extension("json.new");
        let write = || {
            let mut file = std::fs::File::create(&new)?;
            file.write_all(text.as_bytes())?;
            file.sync_data()?;
            std::fs::rename(&new, path)
        };
        write().map_err(|error| Error::storage(path, &error))
    }
}

/// A file with something to tell.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportedFile {
    pub path: PathBuf,
    /// What stands for the path in the ledger.
    pub place: String,
    #[serde(flatten)]
    pub state: FileState,
    /// Other files of the same asset whose audio was unchanged when it was last read. A person can restore from one of them.
    pub good_copies: Vec<PathBuf>,
}

/// The result of the last pass.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    /// None: there was no pass yet.
    pub run: Option<Run>,
    /// How many files have each outcome, as each was last seen.
    pub outcomes: BTreeMap<Outcome, u64>,
    /// The files that are changed, missing, unreadable, replaced, or whose records differ.
    pub problems: Vec<ReportedFile>,
}

impl Outcome {
    /// Tells whether a person must look at it.
    pub(crate) fn is_problem(self) -> bool {
        !matches!(self, Outcome::Unchanged | Outcome::NotSealed | Outcome::WithoutIdentity)
    }
}

/// Reads the report of the last pass from the file of the scrubber.
pub fn report(state_file: &Path) -> Result<Report> {
    Ok(report_of(&State::read(state_file)?))
}

pub(crate) fn report_of(state: &State) -> Report {
    let mut outcomes = BTreeMap::new();
    let mut good: BTreeMap<Uuid, Vec<PathBuf>> = BTreeMap::new();
    for (path, file) in &state.files {
        *outcomes.entry(file.outcome).or_default() += 1;
        if let (Outcome::Unchanged, Some(asset)) = (file.outcome, file.asset) {
            good.entry(asset).or_default().push(path.clone());
        }
    }
    let reported = |(path, file): (&PathBuf, &FileState)| ReportedFile {
        path: path.clone(),
        place: place_of(path),
        state: file.clone(),
        good_copies: file.asset.and_then(|asset| good.get(&asset).cloned()).unwrap_or_default(),
    };
    let problems = state.files.iter().filter(|(_, file)| file.outcome.is_problem()).map(reported).collect();
    Report { run: state.run.clone(), outcomes, problems }
}
