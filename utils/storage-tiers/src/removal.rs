// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The old copy goes. This is the only file here that takes away a recording, and it does so only when
//!
//! 1. the owner has switched it on (it is off until then), and the move is not a recall: a slow tier keeps its copy;
//! 2. the new copy was read once more from its disk, all of it, and has the checksums of the move;
//! 3. the old file is the one that was copied: its size, its time and its number on the disk are those from then;
//! 4. no legal hold covers it: the hold gate (utils/hold-gate) is asked for each file, just before, and the catalogue once more in
//!    the transaction of the removal;
//! 5. nobody has it open: no recorder, no player, no reader. When nobody can tell, it counts as open.
//!
//! In every other case it stays, and the move says why. The catalogue has both places then.

use crate::belongings::stamp_of;
use crate::in_use;
use crate::mover::{Halt, Mover, Step};
use crate::shelf::Shelf;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use wbs_asset_catalogue::{Error, MoveState, MovedFile, Purpose, Question, RecordingFacts, Result, StorageMove};

/// What became of one old file.
enum Old {
    Gone,
    /// It was not there.
    Absent,
    Stays(String),
}

/// Gives why the old copy of such a move stays in any case. None: it may go when everything else is right.
pub(crate) fn stays_anyway(purpose: Purpose, takes_old_away: bool) -> Option<&'static str> {
    if purpose == Purpose::Recall {
        Some("it stays: a recall leaves the copy in the slow tier")
    } else if !takes_old_away {
        Some("it stays: taking old copies away is switched off")
    } else {
        None
    }
}

/// Makes the question for the hold gate.
pub(crate) fn question_for(asset: &str, source: Option<String>, path: &Path) -> Question {
    Question { uuid: Some(asset.into()), source, path: Some(path.to_string_lossy().into_owned()) }
}

