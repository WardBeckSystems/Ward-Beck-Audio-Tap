// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cache folder: what it holds of a recording, whether that is whole and still of the same source, and its size.
//!
//! ```text
//! <cache>/<UUID>-<SHA-256 of the audio>/record.json      what is there, and the source that it was made from
//!                                       peaks-256.dat …  the peak files (peaks.rs)
//!                                       picture.png      the waveform picture
//!                                       listening.opus   the listening proxy
//! ```
//!
//! - All of it can be deleted at any time. Nothing here is the only copy of anything.
//! - A file is written under another name and then given its own, and `record.json` comes last, with the length and the
//!   checksum of each file. So a file that was cut short or damaged is found when it is first read, and is made again.
//! - Only files with these names in folders with such a name are ever deleted: a cache folder that is set to a folder with
//!   other things in it loses nothing.

use crate::peaks::LEVELS;
use crate::wave::{is_checksum, Source, Witness};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

/// The form of the files. A cache of another form is made again.
const FORM: u64 = 1;
const RECORD: &str = "record.json";
pub const PICTURE: &str = "picture.png";
pub const LISTENING: &str = "listening.opus";
/// The end of the name of a file that is being written.
const UNFINISHED: &str = "unfinished";
/// How often the time of the last use is written.
const USE_STEP: Duration = Duration::from_secs(60);

/// Gives the name of the peak file of a zoom level.
pub fn peaks_name(samples_per_point: u32) -> String {
    format!("peaks-{samples_per_point}.dat")
}

/// The recording that a part of the cache belongs to: its UUID (Universally Unique Identifier) and the checksum of its audio.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub identifier: Uuid,
    pub checksum: String,
}

impl Key {
    fn folder_name(&self) -> String {
        format!("{}-{}", self.identifier, self.checksum)
    }

    /// Reads the name of a folder. None: this cache did not make it.
    fn from_folder_name(name: &str) -> Option<Key> {
        let (identifier, checksum) = (name.get(..36)?, name.get(37..)?);
        let key = Key { identifier: Uuid::try_parse(identifier).ok()?, checksum: checksum.to_string() };
        (is_checksum(checksum) && key.folder_name() == name).then_some(key)
    }
}

/// The length and the checksum of one file of the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub length: u64,
    pub checksum: String,
}

/// What `record.json` says.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub source: Witness,
    pub sample_rate: u32,
    pub channels: usize,
    pub frames: u64,
    pub parts: HashMap<String, Part>,
    /// The bit rate that the listening proxy was asked to have.
    pub bit_rate: u32,
    /// Why there is no listening proxy and never will be. None: it is there or it is still to be made.
    pub no_listening: Option<String>,
}

impl Record {
    fn json(&self) -> Value {
        let parts: Map<String, Value> = self.parts.iter().map(|(name, part)| (name.clone(), json!({"length": part.length, "sha256": part.checksum}))).collect();
        json!({
            "form": FORM,
            "source": {"path": self.source.path.to_string_lossy(), "length": self.source.length, "modified_nanoseconds": self.source.modified},
            "sample_rate": self.sample_rate, "channels": self.channels, "frames": self.frames,
            "bit_rate": self.bit_rate, "no_listening": self.no_listening, "files": parts,
        })
    }

    fn from_json(saved: &Value) -> Option<Record> {
        let source = &saved["source"];
        let part = |(name, part): (&String, &Value)| Some((name.clone(), Part { length: part["length"].as_u64()?, checksum: part["sha256"].as_str()?.to_string() }));
        (saved["form"].as_u64()? == FORM).then_some(())?;
        Some(Record {
            source: Witness { path: source["path"].as_str()?.into(), length: source["length"].as_u64()?, modified: source["modified_nanoseconds"].as_u64()? },
            sample_rate: u32::try_from(saved["sample_rate"].as_u64()?).ok()?,
            channels: usize::try_from(saved["channels"].as_u64()?).ok()?,
            frames: saved["frames"].as_u64()?,
            parts: saved["files"].as_object()?.iter().map(part).collect::<Option<_>>()?,
            bit_rate: u32::try_from(saved["bit_rate"].as_u64()?).ok()?,
            no_listening: saved["no_listening"].as_str().map(String::from),
        })
    }

    /// Tells if this was made from `source` as it is now. A moved file is the same one: only its length and its time count.
    pub fn is_of(&self, source: &Source) -> bool {
        (self.source.length, self.source.modified) == (source.witness.length, source.witness.modified)
    }
}

