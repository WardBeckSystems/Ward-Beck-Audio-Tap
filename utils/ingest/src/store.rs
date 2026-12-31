// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A store: the folder that imported files go into.
//!
//! ```text
//!   <store>/<name>, <store>/<name>.json                an asset and its record
//!   <store>/Quarantine/<name> and <name>.json          a file with a fault, and the reasons
//!                                                      until a person takes it out (release.rs)
//!   <store>/.wbs-import/<uuid>.partial, <uuid>.json    a copy at work, and its record before it is placed
//!   <store>/.wbs-import/lock                           held while a Tap has the store open
//! ```
//!
//! docs/METADATA-IN-FILES.md has the names of all the files beside a recording, so that none takes the place of another.
//!
//! The order at the end is: the record in `.wbs-import`, then the file gets its name, then the record. So a stop at any
//! moment leaves either a part that is removed, or a whole and verified file whose record is put beside it at the next open.

use crate::copy::{check_space, checksums_of, copy_bytes, disk_failure, rename_new, settle_folder, Checksums, Control, Failure, Partial, PARTIAL_ENDING};
use crate::folders::Allowed;
use crate::headers::Headers;
use crate::hooks::Hooks;
use crate::index::{entries_in, read_record, search, Entry, Found};
use crate::names::{safe_name, split_ending};
use crate::record::{check_seal, embedded_identifier, record_path, Asset, IdentifierFrom, Origin, Record, State, Way, SCHEMA};
use crate::source::Source;
use crate::upload::Upload;
use crate::wave::read_headers;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// The folder of the files with a fault.
pub const QUARANTINE_FOLDER: &str = "Quarantine";
const WORK_FOLDER: &str = ".wbs-import";
const RECORD_ENDING: &str = "json";
/// The most names that are tried for one file.
const MOST_NAMES: usize = 10_000;

/// What became of a file.
#[derive(Debug)]
pub enum Outcome {
    /// It is in the store or in the quarantine (`record.state`), at this path.
    Arrived(Box<Record>, PathBuf),
    /// The store has it already. Nothing was added.
    AlreadyThere {
        uuid: Uuid,
        file: String,
        state: State,
        /// The audio is the same, and something else in the file is not.
        headers_differ: bool,
    },
}

/// A file in the quarantine.
#[derive(Clone, Debug, PartialEq)]
pub struct Quarantined {
    pub uuid: Uuid,
    pub path: PathBuf,
    /// The name that it had where it came from.
    pub source_name: String,
}

/// An open store. While it is open, no other Tap can open it.
pub struct Store {
    folder: PathBuf,
    work: PathBuf,
    /// The bytes that an import leaves free on the disk.
    reserve_bytes: u64,
    entries: Mutex<Vec<Entry>>,
    _lock: File,
}

/// Makes the folder when it is not there. A link in its place is an error.
fn make_folder(folder: &Path) -> Result<(), Failure> {
    match std::fs::create_dir(folder) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(disk_failure(folder)(error)),
        _ => {}
    }
    let metadata = folder.symlink_metadata().map_err(disk_failure(folder))?;
    if metadata.is_dir() { Ok(()) } else { Err(Failure::Failed(format!("{}: not a folder", folder.display()))) }
}

impl Store {
    /// Opens the store at `asked`, when the owner allowed it: clears what a stop left, and reads the records.
    pub fn open(allowed: &Allowed, asked: &Path, reserve_bytes: u64) -> Result<Store, Failure> {
        let folder = allowed.store(asked).map_err(Failure::Refused)?;
        let work = folder.join(WORK_FOLDER);
        make_folder(&work)?;
        let lock_path = work.join("lock");
        let lock = File::options().create(true).truncate(false).write(true).open(&lock_path).map_err(disk_failure(&lock_path))?;
        lock.try_lock().map_err(|error| Failure::Failed(format!("{}: another Audio Tap has this store open, or the disk has no locks ({error})", folder.display())))?;
        let store = Store { folder, work, reserve_bytes, entries: Mutex::default(), _lock: lock };
        store.clear_work()?;
        let quarantine = store.folder_of(State::Quarantined);
        // Two folders can have a file of the same name, so the state in the record says which one it is.
        let mut entries = entries_in(&store.folder);
        entries.retain(|entry| entry.state == State::Imported);
        // A stop during a release can leave the old record without its file.
        entries.extend(entries_in(&quarantine).into_iter().filter(|entry| entry.state == State::Quarantined && quarantine.join(&entry.file).exists()));
        *store.entries() = entries;
        Ok(store)
    }

