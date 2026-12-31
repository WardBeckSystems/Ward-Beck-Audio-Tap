// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The files of the chain: writing a line at the end, and reading lines back.
//!
//! - The files are `ledger-000001.jsonl`, `ledger-000002.jsonl` … in one folder. When the newest is full the next line opens
//!   a new one, and that line names the hash of the last line of the old file: the chain does not see the files.
//! - A line is only ever added at the end. Not even a half line is cut off: the next line stands after it and says how many bytes
//!   the interruption left, and their hash.
//! - Any number of programs may write. Each write holds the lock of the folder and first reads the end of the newest file, so
//!   nobody has to know what the others wrote.
//! - An append that gives Ok is on the disk. One that fails gives an error, and the next line that this program writes says
//!   how many entries were missed.
//!
//! Why a layer of its own, which knows nothing of assets: another log can have its own folder and entries (the as-run log of
//! WardBeckSystems/WBSps.ca-Site-building-tools#169).

use crate::error::{Error, Result};
use crate::line::{Interruption, Line, Missed, NOTHING_BEFORE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The size at which a new file is begun, when nobody says another.
pub const SEGMENT_BYTES: u64 = 8 << 20;
/// The longest wait for the other programs that write.
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// How much of the end of a file is read first to find its last line.
const END_BYTES: u64 = 64 << 10;

/// A place in the chain: the number of a line and its hash. Whoever keeps one can later tell whether that line, or any before
/// it, was changed, even when the whole ledger was written again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub sequence: u64,
    pub hash: String,
    pub time: String,
}

impl Head {
    pub(crate) fn of(line: &Line) -> Head {
        Head { sequence: line.sequence, hash: line.hash.clone(), time: line.time.clone() }
    }
}

/// One file of the chain, and how long it was when nobody was writing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Segment {
    pub number: u64,
    pub path: PathBuf,
    pub bytes: u64,
}

impl Segment {
    fn at(folder: &Path, number: u64) -> Segment {
        Segment { number, path: folder.join(format!("ledger-{number:06}.jsonl")), bytes: 0 }
    }

    /// Reads the file from byte `start` to the length that it had.
    pub fn read_from(&self, start: u64) -> Result<Vec<u8>> {
        let read = || {
            let mut file = File::open(&self.path)?;
            file.seek(SeekFrom::Start(start))?;
            let mut bytes = Vec::new();
            file.take(self.bytes.saturating_sub(start)).read_to_end(&mut bytes)?;
            Ok(bytes)
        };
        read().map_err(|error| Error::storage(&self.path, &error))
    }

    /// Gives the end of this file. It reads a little, and more only when no good line is in that.
    fn end(&self) -> Result<End> {
        let mut wanted = END_BYTES;
        loop {
            let start = self.bytes.saturating_sub(wanted);
            let end = End::of(&self.read_from(start)?);
            if end.last.is_some() || start == 0 {
                return Ok(end);
            }
            wanted *= 4;
        }
    }
}

/// The end of a file: its last good line and what stands after it.
#[derive(Debug, PartialEq)]
struct End {
    last: Option<Head>,
    interruption: Option<Interruption>,
    /// False: the last byte is not the end of a line.
    terminated: bool,
}

impl End {
    fn of(bytes: &[u8]) -> End {
        let terminated = bytes.last().is_none_or(|byte| *byte == b'\n');
        let mut after = bytes.len();
        for piece in bytes.split_inclusive(|byte| *byte == b'\n').rev() {
            if let Some(line) = Line::read(piece.strip_suffix(b"\n").unwrap_or(piece)) {
                let interruption = (after < bytes.len()).then(|| Interruption::of(&bytes[after..]));
                return End { last: Some(Head::of(&line)), interruption, terminated };
            }
            after -= piece.len();
        }
        End { last: None, interruption: (!bytes.is_empty()).then(|| Interruption::of(bytes)), terminated }
    }
}