/// Counts the length and the checksum of a file while it is written.
pub struct PartWriter {
    file: std::io::BufWriter<File>,
    checksum: Sha256,
    length: u64,
}

impl Write for PartWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(bytes)?;
        self.checksum.update(bytes);
        self.length += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Gives a finished checksum as text.
pub fn checksum_text(checksum: Sha256) -> String {
    checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The cache folder.
pub struct Cache {
    pub folder: PathBuf,
    /// The files that were found whole, with the length and time that they had. Why: a file is checked once, not at each read.
    whole: Mutex<HashMap<PathBuf, (u64, SystemTime)>>,
}

impl Cache {
    pub fn new(folder: PathBuf) -> Cache {
        Cache { folder, whole: Mutex::new(HashMap::new()) }
    }

    fn folder_of(&self, key: &Key) -> PathBuf {
        self.folder.join(key.folder_name())
    }

    /// Makes the folder of a recording. An error: the cache folder is a link, or another user can write to it.
    pub fn make_folder(&self, key: &Key) -> Result<(), String> {
        if !wbs_common::claim_private_folder(&self.folder) {
            return Err("the cache folder cannot be made, or another user can write to it".into());
        }
        let folder = self.folder_of(key);
        std::fs::create_dir_all(&folder).map_err(|error| format!("the cache cannot be written: {error}"))?;
        // Only this user can listen to it: the folder of the recording can be closed to others.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    /// Gives what the cache says that it has of a recording. None: nothing, or a record that cannot be read.
    pub fn record(&self, key: &Key) -> Option<Record> {
        let text = std::fs::read_to_string(self.folder_of(key).join(RECORD)).ok()?;
        Record::from_json(&serde_json::from_str(&text).ok()?)
    }

    /// Starts the file `name` of a recording.
    pub fn create(&self, key: &Key, name: &str) -> std::io::Result<PartWriter> {
        let file = File::create(self.folder_of(key).join(format!("{name}.{UNFINISHED}")))?;
        Ok(PartWriter { file: std::io::BufWriter::with_capacity(1 << 16, file), checksum: Sha256::new(), length: 0 })
    }

    /// Finishes the file `name`: it is on the disk, then it gets its name.
    pub fn keep(&self, key: &Key, name: &str, mut part: PartWriter) -> std::io::Result<Part> {
        part.file.flush()?;
        part.file.get_ref().sync_all()?;
        let path = self.folder_of(key).join(name);
        std::fs::rename(path.with_file_name(format!("{name}.{UNFINISHED}")), &path)?;
        Ok(Part { length: part.length, checksum: checksum_text(part.checksum) })
    }

    /// Writes the record of a recording. Why last: what it names is there and whole.
    pub fn save_record(&self, key: &Key, record: &Record) -> std::io::Result<()> {
        let mut file = self.create(key, RECORD)?;
        file.write_all(record.json().to_string().as_bytes())?;
        self.keep(key, RECORD, file).map(|_| ())
    }

    /// Opens the file `name` of a recording after a check that it is whole. An error: it is missing or damaged.
    pub fn open(&self, key: &Key, name: &str, part: &Part) -> Result<File, String> {
        let path = self.folder_of(key).join(name);
        let fail = |error: std::io::Error| format!("{name}: {error}");
        let mut file = File::open(&path).map_err(fail)?;
        let metadata = file.metadata().map_err(fail)?;
        let seen = (metadata.len(), metadata.modified().map_err(fail)?);
        if self.whole.lock().unwrap_or_else(PoisonError::into_inner).get(&path) != Some(&seen) {
            let mut checksum = Sha256::new();
            let mut bytes = vec![0u8; 1 << 20];
            loop {
                match file.read(&mut bytes).map_err(fail)? {
                    0 => break,
                    count => checksum.update(&bytes[..count]),
                }
            }
            if seen.0 != part.length || checksum_text(checksum) != part.checksum {
                return Err(format!("{name} is damaged"));
            }
            std::io::Seek::rewind(&mut file).map_err(fail)?;
            self.whole.lock().unwrap_or_else(PoisonError::into_inner).insert(path, seen);
        }
        self.note_use(key);
        Ok(file)
    }

    /// Notes that a recording was used now, by the time of its record. Why: what was not used for the longest time goes first.
    fn note_use(&self, key: &Key) {
        let path = self.folder_of(key).join(RECORD);
        let last = std::fs::metadata(&path).and_then(|metadata| metadata.modified());
        if last.is_ok_and(|last| last.elapsed().is_ok_and(|since| since > USE_STEP)) {
            let _ = File::options().append(true).open(&path).and_then(|file| file.set_modified(SystemTime::now()));
        }
    }

    /// Gives every recording in the cache with its size in bytes and the time of its last use.
    pub fn contents(&self) -> Vec<(Key, u64, SystemTime)> {
        let Ok(entries) = std::fs::read_dir(&self.folder) else { return Vec::new() };
        entries
            .flatten()
            .filter_map(|entry| {
                let key = Key::from_folder_name(entry.file_name().to_str()?)?;
                let files: Vec<_> = std::fs::read_dir(entry.path()).ok()?.flatten().filter_map(|file| Some((file.file_name(), file.metadata().ok()?))).collect();
                let size = files.iter().map(|(_, metadata)| metadata.len()).sum();
                let used = files.iter().filter(|(name, _)| name == RECORD).find_map(|(_, metadata)| metadata.modified().ok());
                Some((key, size, used.unwrap_or(SystemTime::UNIX_EPOCH)))
            })
            .collect()
    }

    /// Deletes what the cache made of a recording. A file that it did not make stays, and so does its folder then.
    pub fn delete(&self, key: &Key) {
        let folder = self.folder_of(key);
        self.whole.lock().unwrap_or_else(PoisonError::into_inner).retain(|path, _| !path.starts_with(&folder));
        // The record first: files without one are never used.
        let names = [RECORD, PICTURE, LISTENING].into_iter().map(String::from).chain(LEVELS.map(peaks_name));
        for name in names {
            let _ = std::fs::remove_file(folder.join(&name));
            let _ = std::fs::remove_file(folder.join(format!("{name}.{UNFINISHED}")));
        }
        let _ = std::fs::remove_dir(&folder);
    }

    /// Deletes the files of a recording that were not finished, and its folder when nothing is left in it.
    pub fn delete_unfinished(&self, key: &Key) {
        if self.record(key).is_none() {
            return self.delete(key);
        }
        for name in [RECORD, PICTURE, LISTENING].into_iter().map(String::from).chain(LEVELS.map(peaks_name)) {
            let _ = std::fs::remove_file(self.folder_of(key).join(format!("{name}.{UNFINISHED}")));
        }
    }

    /// Tells if there is anything of a recording in the cache.
    pub fn has_anything(&self, key: &Key) -> bool {
        let folder = self.folder_of(key);
        [RECORD, PICTURE, LISTENING].into_iter().map(String::from).chain(LEVELS.map(peaks_name)).any(|name| folder.join(name).exists())
    }

    /// Tells if the file `name` of a recording is there.
    pub fn has(&self, key: &Key, name: &str) -> bool {
        self.folder_of(key).join(name).exists()
    }

    /// Makes room for `needed` more bytes of `key` below `limit`: it deletes the other recordings that were not used for
    /// the longest time and that `may_go` allows.
    pub fn make_room(&self, key: &Key, needed: u64, limit: u64, may_go: impl Fn(&Key) -> bool) -> Room {
        let mut contents = self.contents();
        contents.sort_by_key(|(_, _, used)| *used);
        let mut total: u64 = contents.iter().map(|(_, size, _)| size).sum();
        // What can never fit takes the place of nothing.
        let own: u64 = contents.iter().filter(|(other, ..)| other == key).map(|(_, size, _)| size).sum();
        if own.saturating_add(needed) > limit {
            return Room::Never;
        }
        for (other, size, _) in contents.iter().filter(|(other, ..)| other != key) {
            if total + needed <= limit {
                break;
            }
            if may_go(other) {
                self.delete(other);
                total -= size;
            }
        }
        if total + needed <= limit { Room::Made } else { Room::Full }
    }
}

/// Whether something fits into the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    Made,
    /// What is there has to stay.
    Full,
    /// It is larger than the limit.
    Never,
}

/// Tells if the cache folder is a place where the proxies of `source` can go: not beside it and not around it.
pub fn is_apart(cache: &Path, source: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let (cache, source) = (real(cache), real(source));
    !source.starts_with(&cache) && cache.parent() != source.parent() && Some(cache.as_path()) != source.parent()
}

/// Gives the free space of the disk of `folder` in bytes. None: this system does not tell it here.
pub fn free_space(folder: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        // SAFETY: `path` ends in a zero byte, and `statvfs` fills `answer` when it gives 0.
        let answer = unsafe {
            let mut answer: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(path.as_ptr(), &mut answer) == 0).then_some(answer)
        }?;
        #[allow(clippy::unnecessary_cast)] // The widths of these fields are different on different systems.
        Some(answer.f_bavail as u64 * answer.f_frsize as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        None
    }
}
