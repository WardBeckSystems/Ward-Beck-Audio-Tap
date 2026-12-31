// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Where a tier keeps its files.
//!
//! `Shelf` is all that a move needs of a store. The only one is a folder: a second disk, or a network folder that the system has
//! connected. Another kind of store would be another `Shelf` and a line in `shelf_of`; which one, and what it may cost, is for the
//! owner to say.
//!
//! A tier has a mark in its folder, with the UUID (Universally Unique Identifier) of the tier. Why: when a disk is not connected its
//! mount point is an empty folder on the system disk, and a copy into it would fill that disk and be gone when the real one is back.

use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;
use wbs_asset_catalogue::{Error, Result, StorageTier};

/// The mark of a tier in its folder.
pub const MARK_NAME: &str = ".wbs-storage-tier.json";
const MARK_SCHEMA: &str = "wbs-storage-tier/1";
/// The longest mark that is read.
const LONGEST_MARK: u64 = 4096;
/// Where the copies are that are not finished, one folder for each move.
const WORK_FOLDER: &str = ".wbs-moving";
/// The ending of a copy that is not finished: no search for recordings takes it for one.
const PARTIAL_ENDING: &str = ".partial";
/// How often a folder is made again when another computer takes the one around it away.
const MOST_TRIES: usize = 20;
/// The size of one write.
const PIECE: usize = 1 << 20;

/// What a copy keeps of the old file beside its content.
#[derive(Debug, Clone, Copy)]
pub struct Original {
    pub is_read_only: bool,
    pub changed: Option<SystemTime>,
}

/// The size of a disk and what is free on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub bytes: u64,
    pub free: u64,
}

impl Room {
    /// Tells whether `more` bytes keep the disk at or below the limit.
    fn check(self, more: u64, most_full_percent: Option<u8>) -> std::result::Result<(), String> {
        if more > self.free {
            return Err(format!("{} bytes are free, and the files have {more}", self.free));
        }
        let Some(percent) = most_full_percent else { return Ok(()) };
        let used = u128::from(self.bytes - self.free.min(self.bytes)) + u128::from(more);
        if used * 100 > u128::from(self.bytes) * u128::from(percent) {
            return Err(format!("with {more} bytes more it would be more than {percent} % full"));
        }
        Ok(())
    }
}

/// A store of files for one tier. A set is the files of one asset: they come into the store together or not at all.
pub trait Shelf {
    /// Fails when the store cannot be reached now, or is another one.
    fn check_connected(&self) -> Result<()>;
    /// Fails when `bytes` more do not fit, or would make it fuller than the tier allows.
    fn check_room(&self, bytes: u64) -> Result<()>;
    /// Makes an empty place for the files of a move. What an earlier try of this move left there goes.
    fn begin(&self, work: &str) -> Result<()>;
    /// Copies one file into the place of the move. It is in the store, and not only on its way, when this returns.
    fn put(&self, work: &str, name: &str, content: &mut dyn Read, original: Original) -> Result<()>;
    /// Opens a file in the place of the move, to be read back from the store itself.
    fn read_back(&self, work: &str, name: &str) -> Result<Box<dyn Read>>;
    /// Gives the files of a move their place as `set`, all together. False: the set is there already, and nothing changed.
    fn finish(&self, work: &str, set: &str) -> Result<bool>;
    /// Takes away what is in the place of the move.
    fn discard(&self, work: &str);
    /// Gives the names of the files of a set. None: there is no such set.
    fn names(&self, set: &str) -> Result<Option<Vec<String>>>;
    /// Opens a file of a set, to be read from the store itself.
    fn read(&self, set: &str, name: &str) -> Result<Box<dyn Read>>;
    /// Where a program of this computer finds a file of a set.
    fn path_of(&self, set: &str, name: &str) -> PathBuf;
}

/// Gives the store of a tier.
pub fn shelf_of(tier: &StorageTier) -> Box<dyn Shelf> {
    Box::new(FolderShelf { tier: tier.clone() })
}

/// A tier in a folder.
pub struct FolderShelf {
    tier: StorageTier,
}

/// Reads the mark in `folder`. Ok(None): there is none.
fn read_mark(folder: &Path) -> std::result::Result<Option<String>, String> {
    let path = folder.join(MARK_NAME);
    let mut text = String::new();
    match File::open(&path).and_then(|file| file.take(LONGEST_MARK).read_to_string(&mut text)) {
        Err(error) if [ErrorKind::NotFound, ErrorKind::NotADirectory].contains(&error.kind()) => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
        Ok(_) => {}
    }
    let mark: Value = serde_json::from_str(&text).unwrap_or_default();
    let identifier = mark["tier"].as_str().filter(|_| mark["schema"] == MARK_SCHEMA).and_then(|text| Uuid::parse_str(text).ok());
    identifier.map(|identifier| Some(identifier.to_string())).ok_or_else(|| format!("{}: this is not the mark of a storage tier", path.display()))
}

