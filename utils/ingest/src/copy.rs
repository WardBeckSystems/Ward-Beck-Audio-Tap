// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The copy: into a file that nobody takes for a finished one, read back, and only then under its own name.

use crate::text::limited;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use uuid::Uuid;

/// The bytes between two looks at the stop.
const PIECE: usize = 1 << 20;
/// The ending of a copy that is not finished.
pub(crate) const PARTIAL_ENDING: &str = "partial";

/// Why nothing came into the store.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The request is not allowed or makes no sense.
    Refused(String),
    /// A person stopped it.
    Stopped,
    /// A disk, or a file that changed.
    Failed(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Refused(why) | Failure::Failed(why) => formatter.write_str(why),
            Failure::Stopped => formatter.write_str("stopped"),
        }
    }
}

/// Makes a `Failure` of a disk error at `path`.
pub(crate) fn disk_failure(path: &Path) -> impl Fn(std::io::Error) -> Failure + '_ {
    move |error| Failure::Failed(format!("{}: {error}", path.display()))
}

/// How another thread stops an import and sees how far it is.
#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    /// The bytes copied and the bytes read back: at the end two times the size of the file.
    pub bytes_done: AtomicU64,
}

impl Control {
    fn step(&self, bytes: usize) -> Result<(), Failure> {
        self.bytes_done.fetch_add(bytes as u64, Ordering::Relaxed);
        if self.stop.load(Ordering::Relaxed) { Err(Failure::Stopped) } else { Ok(()) }
    }
}

/// Gives a finished checksum in small hexadecimal letters.
pub(crate) fn checksum_text(checksum: Sha256) -> String {
    checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Copies `expected` bytes and gives their checksum. A source with fewer or more bytes is an error.
pub(crate) fn copy_bytes(source: &mut impl Read, destination: &mut impl Write, expected: u64, control: &Control) -> Result<String, Failure> {
    let (mut checksum, mut piece, mut copied) = (Sha256::new(), vec![0; PIECE], 0);
    loop {
        control.step(0)?;
        let count = match source.read(&mut piece) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(Failure::Failed(format!("the source cannot be read after {copied} bytes: {error}"))),
        };
        copied += count as u64;
        if copied > expected {
            break;
        }
        checksum.update(&piece[..count]);
        destination.write_all(&piece[..count]).map_err(|error| Failure::Failed(format!("the store cannot be written after {copied} bytes: {error}")))?;
        control.step(count)?;
    }
    if copied == expected { Ok(checksum_text(checksum)) } else { Err(Failure::Failed(format!("the source has not the {expected} bytes that it had at the start"))) }
}

/// The checksums of a file.
#[derive(Debug, PartialEq)]
pub(crate) struct Checksums {
    pub file: String,
    /// That of the bytes `audio_start` to `audio_start + audio_bytes`.
    pub audio: Option<String>,
}

/// Reads the whole file one time and makes both checksums. `audio` is the place of the audio: its start and its bytes.
pub(crate) fn checksums_of(path: &Path, audio: Option<(u64, u64)>, control: &Control) -> Result<Checksums, Failure> {
    let mut file = File::open(path).map_err(disk_failure(path))?;
    let (start, bytes) = audio.unwrap_or_default();
    let (mut whole, mut part, mut piece, mut position) = (Sha256::new(), Sha256::new(), vec![0; PIECE], 0u64);
    loop {
        let count = file.read(&mut piece).map_err(disk_failure(path))?;
        if count == 0 {
            return Ok(Checksums { file: checksum_text(whole), audio: audio.map(|_| checksum_text(part)) });
        }
        whole.update(&piece[..count]);
        // The part of this piece that is audio.
        let inside = |place: u64| place.clamp(position, position + count as u64) - position;
        part.update(&piece[inside(start) as usize..inside(start.saturating_add(bytes)) as usize]);
        position += count as u64;
        control.step(count)?;
    }
}