/// The lines that `Chain::read` found.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Found {
    /// The newest first.
    pub lines: Vec<Line>,
    /// The lines that could not be read on the way. `Chain::verify` tells which.
    pub unreadable: u64,
}

/// A chain of lines in a folder.
pub struct Chain {
    folder: PathBuf,
    segment_bytes: u64,
    pub(crate) longest_wait: Duration,
    /// The entries that this program could not write. The lock also puts the threads of one program in a row.
    missed: Mutex<Option<Missed>>,
}

impl Chain {
    /// Gives the chain in `folder`. Nothing is made before the first entry.
    pub fn new(folder: &Path) -> Chain {
        Chain::with_segment_bytes(folder, SEGMENT_BYTES)
    }

    /// Gives the chain in `folder` with another size of its files.
    pub fn with_segment_bytes(folder: &Path, segment_bytes: u64) -> Chain {
        Chain { folder: folder.into(), segment_bytes, longest_wait: LONGEST_WAIT, missed: Mutex::new(None) }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Writes `entry` as the next line. Ok: it is on the disk.
    pub fn append(&self, entry: &Value) -> Result<Head> {
        let mut missed = self.missed.lock().unwrap_or_else(PoisonError::into_inner);
        let result = self.append_line(entry, missed.clone());
        match &result {
            Ok(_) => *missed = None,
            // The caller made a wrong entry and is told: the disk missed nothing.
            Err(Error::Refused(_)) => {}
            Err(error) => missed.get_or_insert_with(|| Missed { count: 0, since: wbs_log::timestamp(), reason: error_kind(error).into() }).count += 1,
        }
        result
    }

    /// Gives the entries that this program could not write since the last one that it could.
    pub fn missed(&self) -> Option<Missed> {
        self.missed.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn append_line(&self, entry: &Value, missed: Option<Missed>) -> Result<Head> {
        std::fs::create_dir_all(&self.folder).map_err(|error| Error::storage(&self.folder, &error))?;
        let _lock = self.lock(true)?;
        let segments = self.segments()?;
        let (head, newest) = last_of(&segments)?;
        let mut line = Line {
            sequence: head.as_ref().map_or(1, |head| head.sequence + 1),
            time: wbs_log::timestamp(),
            interruption: newest.interruption.clone(),
            missed,
            entry: entry.clone(),
            previous: head.map_or_else(|| NOTHING_BEFORE.into(), |head| head.hash),
            hash: String::new(),
        };
        let mut bytes = line.seal()?;
        if !newest.terminated {
            bytes.insert(0, b'\n');
        }
        let (segment, is_new) = self.segment_for(&segments, &newest);
        write_through(&segment.path, &bytes).map_err(|error| Error::storage(&segment.path, &error))?;
        if is_new {
            keep_name(&self.folder).map_err(|error| Error::storage(&self.folder, &error))?;
        }
        Ok(Head::of(&line))
    }

    /// Gives the file for the next line, and whether it is a new one. What an interruption left is always answered in its own file.
    fn segment_for(&self, segments: &[Segment], newest: &End) -> (Segment, bool) {
        match segments.last() {
            None => (Segment::at(&self.folder, 1), true),
            Some(segment) if segment.bytes >= self.segment_bytes && newest.interruption.is_none() && newest.terminated => (Segment::at(&self.folder, segment.number + 1), true),
            Some(segment) => (segment.clone(), false),
        }
    }

    /// Takes the lock of the folder: `alone` to write, together with other readers to read.
    fn lock(&self, alone: bool) -> Result<File> {
        let path = self.folder.join("ledger.lock");
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|error| Error::storage(&path, &error))?;
        let end = Instant::now() + self.longest_wait;
        loop {
            match if alone { file.try_lock() } else { file.try_lock_shared() } {
                Ok(()) => return Ok(file),
                Err(TryLockError::Error(error)) => return Err(Error::storage(&path, &error)),
                Err(TryLockError::WouldBlock) if Instant::now() >= end => return Err(Error::Busy(format!("{}: another program holds the ledger", path.display()))),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// Gives the files of the chain in their order. The caller holds the lock, so no line is half written by a program that runs.
    fn segments(&self) -> Result<Vec<Segment>> {
        let fail = |error: std::io::Error| Error::storage(&self.folder, &error);
        let mut segments = Vec::new();
        for entry in std::fs::read_dir(&self.folder).map_err(fail)? {
            let entry = entry.map_err(fail)?;
            let name = entry.file_name();
            let number = name.to_str().and_then(|name| name.strip_prefix("ledger-")?.strip_suffix(".jsonl")?.parse::<u64>().ok());
            // A name of another form (a copy that a person made) is not a file of the chain.
            if let Some(mut segment) = number.map(|number| Segment::at(&self.folder, number)).filter(|segment| segment.path.file_name() == Some(&name)) {
                segment.bytes = std::fs::metadata(&segment.path).map_err(|error| Error::storage(&segment.path, &error))?.len();
                segments.push(segment);
            }
        }
        segments.sort_by_key(|segment| segment.number);
        Ok(segments)
    }

    /// Gives the files as they are when nobody writes. A folder that does not exist has none, and is not made.
    pub(crate) fn snapshot(&self) -> Result<Vec<Segment>> {
        if !self.folder.try_exists().map_err(|error| Error::storage(&self.folder, &error))? {
            return Ok(Vec::new());
        }
        let read_only = |error: &std::io::Error| matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem);
        // Nobody can write to a copy on a disk that is read-only, so it needs no lock.
        let locked = OpenOptions::new().create(true).truncate(false).write(true).open(self.folder.join("ledger.lock"));
        let _lock = if locked.is_err_and(|error| read_only(&error)) { None } else { Some(self.lock(false)?) };
        self.segments()
    }

    /// Gives the newest line. None: there is no entry yet.
    pub fn head(&self) -> Result<Option<Head>> {
        Ok(last_of(&self.snapshot()?)?.0)
    }

    /// Gives at most `limit` lines that `keep` wants, the newest first, from before the line `before`.
    pub fn read(&self, before: Option<u64>, limit: usize, keep: impl Fn(&Line) -> bool) -> Result<Found> {
        let mut found = Found::default();
        for segment in self.snapshot()?.iter().rev() {
            for piece in segment.read_from(0)?.split(|byte| *byte == b'\n').rev().filter(|piece| !piece.is_empty()) {
                if found.lines.len() >= limit {
                    return Ok(found);
                }
                match Line::read(piece) {
                    Some(line) if before.is_none_or(|before| line.sequence < before) && keep(&line) => found.lines.push(line),
                    Some(_) => {}
                    None => found.unreadable += 1,
                }
            }
        }
        Ok(found)
    }
}

/// Gives the kind of a failure without its path. Why: the reason goes into the ledger, and a path can hold the name of a person.
fn error_kind(error: &Error) -> &'static str {
    match error {
        Error::Refused(_) => "refused",
        Error::Busy(_) => "busy",
        Error::Storage(_) => "storage",
    }
}

/// Gives the last good line of the chain, and the end of the newest file.
fn last_of(segments: &[Segment]) -> Result<(Option<Head>, End)> {
    let Some((newest, older)) = segments.split_last() else { return Ok((None, End::of(&[]))) };
    let end = newest.end()?;
    if end.last.is_some() {
        return Ok((end.last.clone(), end));
    }
    // A crash can leave a new file with no line in it yet.
    for segment in older.iter().rev() {
        if let Some(head) = segment.end()?.last {
            return Ok((Some(head), end));
        }
    }
    Ok((None, end))
}

/// Adds `bytes` at the end of the file and waits until the disk has them.
fn write_through(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_data()
}

/// Waits until the disk has the name of a new file. Why: without it a power failure can lose the whole file.
fn keep_name(folder: &Path) -> std::io::Result<()> {
    if cfg!(unix) { File::open(folder)?.sync_all() } else { Ok(()) }
}
