// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Notes the latest hash of the ledger in another place, and reads the notes back.
//!
//! Why: a hash chain finds a changed line only when the hashes after it were not made again. Somebody who can write the file
//! can make all of them again. A hash that is kept where that person cannot write tells it. So the folder of the notes belongs
//! on another computer or another disk.

use crate::chain::Head;
use crate::error::{Error, Result};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The file with the notes, in the folder that a person chose. Why a fixed name: a wrong setting can then never add a line to a file
/// of another program.
pub const NOTES_NAME: &str = "wbs-asset-ledger-notes.jsonl";

fn file_in(folder: &Path) -> PathBuf {
    folder.join(NOTES_NAME)
}

/// Adds `head` to the notes in `folder`, unless it is the last one there. Gives whether it was added. The folder is not
/// made: a disk that is not there must be told, not replaced by a folder of its name.
pub fn note(folder: &Path, head: &Head) -> Result<bool> {
    let path = file_in(folder);
    let text = read_text(&path)?;
    if read_lines(&path, &text)?.last() == Some(head) {
        return Ok(false);
    }
    let mut line = serde_json::to_string(head).map_err(|error| Error::Refused(error.to_string()))? + "\n";
    if !text.is_empty() && !text.ends_with('\n') {
        line.insert(0, '\n');
    }
    let write = || {
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        file.write_all(line.as_bytes())?;
        file.sync_data()
    };
    write().map_err(|error| Error::storage(&path, &error))?;
    Ok(true)
}

/// Gives the notes in `folder`. No file: no notes.
pub fn read_notes(folder: &Path) -> Result<Vec<Head>> {
    let path = file_in(folder);
    read_lines(&path, &read_text(&path)?)
}

fn read_text(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        // The folder is there and the file is not: nothing was noted yet.
        Err(error) if error.kind() == ErrorKind::NotFound && path.parent().is_some_and(Path::is_dir) => Ok(String::new()),
        Err(error) => Err(Error::storage(path, &error)),
    }
}

/// Reads the notes. A line that a crash cut short is left out: it has no end of a line, or no end of its object.
fn read_lines(path: &Path, text: &str) -> Result<Vec<Head>> {
    let whole = text.lines().filter(|line| line.ends_with('}'));
    whole.map(|line| serde_json::from_str(line).map_err(|error| Error::Storage(format!("{}: a damaged note: {error}", path.display())))).collect()
}