    pub fn folder(&self) -> &Path { &self.folder }

    /// Gives the number of assets, without those in the quarantine.
    pub fn count(&self) -> usize {
        self.entries().iter().filter(|entry| entry.state == State::Imported).count()
    }

    /// Finds the assets whose headers and names have every word of `words`.
    pub fn search(&self, words: &str, most: usize) -> Vec<Found> {
        search(&self.entries(), words, most)
    }

    /// Gives each file in the quarantine, with the reasons in its record.
    pub fn quarantined(&self) -> Vec<(Quarantined, Vec<String>)> {
        let entries: Vec<Entry> = self.entries().iter().filter(|entry| entry.state == State::Quarantined).cloned().collect();
        let of = |entry: Entry| {
            let path = self.path_of(&entry);
            let reasons = read_record(&record_path(&path)).map(|record| record.reasons).unwrap_or_default();
            (Quarantined { uuid: entry.uuid, path, source_name: entry.source_name }, reasons)
        };
        entries.into_iter().map(of).collect()
    }

    /// Gives the record of an asset.
    pub fn record(&self, uuid: &Uuid) -> Option<Record> {
        let path = self.entries().iter().find(|entry| entry.uuid == *uuid).map(|entry| self.path_of(entry))?;
        read_record(&record_path(&path))
    }

    pub(crate) fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn folder_of(&self, state: State) -> PathBuf {
        match state {
            State::Imported => self.folder.clone(),
            State::Quarantined => self.folder.join(QUARANTINE_FOLDER),
        }
    }

    pub(crate) fn path_of(&self, entry: &Entry) -> PathBuf {
        self.folder_of(entry.state).join(&entry.file)
    }

    /// Clears what a stop left. Only files with the names that this makes are touched.
    fn clear_work(&self) -> Result<(), Failure> {
        let mut left: BTreeMap<Uuid, Vec<PathBuf>> = BTreeMap::new();
        for entry in std::fs::read_dir(&self.work).map_err(disk_failure(&self.work))?.flatten() {
            let path = entry.path();
            let identifier = path.file_stem().and_then(|stem| Uuid::parse_str(stem.to_str()?).ok());
            if let Some(identifier) = identifier.filter(|_| [PARTIAL_ENDING, RECORD_ENDING].iter().any(|ending| path.extension().is_some_and(|found| found == *ending))) {
                left.entry(identifier).or_default().push(path);
            }
        }
        for paths in left.values() {
            // A record alone: its file got its name, and the stop came before the record got its own.
            if let [path] = &paths[..] {
                self.finish_record(path);
            }
            for path in paths {
                let _ = std::fs::remove_file(path);
            }
        }
        Ok(())
    }

    /// Puts a record beside its file, when that is really the file it was made for.
    fn finish_record(&self, path: &Path) {
        let Some(record) = read_record(path).filter(|record| Path::new(&record.file).file_name() == Some(record.file.as_ref())) else { return };
        let file = self.folder_of(record.state).join(&record.file);
        let is_file = file.symlink_metadata().is_ok_and(|metadata| metadata.is_file());
        if is_file && checksums_of(&file, None, &Control::default()).is_ok_and(|checksums| checksums.file == record.asset.file_sha256) {
            let _ = rename_new(path, &record_path(&file));
        }
    }

