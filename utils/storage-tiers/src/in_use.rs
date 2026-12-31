// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Does somebody have a file open: a recorder, a player, a program that reads it?
//!
//! Linux answers it itself, for the programs of every user: it gives a write lease on a file only when nobody else has it open. While
//! the lease is held, a program that wants to open the file waits. So nothing can begin to play between the answer and the removal.
//!
//! A network folder can give no lease, as the programs of other computers are not known here, and neither can other systems. Then
//! nobody can tell, and the old copy stays.

use std::fs::File;
use std::path::Path;

/// Shows that nobody else has the file open, for as long as it is kept.
pub(crate) struct Alone {
    pub file: File,
}

#[cfg(target_os = "linux")]
mod lease {
    use std::fs::File;
    use std::os::fd::AsRawFd;

    /// `F_SETSIG` of fcntl: which signal tells that somebody wants to open the file.
    const SET_SIGNAL: libc::c_int = 10;

    /// Asks for a lease of this kind. It ends when the file is closed.
    pub fn take(file: &File, kind: libc::c_int) -> std::io::Result<()> {
        // SAFETY: the file is open, and both calls take numbers only.
        unsafe {
            // The usual signal would end the program. This one does nothing by itself.
            if libc::fcntl(file.as_raw_fd(), SET_SIGNAL, libc::SIGURG) != 0 || libc::fcntl(file.as_raw_fd(), libc::F_SETLEASE, kind) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// Checks that nobody has the file at `path` open. An error is the reason why it counts as used.
#[cfg(target_os = "linux")]
pub(crate) fn alone(path: &Path) -> Result<Alone, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    match lease::take(&file, libc::F_WRLCK) {
        Ok(()) => Ok(Alone { file }),
        Err(error) if error.raw_os_error() == Some(libc::EAGAIN) => Err("a program has it open".into()),
        Err(error) => Err(format!("nobody can tell whether a program has it open ({error})")),
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn alone(_: &Path) -> Result<Alone, String> {
    Err("nobody can tell on this system whether a program has it open".into())
}

/// Tells whether a program has the file open for writing. False can also mean that nobody can tell: a recording is then known to be
/// finished by its checksum, and each copy is compared with what was read.
#[cfg(target_os = "linux")]
pub(crate) fn is_written(path: &Path) -> bool {
    File::open(path).is_ok_and(|file| lease::take(&file, libc::F_RDLCK).is_err_and(|error| error.raw_os_error() == Some(libc::EAGAIN)))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn is_written(_: &Path) -> bool {
    false
}