/// Gives the UUID in the mark of a folder that is to be a tier. It puts a mark there when there is none.
pub fn make_mark(folder: &Path) -> Result<String> {
    let storage = |error: std::io::Error| Error::Storage(format!("{}: {error}", folder.display()));
    if !folder.metadata().map_err(storage)?.is_dir() {
        return Err(Error::Refused(format!("{}: not a folder", folder.display())));
    }
    if let Some(identifier) = read_mark(folder).map_err(Error::Refused)? {
        return Ok(identifier);
    }
    let identifier = Uuid::now_v7().to_string();
    let beside = folder.join(format!("{MARK_NAME}.{identifier}{PARTIAL_ENDING}"));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&beside).map_err(storage)?;
    let written = file.write_all(format!("{}\n", json!({"schema": MARK_SCHEMA, "tier": identifier})).as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| wbs_ingest::rename_new(&beside, &folder.join(MARK_NAME))) {
        let _ = std::fs::remove_file(&beside);
        // Another program can have been faster: then its mark counts.
        return read_mark(folder).ok().flatten().ok_or_else(|| storage(error));
    }
    wbs_ingest::settle_folder(folder);
    Ok(identifier)
}

/// Lets the computer forget what it has in memory of a file, so that the next read comes from the disk.
fn forget(file: &File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the file is open. The call is advice, and a refusal changes nothing.
        unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = file;
}

/// Gives the size of the disk of `folder` and what is free. None: this system does not tell.
#[cfg(unix)]
fn room_in(folder: &Path) -> Option<Room> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: the text ends with a zero, and the call fills the structure when it gives zero.
    let disk = unsafe {
        let mut disk: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(folder.as_ptr(), &mut disk) == 0).then_some(disk)
    }?;
    let blocks = |count: u64| count.saturating_mul(disk.f_frsize as u64);
    // The blocks that only the superuser may fill count for nobody here.
    let kept_back = (disk.f_bfree as u64).saturating_sub(disk.f_bavail as u64);
    Some(Room { bytes: blocks((disk.f_blocks as u64).saturating_sub(kept_back)), free: blocks(disk.f_bavail as u64) })
}

#[cfg(not(unix))]
fn room_in(_: &Path) -> Option<Room> {
    None
}

/// Checks that a name is one name, and leads to no other folder.
fn checked(name: &str) -> Result<&str> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(name),
        _ => Err(Error::Refused(format!("{name}: not the name of a file"))),
    }
}

impl FolderShelf {
    pub fn room(&self) -> Option<Room> {
        room_in(&self.tier.folder)
    }

    pub fn of(tier: &StorageTier) -> FolderShelf {
        FolderShelf { tier: tier.clone() }
    }

    fn failure(&self, what: &str, error: impl std::fmt::Display) -> Error {
        Error::Storage(format!("the tier {}: {what}: {error}", self.tier.name))
    }

    fn work(&self, work: &str) -> Result<PathBuf> {
        Ok(self.tier.folder.join(WORK_FOLDER).join(checked(work)?))
    }

    fn partial(&self, work: &str, name: &str) -> Result<PathBuf> {
        Ok(self.work(work)?.join(format!("{}{PARTIAL_ENDING}", checked(name)?)))
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Read>> {
        let file = File::open(path).map_err(|error| self.failure(&path.display().to_string(), error))?;
        forget(&file);
        Ok(Box::new(file))
    }

    fn write(&self, path: &Path, content: &mut dyn Read, original: Original) -> Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|error| self.failure("a file cannot be made", error))?;
        let (mut piece, mut written) = (vec![0; PIECE], 0u64);
        loop {
            let count = match content.read(&mut piece) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(Error::Storage(format!("the old copy cannot be read after {written} bytes: {error}"))),
            };
            file.write_all(&piece[..count]).map_err(|error| self.failure(&format!("it cannot be written after {written} bytes"), error))?;
            written += count as u64;
        }
        // A disk that keeps no times or permissions can refuse them: the content is what counts.
        if let Some(changed) = original.changed {
            let _ = file.set_modified(changed);
        }
        if original.is_read_only {
            if let Ok(mut permissions) = file.metadata().map(|metadata| metadata.permissions()) {
                permissions.set_readonly(true);
                let _ = file.set_permissions(permissions);
            }
        }
        file.sync_all().map_err(|error| self.failure("the disk did not take the copy", error))?;
        forget(&file);
        Ok(())
    }
}