    /// Imports a file of a source folder.
    pub fn import(&self, source: &Source, hooks: &Hooks, control: &Control) -> Result<Outcome, Failure> {
        check_space(&self.folder, source.bytes, self.reserve_bytes)?;
        let mut partial = Partial::create(&self.work)?;
        let checksum = copy_bytes(&mut &source.file, &mut partial.file, source.bytes, control)?;
        source.check_unchanged()?;
        let origin = Origin { way: Way::Folder, name: source.name(), path: Some(source.path.to_string_lossy().into_owned()), modified_unix_seconds: source.modified() };
        self.admit(partial, &checksum, origin, hooks, control)
    }

    /// Starts an upload of `bytes` bytes. `checksum` is the SHA-256 (Secure Hash Algorithm, 256 bits) of the file, when the sender knows it.
    pub fn begin_upload(&self, name: &str, bytes: u64, checksum: Option<String>) -> Result<Upload, Failure> {
        check_space(&self.folder, bytes, self.reserve_bytes)?;
        Upload::new(Partial::create(&self.work)?, name, bytes, checksum)
    }

    /// Imports an upload that has all its bytes.
    pub fn import_upload(&self, upload: Upload, hooks: &Hooks, control: &Control) -> Result<Outcome, Failure> {
        let (partial, checksum, name) = upload.finish()?;
        self.admit(partial, &checksum, Origin { way: Way::Upload, name, path: None, modified_unix_seconds: None }, hooks, control)
    }

    /// Takes a copy in: reads it back, reads its headers, looks whether it is there already, asks the gates, and places it.
    fn admit(&self, partial: Partial, expected: &str, origin: Origin, hooks: &Hooks, control: &Control) -> Result<Outcome, Failure> {
        partial.settle()?;
        let mut copy = File::open(&partial.path).map_err(disk_failure(&partial.path))?;
        let bytes = copy.metadata().map_err(disk_failure(&partial.path))?.len();
        let mut headers = read_headers(&mut std::io::BufReader::new(&mut copy), bytes).map_err(disk_failure(&partial.path))?;
        let audio = headers.audio.as_ref().filter(|audio| audio.bytes > 0).map(|audio| (audio.start, audio.bytes));
        let checksums = checksums_of(&partial.path, audio, control)?;
        if checksums.file != expected {
            return Err(Failure::Failed("the copy is not the same as the source: it was removed, and the source was not changed".into()));
        }
        check_seal(&mut headers, checksums.audio.as_deref());
        if let Some(there) = self.already_there(&headers, &checksums, control)? {
            return Ok(there);
        }
        let mut record = self.record_of(headers, checksums, origin);
        let against: Vec<String> = hooks.gates.iter().flat_map(|gate| gate.reasons(&record, &partial.path)).collect();
        record.reasons.extend(against);
        record.warnings = hooks.gates.iter().flat_map(|gate| gate.warnings(&record, &partial.path)).collect();
        if !record.reasons.is_empty() {
            record.state = State::Quarantined;
        }
        // The last moment at which a stop leaves nothing behind.
        if control.stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        let path = self.place(partial, &mut record)?;
        self.entries().push(Entry::of(&record, &record.file));
        for follower in &hooks.followers {
            follower.arrived(&record, &path);
        }
        Ok(Outcome::Arrived(Box::new(record), path))
    }

