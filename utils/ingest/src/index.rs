// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a store holds, from the records in it. It finds a file that is there already, and an asset by its words.
//!
//! The catalogue of WBSps.ca-Site-building-tools#140 takes the search over. The records stay the source of this index.

use crate::headers::Format;
use crate::record::{Record, State, SCHEMA};
use serde::Serialize;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use uuid::Uuid;

/// The longest record that is read, and the most bytes of its texts that the search looks in.
const MOST_RECORD_BYTES: u64 = 64 << 20;
const MOST_TEXT_BYTES: usize = 64 << 10;

/// One asset of the store.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub uuid: Uuid,
    pub state: State,
    /// The name of the file, in the store or in its quarantine.
    pub file: String,
    pub file_sha256: String,
    pub audio_sha256: Option<String>,
    pub format: Option<Format>,
    pub source_name: String,
    /// Every text of the record in small letters.
    text: String,
}

/// An asset that the search found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    pub uuid: Uuid,
    pub state: State,
    pub file: String,
    pub source_name: String,
}

impl Entry {
    /// `file` is the name that the file has now.
    pub fn of(record: &Record, file: &str) -> Entry {
        let mut text = String::new();
        for part in [file, &record.source.name].into_iter().chain(record.headers.texts()) {
            if text.len() + part.len() < MOST_TEXT_BYTES {
                text.push_str(&part.to_lowercase());
                text.push('\n');
            }
        }
        Entry {
            uuid: record.asset.uuid,
            state: record.state,
            file: file.into(),
            file_sha256: record.asset.file_sha256.clone(),
            audio_sha256: record.asset.audio_sha256.clone(),
            format: record.headers.format.clone(),
            source_name: record.source.name.clone(),
            text,
        }
    }
}

/// Reads the record at `path`. None: it is not one.
pub(crate) fn read_record(path: &Path) -> Option<Record> {
    let mut text = String::new();
    // A link or a pipe is no record.
    path.symlink_metadata().ok().filter(|metadata| metadata.is_file())?;
    File::open(path).ok()?.take(MOST_RECORD_BYTES).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok().filter(|record: &Record| record.schema == SCHEMA)
}

/// Reads the records in `folder`. The name of the file comes from the name of its record, so both can be renamed together.
pub(crate) fn entries_in(folder: &Path) -> Vec<Entry> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(|entry| Some(Entry::of(&read_record(&entry.path())?, entry.file_name().to_str()?.strip_suffix(".json")?))).collect()
}

/// Gives the entries that have every word of `words`, at most `most`.
pub(crate) fn search(entries: &[Entry], words: &str, most: usize) -> Vec<Found> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let found = entries.iter().filter(|entry| !words.is_empty() && words.iter().all(|word| entry.text.contains(word)));
    found.take(most).map(|entry| Found { uuid: entry.uuid, state: entry.state, file: entry.file.clone(), source_name: entry.source_name.clone() }).collect()
}