/// A copy that is not finished. It goes away with this value, unless it got its name.
pub(crate) struct Partial {
    pub file: File,
    pub path: PathBuf,
    pub identifier: Uuid,
    is_placed: bool,
}

impl Partial {
    pub fn create(folder: &Path) -> Result<Partial, Failure> {
        let identifier = Uuid::now_v7();
        let path = folder.join(format!("{identifier}.{PARTIAL_ENDING}"));
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).map_err(disk_failure(&path))?;
        Ok(Partial { file, path, identifier, is_placed: false })
    }

    /// Waits until the disk has every byte, and lets the computer forget them. Why: what is read back then comes from the
    /// disk, and not from the memory that it was written from.
    pub fn settle(&self) -> Result<(), Failure> {
        self.file.sync_all().map_err(disk_failure(&self.path))?;
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: the file is open. The call is advice, and a refusal changes nothing.
            unsafe { libc::posix_fadvise(self.file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        }
        Ok(())
    }

    /// Makes the file read-only, as a finished SPROCKETS take is (WBSps.ca-Site-building-tools#138). Gives why it is not:
    /// a card without permissions refuses it, or ignores it.
    pub fn make_read_only(&self) -> Option<String> {
        let read = || self.file.metadata().map(|metadata| metadata.permissions());
        let set = || {
            let mut permissions = read()?;
            permissions.set_readonly(true);
            self.file.set_permissions(permissions)?;
            read()
        };
        match set() {
            Ok(permissions) if permissions.readonly() => None,
            Ok(_) => Some("the disk does not keep file permissions".into()),
            Err(error) => Some(limited(&format!("the disk refuses the permission ({error})"))),
        }
    }

    /// Gives the file the name `destination`. A name that is taken is an error, and the file there stays.
    pub fn place(&mut self, destination: &Path) -> std::io::Result<()> {
        rename_new(&self.path, destination)?;
        self.is_placed = true;
        Ok(())
    }

    /// Adds bytes at the end.
    pub fn append(&mut self, position: u64, bytes: &[u8]) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start(position))?;
        self.file.write_all(bytes)
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.is_placed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Renames a file, and never over another one.
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    match rename_no_replace(from, to) {
        // A disk that does not know the flag.
        Err(error) if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)) => {}
        result => return result,
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(error),
        // A disk without links. Only the lock of the store keeps another Tap from the name between the look and the rename.
        Err(_) if to.symlink_metadata().is_ok() => Err(ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    }
}

#[cfg(target_os = "linux")]
fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let text = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| std::io::Error::from(ErrorKind::InvalidInput));
    let (from, to) = (text(from)?, text(to)?);
    // SAFETY: both texts end with a zero and live until the call returns.
    let result = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Waits until the disk has the names in `folder`. A disk that cannot do that is not an error.
pub fn settle_folder(folder: &Path) {
    if let Ok(folder) = File::open(folder) {
        let _ = folder.sync_all();
    }
}

/// Fails when `folder` has no room for `bytes` and `reserve` more. Where the free space cannot be read, the copy finds out.
pub(crate) fn check_space(folder: &Path, bytes: u64, reserve: u64) -> Result<(), Failure> {
    match free_bytes(folder) {
        Some(free) if free < bytes.saturating_add(reserve) => Err(Failure::Failed(format!("the store is full: {free} bytes are free, and the file needs {bytes} with {reserve} kept free"))),
        _ => Ok(()),
    }
}

/// Gives the free bytes on the disk of `folder`. None: this system does not tell.
#[cfg(unix)]
pub fn free_bytes(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: the text ends with a zero, and the call fills the structure when it gives zero.
    unsafe {
        let mut disk: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(folder.as_ptr(), &mut disk) == 0).then(|| (disk.f_bavail as u64).saturating_mul(disk.f_frsize as u64))
    }
}

#[cfg(not(unix))]
pub fn free_bytes(_: &Path) -> Option<u64> {
    None
}