impl Shelf for FolderShelf {
    fn check_connected(&self) -> Result<()> {
        let away = |reason: String| Err(Error::Storage(format!("the tier {} is not connected: {reason}", self.tier.name)));
        match read_mark(&self.tier.folder) {
            Ok(Some(identifier)) if identifier == self.tier.identifier => Ok(()),
            Ok(Some(_)) => away(format!("{} is another tier", self.tier.folder.display())),
            Ok(None) => away(format!("its mark is not in {}", self.tier.folder.display())),
            Err(reason) => away(reason),
        }
    }

    fn check_room(&self, bytes: u64) -> Result<()> {
        match self.room() {
            Some(room) => room.check(bytes, self.tier.most_full_percent).map_err(|reason| self.failure("it is full", reason)),
            None if self.tier.most_full_percent.is_some() => Err(self.failure("nobody can tell how full it is", "this system or this disk does not say it")),
            None => Ok(()),
        }
    }

    fn begin(&self, work: &str) -> Result<()> {
        self.check_connected()?;
        self.discard(work);
        let folder = self.work(work)?;
        let make = || {
            match std::fs::create_dir(self.tier.folder.join(WORK_FOLDER)) {
                Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
                _ => std::fs::create_dir(&folder),
            }
        };
        // Another computer that uses the tier can take the empty folder of the moves away between the two.
        let mut made = make();
        for _ in 0..MOST_TRIES {
            if !made.as_ref().is_err_and(|error| error.kind() == ErrorKind::NotFound) {
                break;
            }
            made = make();
        }
        made.map_err(|error| self.failure("a folder cannot be made", error))
    }

    fn put(&self, work: &str, name: &str, content: &mut dyn Read, original: Original) -> Result<()> {
        self.write(&self.partial(work, name)?, content, original)
    }

    fn read_back(&self, work: &str, name: &str) -> Result<Box<dyn Read>> {
        self.open(&self.partial(work, name)?)
    }

    fn finish(&self, work: &str, set: &str) -> Result<bool> {
        self.check_connected()?;
        let folder = self.work(work)?;
        let failed = |error: std::io::Error| self.failure("the copy cannot get its name", error);
        for entry in std::fs::read_dir(&folder).map_err(failed)? {
            let path = entry.map_err(failed)?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if let Some(name) = name.strip_suffix(PARTIAL_ENDING) {
                wbs_ingest::rename_new(&path, &folder.join(name)).map_err(failed)?;
            }
        }
        wbs_ingest::settle_folder(&folder);
        match wbs_ingest::rename_new(&folder, &self.tier.folder.join(checked(set)?)) {
            Ok(()) => {
                wbs_ingest::settle_folder(&self.tier.folder);
                wbs_ingest::settle_folder(&self.tier.folder.join(WORK_FOLDER));
                Ok(true)
            }
            Err(error) if [ErrorKind::AlreadyExists, ErrorKind::DirectoryNotEmpty].contains(&error.kind()) => Ok(false),
            Err(error) => Err(failed(error)),
        }
    }

    fn discard(&self, work: &str) {
        if let Ok(folder) = self.work(work) {
            let _ = std::fs::remove_dir_all(folder);
        }
        // Only when it is empty.
        let _ = std::fs::remove_dir(self.tier.folder.join(WORK_FOLDER));
    }

    fn names(&self, set: &str) -> Result<Option<Vec<String>>> {
        let folder = self.tier.folder.join(checked(set)?);
        let failed = |error: std::io::Error| self.failure(&folder.display().to_string(), error);
        let entries = match std::fs::read_dir(&folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            entries => entries.map_err(failed)?,
        };
        entries.map(|entry| Ok(entry.map_err(failed)?.file_name().to_string_lossy().into_owned())).collect::<Result<Vec<String>>>().map(Some)
    }

    fn read(&self, set: &str, name: &str) -> Result<Box<dyn Read>> {
        self.open(&self.path_of(checked(set)?, checked(name)?))
    }

    fn path_of(&self, set: &str, name: &str) -> PathBuf {
        self.tier.folder.join(set).join(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_counts_what_is_there_and_what_comes() {
        let room = Room { bytes: 1000, free: 200 };
        assert_eq!(room.check(100, Some(90)), Ok(()));
        assert!(room.check(101, Some(90)).unwrap_err().contains("more than 90 %"));
        assert_eq!(room.check(200, None), Ok(()));
        assert!(room.check(201, None).unwrap_err().contains("200 bytes are free"));
    }

    #[test]
    fn a_name_leads_to_no_other_folder() {
        for name in ["..", ".", "", "a/b", "/a", "../a"] {
            assert!(checked(name).is_err(), "{name}");
        }
        assert!(checked("take (2).wav").is_ok() && checked("..wav").is_ok());
    }
}