    /// Looks for the same file, or for a good file with the same audio in the same format.
    ///
    /// Why the file in the store is read again: a person empties a card after the answer "already there". It must be true.
    fn already_there(&self, headers: &Headers, checksums: &Checksums, control: &Control) -> Result<Option<Outcome>, Failure> {
        let is_good = headers.severe().is_empty() && checksums.audio.is_some();
        let same_audio = |entry: &Entry| is_good && entry.state == State::Imported && entry.audio_sha256 == checksums.audio && entry.format == headers.format;
        let same: Vec<Entry> = self.entries().iter().filter(|entry| entry.file_sha256 == checksums.file || same_audio(entry)).cloned().collect();
        for entry in same {
            match checksums_of(&self.path_of(&entry), None, control) {
                Ok(now) if now.file == entry.file_sha256 => {
                    return Ok(Some(Outcome::AlreadyThere { uuid: entry.uuid, file: entry.file, state: entry.state, headers_differ: entry.file_sha256 != checksums.file }));
                }
                Err(Failure::Stopped) => return Err(Failure::Stopped),
                // It is gone, or damaged: then this copy is wanted.
                _ => {}
            }
        }
        Ok(None)
    }

    /// Makes the record. The UUID (Universally Unique Identifier) of the file stays, unless other audio has it already.
    fn record_of(&self, headers: Headers, checksums: Checksums, origin: Origin) -> Record {
        let embedded = embedded_identifier(&headers);
        let refused = embedded.filter(|identifier| self.entries().iter().any(|entry| entry.uuid == *identifier && entry.audio_sha256 != checksums.audio));
        let kept = embedded.filter(|_| refused.is_none());
        Record {
            schema: SCHEMA.into(),
            state: State::Imported,
            reasons: headers.severe(),
            warnings: Vec::new(),
            overrides: Vec::new(),
            file: String::new(),
            asset: Asset {
                uuid: kept.unwrap_or_else(Uuid::now_v7),
                uuid_from: if kept.is_some() { IdentifierFrom::File } else { IdentifierFrom::Import },
                uuid_refused: refused,
                audio_sha256: checksums.audio,
                file_sha256: checksums.file,
            },
            source: origin,
            imported_unix_seconds: now(),
            not_read_only: None,
            headers,
        }
    }

    /// Gives the file and its record their names. A name that is taken is never used: the next one is `<name> (2)`.
    fn place(&self, mut partial: Partial, record: &mut Record) -> Result<PathBuf, Failure> {
        record.not_read_only = partial.make_read_only();
        self.give_name(partial.identifier, record, |path| partial.place(path))
    }

    /// Finds a free name, and gives it with `place`. `identifier` is the name of the record in the work folder.
    pub(crate) fn give_name(&self, identifier: Uuid, record: &mut Record, mut place: impl FnMut(&Path) -> std::io::Result<()>) -> Result<PathBuf, Failure> {
        let folder = self.folder_of(record.state);
        make_folder(&folder)?;
        let name = safe_name(&record.source.name);
        let (stem, ending) = split_ending(&name);
        let waiting = self.work.join(format!("{identifier}.{RECORD_ENDING}"));
        for number in 1..=MOST_NAMES {
            record.file = if number == 1 { name.clone() } else { format!("{stem} ({number}){ending}") };
            let path = folder.join(&record.file);
            // A file with the name of the quarantine would leave no place for the folder. Some disks make no difference between the cases.
            if record.file.eq_ignore_ascii_case(QUARANTINE_FOLDER) {
                continue;
            }
            if path.symlink_metadata().is_ok() || record_path(&path).symlink_metadata().is_ok() {
                continue;
            }
            let placed = write_record(&waiting, record).and_then(|()| place(&path));
            match placed {
                Ok(()) => {
                    // From here the file is in the store. When its record cannot be placed, the next open does it.
                    rename_new(&waiting, &record_path(&path)).map_err(disk_failure(&record_path(&path)))?;
                    settle_folder(&folder);
                    return Ok(path);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => {
                    let _ = std::fs::remove_file(&waiting);
                    return Err(disk_failure(&path)(error));
                }
            }
        }
        let _ = std::fs::remove_file(&waiting);
        Err(Failure::Failed(format!("{name}: {MOST_NAMES} files have this name")))
    }
}

/// Gives the time in seconds since 1970.
pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// Writes a record and waits until the disk has it.
fn write_record(path: &Path, record: &Record) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(&serde_json::to_vec_pretty(record)?)?;
    file.sync_all()
}