impl Mover<'_> {
    /// Does what is to be done with the old copy, and ends the move.
    pub(crate) fn old_copy(&self, moving: &StorageMove, shelf: &dyn Shelf, removed: &mut Vec<PathBuf>) -> std::result::Result<(), Halt> {
        let outcome = match stays_anyway(moving.purpose, self.store.takes_old_away()?) {
            Some(reason) if moving.state != MoveState::Removing => Err(Error::Refused(reason.into()).into()),
            _ => self.remove_old(moving, shelf, removed),
        };
        match outcome {
            Ok(text) => self.store.end_storage_removal(&moving.identifier, &text)?,
            Err(Halt::Error(error @ (Error::Refused(_) | Error::Storage(_) | Error::NotFound(_)))) => self.store.end_storage_move(&moving.identifier, &error.to_string())?,
            Err(halt) => return Err(halt),
        }
        Ok(())
    }

    /// Reads the new copy again and compares it with what was moved.
    fn check_new(&self, moving: &StorageMove, shelf: &dyn Shelf) -> std::result::Result<Option<String>, Halt> {
        let not_whole = |reason: String| Halt::Error(Error::Storage(format!("it stays: the new copy is not whole: {reason}")));
        shelf.check_connected().map_err(|error| not_whole(error.to_string()))?;
        let to = Path::new(moving.to.as_deref().unwrap_or_default());
        let set = to.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
        let facts = RecordingFacts::read(to).map_err(|error| not_whole(error.to_string()))?;
        if facts.uuid.as_deref() != Some(moving.asset.as_str()) {
            return Err(not_whole("another asset is there".into()));
        }
        for (place, file) in moving.files.iter().enumerate() {
            let audio = facts.audio.filter(|_| place == 0);
            let content = shelf.read(&set, &file.name).map_err(|error| not_whole(error.to_string()))?;
            let found = self.read_all(moving, &file.name, content, audio)?;
            if found.sha256 != file.sha256 || found.bytes != file.bytes || (audio.is_some() && found.audio != facts.audio_sha256) {
                return Err(not_whole(format!("{} changed", file.name)));
            }
        }
        Ok(facts.source)
    }

    /// Takes the old files away, the recording first. Gives what stayed all the same.
    fn remove_old(&self, moving: &StorageMove, shelf: &dyn Shelf, removed: &mut Vec<PathBuf>) -> std::result::Result<String, Halt> {
        let (Some(from), Some(recording)) = (&moving.from, moving.files.first()) else { return Err(Error::Storage("it stays: the move does not say where it is".into()).into()) };
        let source = self.check_new(moving, shelf)?;
        let from = Path::new(from);
        let folder = from.parent().unwrap_or(Path::new("/"));
        match self.remove(moving, recording, from, source.clone(), true)? {
            Old::Stays(reason) => return Err(Error::Refused(format!("it stays: {reason}")).into()),
            // Only this move can have taken it away, and only after it said so.
            Old::Absent if moving.state != MoveState::Removing => return Err(Error::Storage("it is not at its place now".into()).into()),
            Old::Absent => {}
            Old::Gone => removed.push(from.into()),
        }
        let mut stayed: Vec<String> = Vec::new();
        for file in &moving.files[1..] {
            if !file.goes {
                stayed.push(format!("{}: another recording needs it", file.name));
                continue;
            }
            match self.remove(moving, file, &folder.join(&file.name), source.clone(), false)? {
                Old::Stays(reason) => stayed.push(format!("{}: {reason}", file.name)),
                Old::Absent => {}
                Old::Gone => removed.push(folder.join(&file.name)),
            }
        }
        wbs_ingest::settle_folder(folder);
        // The folder of an asset in another tier: only when nothing is in it.
        if folder.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&moving.asset)) {
            let _ = std::fs::remove_dir(folder);
        }
        Ok(if stayed.is_empty() { "taken away".into() } else { format!("taken away; these stay: {}", stayed.join("; ")) })
    }

    /// Takes one old file away. `is_first`: nothing of this copy is gone yet, so the catalogue is told before it goes.
    fn remove(&self, moving: &StorageMove, file: &MovedFile, path: &Path, source: Option<String>, is_first: bool) -> std::result::Result<Old, Halt> {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Old::Absent),
            Err(error) => return Ok(Old::Stays(error.to_string())),
        };
        if stamp_of(&metadata) != file.stamp {
            return Ok(Old::Stays("it changed after it was copied".into()));
        }
        // One disk can be connected at two places.
        if is_first && is_one_file(path, Path::new(moving.to.as_deref().unwrap_or_default())) {
            return Ok(Old::Stays("the old place and the new one are the same file".into()));
        }
        let question = question_for(&moving.asset, source, path);
        if let Err(reason) = (self.guard)(&question) {
            return Ok(Old::Stays(reason));
        }
        let alone = match in_use::alone(path) {
            Ok(alone) => alone,
            Err(reason) => return Ok(Old::Stays(reason)),
        };
        if is_first {
            self.store.begin_storage_removal(&moving.identifier)?;
            (self.watch)(Step::RemovalBegun);
        }
        let take = || -> Result<()> {
            // The file that was looked at, and not one that took its name since then.
            let now = path.symlink_metadata().map(|metadata| stamp_of(&metadata));
            let open = alone.file.metadata().map(|metadata| stamp_of(&metadata));
            if !matches!((&now, &open), (Ok(now), Ok(open)) if *now == file.stamp && *open == file.stamp) {
                return Err(Error::Refused("it changed after it was copied".into()));
            }
            std::fs::remove_file(path).map_err(|error| Error::Refused(error.to_string()))
        };
        match self.store.take_away(&question, take) {
            Ok(()) => {
                (self.watch)(Step::FileRemoved);
                Ok(Old::Gone)
            }
            Err(Error::Refused(reason)) => Ok(Old::Stays(reason)),
            // The answer of the database can be lost after the file is gone: then it is gone.
            Err(_) if matches!(path.try_exists(), Ok(false)) => Ok(Old::Gone),
            Err(error) => Err(error.into()),
        }
    }
}

/// Tells whether two paths lead to the same file.
fn is_one_file(one: &Path, other: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let number = |path: &Path| path.metadata().map(|metadata| (metadata.dev(), metadata.ino())).ok();
        number(one).is_none_or(|place| number(other) == Some(place))
    }
    #[cfg(not(unix))]
    {
        one.canonicalize().ok().is_none_or(|place| other.canonicalize().ok() == Some(place))
    }
}
