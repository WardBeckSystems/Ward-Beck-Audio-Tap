// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The file that is imported. It is opened for reading only, and it keeps its bytes and its times.

use crate::copy::Failure;
use crate::folders::Allowed;
use std::fs::{File, Metadata, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The endings of the files that a folder import takes.
const ENDINGS: [&str; 4] = ["wav", "bwf", "rf64", "bw64"];
/// The most files of one folder import, the most folders inside each other, and the most entries that are looked at.
const MOST_FILES: usize = 10_000;
const MOST_DEPTH: usize = 8;
const MOST_ENTRIES: usize = 200_000;

/// An open source file.
pub struct Source {
    pub(crate) file: File,
    pub path: PathBuf,
    pub bytes: u64,
    before: Metadata,
}

/// Opens for reading. No link is followed, a pipe does not wait, and on Linux the time of the last access stays.
fn open_quietly(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
        #[cfg(target_os = "linux")]
        if let Ok(file) = options.clone().custom_flags(flags | libc::O_NOATIME).open(path) {
            return Ok(file);
        }
        // Only the owner of a file may ask that its access time stays.
        options.custom_flags(flags);
    }
    options.open(path)
}

/// Tells whether the open file is really the one at `path`. Why: a folder can be changed for a link after it was checked.
fn is_at(file: &File, path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).is_ok_and(|real| real == path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        path.canonicalize().is_ok_and(|real| real == path)
    }
}

impl Source {
    /// Opens the file at `asked`, when the owner allowed its folder.
    pub fn open(allowed: &Allowed, asked: &Path) -> Result<Source, Failure> {
        let path = allowed.source(asked).map_err(Failure::Refused)?;
        let fail = |error: std::io::Error| Failure::Failed(format!("{}: {error}", path.display()));
        let file = open_quietly(&path).map_err(fail)?;
        let before = file.metadata().map_err(fail)?;
        if !before.is_file() || !is_at(&file, &path) {
            return Err(Failure::Refused(format!("{}: not a plain file", path.display())));
        }
        Ok(Source { file, bytes: before.len(), before, path })
    }

    pub(crate) fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// Gives when the file was last written, in seconds since 1970.
    pub(crate) fn modified(&self) -> Option<u64> {
        Some(self.before.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs())
    }

    /// Fails when the file changed since it was opened. Why: a file that is still written would be imported in part.
    pub(crate) fn check_unchanged(&self) -> Result<(), Failure> {
        let now = self.file.metadata().map_err(|error| Failure::Failed(format!("{}: {error}", self.path.display())))?;
        let same = now.len() == self.before.len() && now.modified().ok() == self.before.modified().ok();
        if same { Ok(()) } else { Err(Failure::Failed(format!("{}: the source changed while it was copied", self.path.display()))) }
    }
}

/// Gives the audio files under an allowed folder, in the order of their names. Links and hidden files are left out.
pub fn waves_in(allowed: &Allowed, asked: &Path) -> Result<Vec<PathBuf>, Failure> {
    let folder = allowed.source(asked).map_err(Failure::Refused)?;
    let (mut waves, mut entries_seen, mut waiting) = (Vec::new(), 0, vec![(folder, asked.to_path_buf(), 0)]);
    while let Some((folder, asked, depth)) = waiting.pop() {
        let entries = std::fs::read_dir(&folder).map_err(|error| Failure::Failed(format!("{}: {error}", folder.display())))?;
        for entry in entries {
            let entry = entry.map_err(|error| Failure::Failed(format!("{}: {error}", folder.display())))?;
            entries_seen += 1;
            // Never a part of the folder: a person would take it for all, and empty the card.
            if entries_seen > MOST_ENTRIES || waves.len() > MOST_FILES {
                return Err(Failure::Refused(format!("{}: more than {MOST_FILES} audio files or {MOST_ENTRIES} entries; import a part of it", folder.display())));
            }
            let (Ok(kind), name) = (entry.file_type(), entry.file_name()) else { continue };
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            if kind.is_dir() && depth == MOST_DEPTH {
                return Err(Failure::Refused(format!("{}: more than {MOST_DEPTH} folders inside each other", folder.display())));
            }
            if kind.is_dir() {
                waiting.push((entry.path(), asked.join(&name), depth + 1));
            } else if kind.is_file() && is_wave(Path::new(&name)) {
                waves.push(asked.join(&name));
            }
        }
    }
    waves.sort();
    Ok(waves)
}

fn is_wave(name: &Path) -> bool {
    name.extension().is_some_and(|ending| ENDINGS.iter().any(|wave| ending.eq_ignore_ascii_case(wave)))
}
